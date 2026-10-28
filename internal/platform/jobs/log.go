package jobs

import (
	"context"
	"log/slog"
	"strings"
	"sync"
	"time"
)

// LogEntry is one line a job wrote to its own log ring.
type LogEntry struct {
	Seq     int64          `json:"seq"`
	Time    time.Time      `json:"time"`
	Level   string         `json:"level"`
	Message string         `json:"message"`
	Fields  map[string]any `json:"fields,omitempty"`
}

// LogPage is one page of a job's log, as served by GET /api/v1/jobs/{id}/logs.
// Next is the seq of the last entry returned, or After when the page is empty.
type LogPage struct {
	Items   []LogEntry `json:"items"`
	Next    int64      `json:"next"`
	Dropped int64      `json:"dropped"`
}

// Sample reports whether the i-th per-item line of a job is kept. The first
// few lines are always kept, then one in every step, so a scan of a large
// library does not wash the ring out while the closing summary stays exact.
func Sample(i int) bool {
	const (
		head = 25
		step = 200
	)
	return i < head || i%step == 0
}

// logRing is the bounded, concurrency-safe log of one job. Sequence numbers
// start at 1 and only grow; when the ring is full the oldest entry is
// overwritten and counted as dropped.
type logRing struct {
	mu      sync.Mutex
	limit   int
	buf     []LogEntry // entries in seq order, wrapping at start once full
	start   int
	seq     int64
	dropped int64
	// wake is closed and replaced on every change so a stream waiting on the
	// old channel wakes up. Holding the lock while taking it closes the race
	// between a snapshot and the wait.
	wake chan struct{}
}

func newLogRing(limit int) *logRing {
	if limit < 1 {
		limit = 1
	}
	return &logRing{limit: limit, wake: make(chan struct{})}
}

// touch wakes every stream waiting on the ring. Callers hold mu, or they call
// touch instead when only the job state changed.
func (l *logRing) notifyLocked() {
	close(l.wake)
	l.wake = make(chan struct{})
}

// touch wakes every stream waiting on the ring without adding an entry, for
// example when the job reaches a terminal state.
func (l *logRing) touch() {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.notifyLocked()
}

// wait returns a channel that is closed on the next change. Take it before
// reading a snapshot so a change in between does not go unnoticed.
func (l *logRing) wait() <-chan struct{} {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.wake
}

func (l *logRing) add(level, message string, at time.Time, fields map[string]any) {
	l.mu.Lock()
	defer l.mu.Unlock()
	defer l.notifyLocked()
	l.seq++
	if len(l.buf) < l.limit {
		l.buf = append(l.buf, LogEntry{Seq: l.seq, Time: at, Level: level, Message: message, Fields: fields})
		return
	}
	// Full: the oldest entry makes room for the new one.
	l.buf[l.start] = LogEntry{Seq: l.seq, Time: at, Level: level, Message: message, Fields: fields}
	l.start = (l.start + 1) % l.limit
	l.dropped++
}

// snapshot returns the entries after seq, oldest first, at most limit of them,
// plus the seq a caller should pass next and the number of dropped entries.
func (l *logRing) snapshot(after int64, limit int) ([]LogEntry, int64, int64) {
	l.mu.Lock()
	defer l.mu.Unlock()
	out := make([]LogEntry, 0, min(limit, len(l.buf)))
	for i := 0; i < len(l.buf) && len(out) < limit; i++ {
		e := l.buf[(l.start+i)%len(l.buf)]
		if e.Seq > after {
			out = append(out, e)
		}
	}
	next := after
	if len(out) > 0 {
		next = out[len(out)-1].Seq
	}
	return out, next, l.dropped
}

type loggerKey struct{}

// Logger returns the logger a job writes to its own log ring. It is nil
// outside a job context, so callers keep their own logger as the fallback.
func Logger(ctx context.Context) *slog.Logger {
	l, _ := ctx.Value(loggerKey{}).(*slog.Logger)
	return l
}

// ringHandler is a slog.Handler that appends records to a job's log ring.
type ringHandler struct {
	ring  *logRing
	attrs []slog.Attr
	group string
}

func (h *ringHandler) Enabled(context.Context, slog.Level) bool { return true }

func (h *ringHandler) Handle(_ context.Context, rec slog.Record) error {
	fields := map[string]any{}
	for _, a := range h.attrs {
		addAttr(fields, h.group, a)
	}
	rec.Attrs(func(a slog.Attr) bool {
		addAttr(fields, h.group, a)
		return true
	})
	if len(fields) == 0 {
		fields = nil
	}
	h.ring.add(strings.ToLower(rec.Level.String()), rec.Message, rec.Time, fields)
	return nil
}

func (h *ringHandler) WithAttrs(attrs []slog.Attr) slog.Handler {
	c := *h
	c.attrs = append(append([]slog.Attr(nil), h.attrs...), attrs...)
	return &c
}

// Logs returns one page of a job's log: the entries after seq, oldest first,
// plus the seq to pass next time and the number of dropped entries. ok is
// false when no such job is remembered.
func (r *Runner) Logs(id string, after int64, limit int) (page LogPage, ok bool) {
	r.mu.Lock()
	job, ok := r.jobs[id]
	r.mu.Unlock()
	if !ok {
		return LogPage{}, false
	}
	entries, next, dropped := job.logs.snapshot(after, limit)
	if entries == nil {
		entries = []LogEntry{}
	}
	return LogPage{Items: entries, Next: next, Dropped: dropped}, true
}

func (h *ringHandler) WithGroup(name string) slog.Handler {
	if name == "" {
		return h
	}
	c := *h
	if c.group == "" {
		c.group = name
	} else {
		c.group += "." + name
	}
	return &c
}

// addAttr flattens one attribute into fields, prefixing groups with dots.
func addAttr(fields map[string]any, group string, a slog.Attr) {
	a.Value = a.Value.Resolve()
	if a.Equal(slog.Attr{}) {
		return
	}
	if a.Value.Kind() == slog.KindGroup {
		if a.Key != "" {
			if group != "" {
				group += "." + a.Key
			} else {
				group = a.Key
			}
		}
		for _, sub := range a.Value.Group() {
			addAttr(fields, group, sub)
		}
		return
	}
	key := a.Key
	if group != "" {
		key = group + "." + key
	}
	fields[key] = a.Value.Any()
}
