// Package mediabytes counts the media bytes moss writes to clients on /video/.
// The counter is process-wide; the metrics and session features read it.
package mediabytes

import (
	"context"
	"io"
	"net/http"
	"sync/atomic"
)

// Counter totals the bytes written to responses it wraps. It is safe for
// concurrent use.
type Counter struct {
	total atomic.Uint64
	// onAdd, when set, sees every addition so a metrics counter can mirror it.
	onAdd func(uint64)
}

// New returns a Counter. onAdd is called with each positive addition after the
// total is updated; nil means no mirror.
func New(onAdd func(uint64)) *Counter {
	return &Counter{onAdd: onAdd}
}

// Add adds n bytes to the total.
func (c *Counter) Add(n uint64) {
	if n == 0 {
		return
	}
	c.total.Add(n)
	if c.onAdd != nil {
		c.onAdd(n)
	}
}

// Total returns the bytes counted so far.
func (c *Counter) Total() uint64 { return c.total.Load() }

// sinkKey carries the per-request sink in a context.
type sinkKey struct{}

// WithSink returns a context whose responses, once wrapped by Counter.Wrap,
// also report each positive write to fn. The session registry uses it to count
// bytes per playback session on top of the process-wide total.
func WithSink(ctx context.Context, fn func(uint64)) context.Context {
	return context.WithValue(ctx, sinkKey{}, fn)
}

// Wrap returns a handler that counts the bytes next writes to its response.
// A sink set with WithSink on the request context sees the same bytes.
func (c *Counter) Wrap(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		sink, _ := r.Context().Value(sinkKey{}).(func(uint64))
		next.ServeHTTP(&writer{ResponseWriter: w, c: c, sink: sink}, r)
	})
}

// writer counts body bytes. It keeps http.Flusher and io.ReaderFrom, so
// streaming, sendfile and range responses behave as they do unwrapped, and
// Unwrap lets http.ResponseController reach the original writer.
type writer struct {
	http.ResponseWriter
	c    *Counter
	sink func(uint64)
}

func (w *writer) Write(b []byte) (int, error) {
	n, err := w.ResponseWriter.Write(b)
	w.count(uint64(n))
	return n, err
}

// count adds n to the process total and to the request's sink, if any.
func (w *writer) count(n uint64) {
	w.c.Add(n)
	if w.sink != nil && n > 0 {
		w.sink(n)
	}
}

// ReadFrom copies through the underlying writer's ReadFrom when it has one, so
// the kernel fast path is kept. Without one, io.Copy over a writer that hides
// ReadFrom goes through Write and is counted there.
func (w *writer) ReadFrom(src io.Reader) (int64, error) {
	if rf, ok := w.ResponseWriter.(io.ReaderFrom); ok {
		n, err := rf.ReadFrom(src)
		w.count(uint64(n))
		return n, err
	}
	return io.Copy(writeOnly{w}, src)
}

// Flush forwards to the underlying writer. A writer that cannot flush is a
// no-op, as it is for http.ResponseController.
func (w *writer) Flush() {
	if f, ok := w.ResponseWriter.(http.Flusher); ok {
		f.Flush()
	}
}

// Unwrap returns the underlying writer for http.ResponseController.
func (w *writer) Unwrap() http.ResponseWriter { return w.ResponseWriter }

// writeOnly hides every method but Write, so io.Copy cannot call ReadFrom
// again.
type writeOnly struct{ io.Writer }
