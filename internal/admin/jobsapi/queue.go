package jobsapi

import (
	"encoding/json"
	"errors"
	"net/http"
	"net/url"
	"strconv"
	"time"

	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/tasks"
)

// TaskJSON is the wire shape of a stored task. The payload is not exposed;
// Label is the path it names, when it names one.
type TaskJSON struct {
	ID          string    `json:"id"`
	JobID       string    `json:"job_id,omitempty"`
	Kind        string    `json:"kind"`
	Key         string    `json:"key"`
	Label       string    `json:"label,omitempty"`
	State       string    `json:"state"`
	Priority    string    `json:"priority"`
	Aged        bool      `json:"aged"`
	Attempts    int       `json:"attempts"`
	MaxAttempts int       `json:"max_attempts"`
	RunAfter    time.Time `json:"run_after"`
	RetryAt     time.Time `json:"retry_at,omitzero"`
	LastError   string    `json:"last_error,omitempty"`
	CreatedAt   time.Time `json:"created_at"`
	StartedAt   time.Time `json:"started_at,omitzero"`
	FinishedAt  time.Time `json:"finished_at,omitzero"`
}

func taskJSON(info tasks.TaskInfo) TaskJSON {
	t := info.Task
	out := TaskJSON{
		ID: t.ID, JobID: t.JobID, Kind: t.Kind, Key: t.Key, State: string(t.State),
		Priority: t.Priority.String(), Aged: info.Aged, Attempts: t.Attempts, MaxAttempts: info.MaxAttempts,
		RunAfter: t.RunAfter, RetryAt: t.RetryAt, LastError: t.LastError,
		CreatedAt: t.CreatedAt, StartedAt: t.StartedAt, FinishedAt: t.FinishedAt,
	}
	var p struct {
		Path string `json:"path"`
	}
	if len(t.Payload) > 0 && json.Unmarshal(t.Payload, &p) == nil {
		out.Label = p.Path
	}
	return out
}

func (h *Handler) jobTasks(w http.ResponseWriter, r *http.Request) error {
	state := tasks.TaskFailed
	if raw := r.URL.Query().Get("state"); raw != "" {
		state = tasks.TaskState(raw)
		switch state {
		case tasks.TaskPending, tasks.TaskRunning, tasks.TaskFailed, tasks.TaskCanceled:
		default:
			return api.BadRequest("invalid_state", "state must be pending, running, failed or canceled")
		}
	}
	limit, err := parseLimit(r.URL.Query(), 100, 500)
	if err != nil {
		return err
	}
	j, err := h.loadJob(r)
	if err != nil {
		return err
	}
	list, err := h.sched.Store().JobTasks(r.Context(), j.ID, state, limit)
	if err != nil {
		return err
	}
	items := make([]TaskJSON, 0, len(list))
	for _, t := range list {
		info, err := h.sched.Describe(r.Context(), t.ID)
		if errors.Is(err, tasks.ErrNotFound) {
			continue
		}
		if err != nil {
			return err
		}
		items = append(items, taskJSON(info))
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{"items": items})
	return nil
}

func parseLimit(q url.Values, def, max int) (int, error) {
	raw := q.Get("limit")
	if raw == "" {
		return def, nil
	}
	n, err := strconv.Atoi(raw)
	if err != nil || n < 1 || n > max {
		return 0, api.BadRequest("invalid_limit", "limit must be between 1 and %d", max)
	}
	return n, nil
}

func (h *Handler) getTask(w http.ResponseWriter, r *http.Request) error {
	info, err := h.sched.Describe(r.Context(), r.PathValue("id"))
	if errors.Is(err, tasks.ErrNotFound) {
		return api.NotFound("task not found")
	}
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, taskJSON(info))
	return nil
}

func (h *Handler) retryTask(w http.ResponseWriter, r *http.Request) error {
	id := r.PathValue("id")
	switch err := h.sched.RetryTask(r.Context(), id); {
	case errors.Is(err, tasks.ErrNotFound):
		return api.NotFound("task not found")
	case errors.Is(err, tasks.ErrNotFailed):
		return api.Conflict("not_failed", "task is not failed")
	case errors.Is(err, tasks.ErrJobInactive):
		return api.Conflict("job_inactive", "the task's job was canceled or failed")
	case err != nil:
		return err
	}
	info, err := h.sched.Describe(r.Context(), id)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusAccepted, taskJSON(info))
	return nil
}

type laneJSON struct {
	Name        string    `json:"name"`
	Used        int       `json:"used"`
	Capacity    int       `json:"capacity"`
	PausedUntil time.Time `json:"paused_until,omitzero"`
}

type runningJSON struct {
	ID    string `json:"id"`
	JobID string `json:"job_id,omitempty"`
	Kind  string `json:"kind"`
	Key   string `json:"key"`
}

func (h *Handler) queue(w http.ResponseWriter, r *http.Request) error {
	q := h.sched.Queue()
	lanes := make([]laneJSON, 0, len(q.Lanes))
	for _, l := range q.Lanes {
		lanes = append(lanes, laneJSON{Name: l.Name, Used: l.Used, Capacity: l.Capacity, PausedUntil: l.PausedUntil})
	}
	pending := map[string]int{}
	for _, p := range []tasks.Priority{tasks.PriorityIdle, tasks.PriorityBackground, tasks.PriorityNormal, tasks.PriorityRequested} {
		pending[p.String()] = q.Pending[p]
	}
	running := []runningJSON{}
	for _, t := range h.sched.RunningTasks() {
		running = append(running, runningJSON{ID: t.ID, JobID: t.JobID, Kind: t.Kind, Key: t.Key})
	}
	api.WriteJSON(w, http.StatusOK, map[string]any{
		"lanes": lanes, "pending": pending, "running": q.Running, "running_tasks": running,
	})
	return nil
}

// queueLogs streams every task's live log lines (all levels, stored or not),
// filtered by job, task, kind and minimum level. It replays the lines the
// running tasks remember, then follows.
func (h *Handler) queueLogs(w http.ResponseWriter, r *http.Request) error {
	q := r.URL.Query()
	f := tasks.LogFilter{JobID: q.Get("job"), TaskID: q.Get("task"), Kind: q.Get("kind"), MinLevel: q.Get("level")}
	switch f.MinLevel {
	case "", "debug", "info", "warn", "error":
	default:
		return api.BadRequest("invalid_level", "level must be debug, info, warn or error")
	}
	ch, cancel := h.sched.Subscribe(f)
	defer cancel()
	rc, err := startSSE(w)
	if err != nil {
		return err
	}
	send := func(e tasks.LogEvent) bool {
		return writeEvent(w, rc, "", "log", liveJSON(e)) == nil
	}
	for _, e := range h.sched.Recent(f) {
		if !send(e) {
			return nil
		}
	}
	heartbeat := time.NewTicker(logHeartbeat)
	defer heartbeat.Stop()
	for {
		select {
		case e, ok := <-ch:
			if !ok || !send(e) {
				return nil
			}
		case <-heartbeat.C:
			if writeComment(w, rc, "keepalive") != nil {
				return nil
			}
		case <-r.Context().Done():
			return nil
		}
	}
}

type liveLogJSON struct {
	LogJSON
	JobID  string `json:"job_id,omitempty"`
	TaskID string `json:"task_id,omitempty"`
	Kind   string `json:"kind"`
	Key    string `json:"key"`
}

func liveJSON(e tasks.LogEvent) liveLogJSON {
	return liveLogJSON{LogJSON: logJSON(e.LogLine), JobID: e.JobID, TaskID: e.TaskID, Kind: e.Kind, Key: e.Key}
}
