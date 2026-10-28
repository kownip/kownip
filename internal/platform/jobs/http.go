package jobs

import (
	"encoding/json"
	"fmt"
	"math"
	"mime"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"

	"github.com/kownip/moss/internal/platform/api"
)

const (
	defaultLogLimit = 100
	maxLogLimit     = 500
)

// logHeartbeat is how often a quiet log stream writes a comment line. It is a
// variable so tests can shorten it.
var logHeartbeat = 15 * time.Second

// Routes registers the endpoints that list, inspect and control jobs of every
// kind. Features add their own routes for starting and typed status.
func (r *Runner) Routes(rt api.Router) {
	rt.Handle("GET /api/v1/jobs", api.Handle(r.handleList, r.Logger))
	rt.Handle("GET /api/v1/jobs/{id}", api.Handle(r.handleGet, r.Logger))
	rt.Handle("GET /api/v1/jobs/{id}/logs", api.Handle(r.handleLogs, r.Logger))
	rt.Handle("POST /api/v1/jobs/{id}/cancel", api.Handle(r.handleCancel, r.Logger))
	rt.Handle("POST /api/v1/jobs/{id}/pause", api.Handle(r.handlePause, r.Logger))
	rt.Handle("POST /api/v1/jobs/{id}/resume", api.Handle(r.handleResume, r.Logger))
}

func (r *Runner) handleList(w http.ResponseWriter, _ *http.Request) error {
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": r.List()})
	return nil
}

func (r *Runner) handleGet(w http.ResponseWriter, req *http.Request) error {
	job, ok := r.Get(req.PathValue("id"))
	if !ok {
		return api.NotFound("job not found")
	}
	api.WriteJSON(w, http.StatusOK, job)
	return nil
}

// handleLogs serves a job's log ring. With Accept: text/event-stream it
// streams events until the job ends; otherwise it returns one page and
// clients poll with the previous response's next value as after.
func (r *Runner) handleLogs(w http.ResponseWriter, req *http.Request) error {
	id := req.PathValue("id")
	// Parse the query ourselves so a malformed one is a 400 instead of
	// silently falling back to the defaults.
	query, err := url.ParseQuery(req.URL.RawQuery)
	var after int64
	var limit int
	var badQuery error
	if err != nil {
		badQuery = api.BadRequest("invalid_query_string", "the query string is malformed")
	} else if after, err = parseAfter(query.Get("after")); err != nil {
		badQuery = err
	} else if limit, err = parseLogLimit(query.Get("limit")); err != nil {
		badQuery = err
	}
	// One lookup answers both questions: an unknown id is a 404 even when the
	// query is also bad, and a job pruned between the two old calls no longer
	// turns into an empty 200.
	page, ok := r.Logs(id, after, limit)
	if !ok {
		return api.NotFound("job not found")
	}
	if badQuery != nil {
		return badQuery
	}
	if !wantsStream(req) {
		api.WriteJSON(w, http.StatusOK, page)
		return nil
	}
	// Resume after Last-Event-ID when the client reconnects, else after the
	// query parameter. Both are validated before any stream headers go out.
	if raw := req.Header.Get("Last-Event-ID"); raw != "" {
		if after, err = parseAfter(raw); err != nil {
			return api.BadRequest("invalid_last_event_id", "Last-Event-ID must be a non-negative integer")
		}
	}
	return r.streamLogs(w, req, id, after)
}

// wantsStream reports whether the client asked for server-sent events.
func wantsStream(req *http.Request) bool {
	for _, part := range strings.Split(req.Header.Get("Accept"), ",") {
		mediaType, _, err := mime.ParseMediaType(strings.TrimSpace(part))
		if err == nil && mediaType == "text/event-stream" {
			return true
		}
	}
	return false
}

// logStream returns the ring and current state of a job, or ok false when the
// job was forgotten between the first lookup and the stream start.
func (r *Runner) logStream(id string) (*logRing, State, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	job, ok := r.jobs[id]
	if !ok {
		return nil, "", false
	}
	return job.logs, job.State, true
}

func isTerminal(state State) bool {
	return state == StateCompleted || state == StateFailed || state == StateCanceled
}

// streamLogs replays the ring after after, then follows new entries until the
// job ends or the client disconnects. Every event is flushed on its own so a
// proxy does not hold the stream back.
func (r *Runner) streamLogs(w http.ResponseWriter, req *http.Request, id string, after int64) error {
	ring, _, ok := r.logStream(id)
	if !ok {
		return api.NotFound("job not found")
	}
	header := w.Header()
	header.Set("Content-Type", "text/event-stream")
	header.Set("Cache-Control", "no-cache")
	header.Set("X-Accel-Buffering", "no")
	rc := http.NewResponseController(w)
	if err := rc.Flush(); err != nil {
		return api.Errorf(http.StatusInternalServerError, "streaming_unsupported", "streaming is not supported")
	}

	heartbeat := time.NewTicker(logHeartbeat)
	defer heartbeat.Stop()
	announcedDropped := false
	for {
		// Take the wake channel before the snapshot so an entry added in
		// between still wakes the select below.
		wake := ring.wait()
		entries, _, dropped := ring.snapshot(after, math.MaxInt)
		if !announcedDropped {
			announcedDropped = true
			var missed int64
			if len(entries) > 0 {
				missed = entries[0].Seq - after - 1
			}
			if dropped > 0 && missed > 0 {
				if err := writeEvent(w, rc, "", "dropped", map[string]int64{"dropped": missed}); err != nil {
					return nil // mid-stream errors cannot change the status; just stop
				}
			}
		}
		for _, entry := range entries {
			if err := writeEvent(w, rc, strconv.FormatInt(entry.Seq, 10), "log", entry); err != nil {
				return nil
			}
			after = entry.Seq
		}

		_, state, ok := r.logStream(id)
		if !ok {
			return nil // the job was pruned from history; nothing left to follow
		}
		if isTerminal(state) {
			// The job may have written its last line between the snapshot and
			// the state read, so drain once more before ending.
			entries, _, _ := ring.snapshot(after, math.MaxInt)
			for _, entry := range entries {
				if err := writeEvent(w, rc, strconv.FormatInt(entry.Seq, 10), "log", entry); err != nil {
					return nil
				}
				after = entry.Seq
			}
			if err := writeEvent(w, rc, "", "end", map[string]State{"state": state}); err != nil {
				return nil
			}
			return nil
		}

		select {
		case <-wake:
		case <-heartbeat.C:
			if err := writeComment(w, rc, "keepalive"); err != nil {
				return nil
			}
		case <-req.Context().Done():
			return nil
		}
	}
}

// writeEvent writes one server-sent event and flushes it.
func writeEvent(w http.ResponseWriter, rc *http.ResponseController, id, event string, data any) error {
	body, err := json.Marshal(data)
	if err != nil {
		return err
	}
	if id != "" {
		if _, err := fmt.Fprintf(w, "id: %s\n", id); err != nil {
			return err
		}
	}
	if _, err := fmt.Fprintf(w, "event: %s\ndata: %s\n\n", event, body); err != nil {
		return err
	}
	return rc.Flush()
}

// writeComment writes one server-sent comment line and flushes it.
func writeComment(w http.ResponseWriter, rc *http.ResponseController, text string) error {
	if _, err := fmt.Fprintf(w, ": %s\n\n", text); err != nil {
		return err
	}
	return rc.Flush()
}

func parseAfter(raw string) (int64, error) {
	if raw == "" {
		return 0, nil
	}
	n, err := strconv.ParseInt(raw, 10, 64)
	if err != nil || n < 0 {
		return 0, api.BadRequest("invalid_after", "after must be a non-negative integer")
	}
	return n, nil
}

func parseLogLimit(raw string) (int, error) {
	if raw == "" {
		return defaultLogLimit, nil
	}
	n, err := strconv.Atoi(raw)
	if err != nil || n < 1 || n > maxLogLimit {
		return 0, api.BadRequest("invalid_limit", "limit must be between 1 and %d", maxLogLimit)
	}
	return n, nil
}

func (r *Runner) handleCancel(w http.ResponseWriter, req *http.Request) error {
	id := req.PathValue("id")
	job, ok := r.Get(id)
	if !ok {
		return api.NotFound("job not found")
	}
	if !r.Cancel(id) {
		return api.Conflict("not_running", "job is already %s", job.State).WithDetails(job)
	}
	// Cancellation is asynchronous: the job leaves "running" once it stops.
	api.WriteJSON(w, http.StatusAccepted, job)
	return nil
}

func (r *Runner) handlePause(w http.ResponseWriter, req *http.Request) error {
	id := req.PathValue("id")
	job, ok := r.Get(id)
	if !ok {
		return api.NotFound("job not found")
	}
	if !r.Pause(id) {
		return api.Conflict("not_running", "job is already %s", job.State).WithDetails(job)
	}
	// Pausing a running job is asynchronous: it becomes "paused" once it stops.
	api.WriteJSON(w, http.StatusAccepted, job)
	return nil
}

func (r *Runner) handleResume(w http.ResponseWriter, req *http.Request) error {
	id := req.PathValue("id")
	job, ok := r.Get(id)
	if !ok {
		return api.NotFound("job not found")
	}
	if !r.Resume(id) {
		return api.Conflict("not_paused", "job is %s, not paused", job.State).WithDetails(job)
	}
	api.WriteJSON(w, http.StatusAccepted, job)
	return nil
}
