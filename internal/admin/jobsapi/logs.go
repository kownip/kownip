package jobsapi

import (
	"encoding/json"
	"fmt"
	"mime"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"

	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/tasks"
)

const (
	defaultLogLimit = 100
	maxLogLimit     = 500
)

// logHeartbeat is how often a quiet stream writes a comment line; a variable
// so tests can shorten it.
var logHeartbeat = 15 * time.Second

// logPoll is how often a job log stream looks for newly stored lines.
var logPoll = 500 * time.Millisecond

// LogJSON is one stored job log line.
type LogJSON struct {
	Seq     int64           `json:"seq"`
	At      time.Time       `json:"time"`
	Level   string          `json:"level"`
	Message string          `json:"message"`
	Attrs   json.RawMessage `json:"fields,omitempty"`
}

func logJSON(l tasks.LogLine) LogJSON {
	return LogJSON{Seq: l.Seq, At: l.At, Level: l.Level, Message: l.Message, Attrs: l.Attrs}
}

// logPage is the polled answer: lines after the requested seq, the seq to pass
// next, and how many lines between were trimmed before they were read.
type logPage struct {
	Items   []LogJSON `json:"items"`
	Next    int64     `json:"next"`
	Dropped int64     `json:"dropped"`
}

func (h *Handler) page(r *http.Request, id string, after int64, limit int) (logPage, error) {
	lines, err := h.sched.Store().JobLogs(r.Context(), id, after, limit)
	if err != nil {
		return logPage{}, err
	}
	p := logPage{Items: make([]LogJSON, 0, len(lines)), Next: after}
	for i, l := range lines {
		if i == 0 && l.Seq > after+1 {
			p.Dropped = l.Seq - after - 1
		}
		p.Items = append(p.Items, logJSON(l))
		p.Next = l.Seq
	}
	return p, nil
}

// logs serves a job's stored log: one page, or with Accept:
// text/event-stream a stream that ends when the job does.
func (h *Handler) logs(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	// Parse the query ourselves so a malformed one is a 400.
	var after int64
	limit := defaultLogLimit
	var bad error
	if q, err := url.ParseQuery(r.URL.RawQuery); err != nil {
		bad = api.BadRequest("invalid_query_string", "the query string is malformed")
	} else {
		if bad = func() (err error) { after, err = parseAfter(q.Get("after")); return }(); bad == nil {
			limit, bad = parseLogLimit(q.Get("limit"))
		}
	}
	j, err := h.loadJob(r)
	if err != nil {
		return err
	}
	if bad != nil {
		return bad
	}
	if !wantsStream(r) {
		p, err := h.page(r, id, after, limit)
		if err != nil {
			return err
		}
		api.WriteJSON(w, http.StatusOK, p)
		return nil
	}
	if raw := r.Header.Get("Last-Event-ID"); raw != "" {
		if after, err = parseAfter(raw); err != nil {
			return api.BadRequest("invalid_last_event_id", "Last-Event-ID must be a non-negative integer")
		}
	}
	return h.streamLogs(w, r, j.ID, after)
}

func (h *Handler) streamLogs(w http.ResponseWriter, r *http.Request, id string, after int64) error {
	rc, err := startSSE(w)
	if err != nil {
		return err
	}
	heartbeat := time.NewTicker(logHeartbeat)
	defer heartbeat.Stop()
	poll := time.NewTicker(logPoll)
	defer poll.Stop()
	ctx := r.Context()
	first := true
	for {
		// Read the state first: lines written before the job ended are stored
		// before it is terminal, so one drain after seeing it is complete.
		j, err := h.sched.Store().GetJob(ctx, id)
		if err != nil {
			return nil // pruned, or the request ended; nothing left to follow
		}
		lines, err := h.sched.Store().JobLogs(ctx, id, after, 0)
		if err != nil {
			return nil
		}
		if first && len(lines) > 0 && lines[0].Seq > after+1 {
			if writeEvent(w, rc, "", "dropped", map[string]int64{"dropped": lines[0].Seq - after - 1}) != nil {
				return nil
			}
		}
		first = false
		for _, l := range lines {
			if writeEvent(w, rc, strconv.FormatInt(l.Seq, 10), "log", logJSON(l)) != nil {
				return nil
			}
			after = l.Seq
		}
		if !j.State.Active() {
			_ = writeEvent(w, rc, "", "end", map[string]tasks.JobState{"state": j.State})
			return nil
		}
		select {
		case <-poll.C:
		case <-heartbeat.C:
			if writeComment(w, rc, "keepalive") != nil {
				return nil
			}
		case <-ctx.Done():
			return nil
		}
	}
}

func startSSE(w http.ResponseWriter) (*http.ResponseController, error) {
	header := w.Header()
	header.Set("Content-Type", "text/event-stream")
	header.Set("Cache-Control", "no-cache")
	header.Set("X-Accel-Buffering", "no")
	rc := http.NewResponseController(w)
	if err := rc.Flush(); err != nil {
		return nil, api.Errorf(http.StatusInternalServerError, "streaming_unsupported", "streaming is not supported")
	}
	return rc, nil
}

func wantsStream(r *http.Request) bool {
	for _, part := range strings.Split(r.Header.Get("Accept"), ",") {
		mt, _, err := mime.ParseMediaType(strings.TrimSpace(part))
		if err == nil && mt == "text/event-stream" {
			return true
		}
	}
	return false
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
