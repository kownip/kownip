package tasks

import (
	"context"
	"encoding/json"
	"fmt"
	"log/slog"
	"strings"
	"sync"
	"time"
)

// recentPerTask is how many lines the live stream remembers per running task.
const recentPerTask = 100

// DefaultLogEntries is the stored log cap per job (MOSS_JOB_LOG_ENTRIES).
const DefaultLogEntries = 500

const subscriberBuffer = 256

// LogEvent is a log line with where it came from, for the live stream.
type LogEvent struct {
	LogLine
	JobID  string
	TaskID string
	Kind   string
	Key    string
}

// LogFilter selects live lines. Empty fields match everything; MinLevel is
// "debug" (also the empty value), "info", "warn" or "error".
type LogFilter struct {
	JobID, TaskID, Kind string
	MinLevel            string
}

var levelRank = map[string]int{"debug": 0, "info": 1, "warn": 2, "error": 3}

func (f LogFilter) match(e LogEvent) bool {
	return (f.JobID == "" || f.JobID == e.JobID) &&
		(f.TaskID == "" || f.TaskID == e.TaskID) &&
		(f.Kind == "" || f.Kind == e.Kind) &&
		levelRank[e.Level] >= levelRank[f.MinLevel]
}

func levelName(l slog.Level) string {
	switch {
	case l >= slog.LevelError:
		return "error"
	case l >= slog.LevelWarn:
		return "warn"
	case l >= slog.LevelInfo:
		return "info"
	}
	return "debug"
}

type subscriber struct {
	filter LogFilter
	ch     chan LogEvent
}

// logHub holds what the log paths share: live subscribers, the recent lines of
// running tasks, and the stored lines waiting for the batched writer.
type logHub struct {
	mu      sync.Mutex
	nextSub int
	subs    map[int]*subscriber
	recent  map[string][]LogEvent // task id -> last lines
	pending map[string][]LogLine  // job id -> lines to store
	cap     int
}

func newLogHub(cap int) *logHub {
	return &logHub{subs: map[int]*subscriber{}, recent: map[string][]LogEvent{}, pending: map[string][]LogLine{}, cap: cap}
}

// publish records e for the live stream and, when store is set and the line
// belongs to a job, for the stored log. A slow subscriber loses lines.
func (h *logHub) publish(e LogEvent, store bool) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if e.TaskID != "" {
		r := append(h.recent[e.TaskID], e)
		if len(r) > recentPerTask {
			r = r[len(r)-recentPerTask:]
		}
		h.recent[e.TaskID] = r
	}
	for _, s := range h.subs {
		if s.filter.match(e) {
			select {
			case s.ch <- e:
			default:
			}
		}
	}
	if store && e.JobID != "" {
		p := append(h.pending[e.JobID], e.LogLine)
		if h.cap > 0 && len(p) > h.cap {
			p = p[len(p)-h.cap:]
		}
		h.pending[e.JobID] = p
	}
}

func (h *logHub) forget(taskID string) {
	h.mu.Lock()
	delete(h.recent, taskID)
	h.mu.Unlock()
}

func (h *logHub) take(jobID string) []LogLine {
	h.mu.Lock()
	defer h.mu.Unlock()
	if jobID == "" {
		return nil
	}
	l := h.pending[jobID]
	delete(h.pending, jobID)
	return l
}

func (h *logHub) takeAll() map[string][]LogLine {
	h.mu.Lock()
	defer h.mu.Unlock()
	out := h.pending
	h.pending = map[string][]LogLine{}
	return out
}

// Subscribe streams live task log lines matching f, at every level, whether or
// not they are stored. Lines are dropped for a subscriber that does not keep
// up. Call cancel to stop; it closes the channel.
func (s *Scheduler) Subscribe(f LogFilter) (<-chan LogEvent, func()) {
	h := s.logs
	h.mu.Lock()
	id := h.nextSub
	h.nextSub++
	sub := &subscriber{filter: f, ch: make(chan LogEvent, subscriberBuffer)}
	h.subs[id] = sub
	h.mu.Unlock()
	return sub.ch, func() {
		h.mu.Lock()
		defer h.mu.Unlock()
		if _, ok := h.subs[id]; ok {
			delete(h.subs, id)
			close(sub.ch)
		}
	}
}

// Recent returns the last lines of the running tasks, oldest first per task,
// matching f.
func (s *Scheduler) Recent(f LogFilter) []LogEvent {
	h := s.logs
	h.mu.Lock()
	defer h.mu.Unlock()
	var out []LogEvent
	for _, lines := range h.recent {
		for _, e := range lines {
			if f.match(e) {
				out = append(out, e)
			}
		}
	}
	return out
}

// emit sends one task line to the process log at its own level (the process
// log level decides what it keeps), to the live stream, and, when store is
// set, to the job's stored log. Warn and error lines carry the task's id,
// kind, key and attempt in their stored attrs.
func (s *Scheduler) emit(r *run, level slog.Level, msg string, store bool, attrs ...slog.Attr) {
	t := r.task
	base := []slog.Attr{slog.String("task", t.ID), slog.String("kind", t.Kind), slog.String("key", t.Key)}
	if t.JobID != "" {
		base = append(base, slog.String("job", t.JobID))
	}
	s.log.LogAttrs(context.Background(), level, msg, append(base, attrs...)...)

	stored := attrs
	if level >= slog.LevelWarn {
		stored = append(append([]slog.Attr{}, base...), attrs...)
		stored = append(stored, slog.Int("attempt", t.Attempts+1))
	}
	raw, _ := json.Marshal(attrMap(stored))
	if len(stored) == 0 {
		raw = nil
	}
	s.logs.publish(LogEvent{
		LogLine: LogLine{At: s.clock.Now(), Level: levelName(level), Message: msg, Attrs: raw},
		JobID:   t.JobID, TaskID: t.ID, Kind: t.Kind, Key: t.Key,
	}, store)
}

func attrMap(attrs []slog.Attr) map[string]any {
	m := make(map[string]any, len(attrs))
	for _, a := range attrs {
		v := a.Value.Resolve()
		switch v.Kind() {
		case slog.KindGroup:
			m[a.Key] = attrMap(v.Group())
		case slog.KindTime:
			m[a.Key] = v.Time().Format(time.RFC3339Nano)
		default:
			switch x := v.Any().(type) {
			case error:
				m[a.Key] = x.Error()
			case fmt.Stringer:
				m[a.Key] = x.String()
			default:
				m[a.Key] = x
			}
		}
	}
	return m
}

// taskHandler is the slog.Handler behind Runtime.Logger. Every level is
// enabled, because the live stream wants debug lines; the process log applies
// its own level, and only info and above are stored.
type taskHandler struct {
	s      *Scheduler
	r      *run
	attrs  []slog.Attr
	prefix string
}

func (h *taskHandler) Enabled(context.Context, slog.Level) bool { return true }

func (h *taskHandler) Handle(_ context.Context, rec slog.Record) error {
	attrs := append([]slog.Attr{}, h.attrs...)
	rec.Attrs(func(a slog.Attr) bool {
		a.Key = h.prefix + a.Key
		attrs = append(attrs, a)
		return true
	})
	h.s.emit(h.r, rec.Level, rec.Message, rec.Level >= slog.LevelInfo, attrs...)
	return nil
}

func (h *taskHandler) WithAttrs(as []slog.Attr) slog.Handler {
	c := *h
	c.attrs = append([]slog.Attr{}, h.attrs...)
	for _, a := range as {
		a.Key = h.prefix + a.Key
		c.attrs = append(c.attrs, a)
	}
	return &c
}

func (h *taskHandler) WithGroup(name string) slog.Handler {
	if name == "" {
		return h
	}
	c := *h
	c.prefix = h.prefix + strings.TrimSuffix(name, ".") + "."
	return &c
}

// flush writes everything buffered: job progress, results and warnings, task
// checkpoints and stored log lines. It runs about once a second, when a job's
// last running task ends, and at Close.
func (s *Scheduler) flush() {
	s.jmu.Lock()
	bufs := make([]*jobBuf, 0, len(s.jobs))
	for _, b := range s.jobs {
		bufs = append(bufs, b)
	}
	s.jmu.Unlock()
	for _, b := range bufs {
		s.flushJob(b)
	}

	s.mu.Lock()
	runs := make([]*run, 0, len(s.running))
	for _, r := range s.running {
		runs = append(runs, r)
	}
	s.mu.Unlock()
	for _, r := range runs {
		s.flushCheckpoint(r)
	}

	for jobID, lines := range s.logs.takeAll() {
		s.writeLogs(jobID, lines)
	}
}

func (s *Scheduler) writeLogs(jobID string, lines []LogLine) {
	if err := s.store.AppendLogs(s.bg, jobID, lines, s.logEntries); err != nil {
		s.log.Error("tasks: write job log", "job", jobID, "err", err)
	}
}

// flushLoop is the batched writer: one plain goroutine, ticking on the clock.
func (s *Scheduler) flushLoop() {
	defer close(s.flushDone)
	tick := make(chan struct{}, 1)
	for {
		stop := s.clock.At(s.clock.Now().Add(s.flushEvery), func() {
			select {
			case tick <- struct{}{}:
			default:
			}
		})
		select {
		case <-tick:
			s.flush()
		case <-s.flushStop:
			stop()
			return
		}
	}
}
