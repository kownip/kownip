// Package mediabytes counts the media bytes moss writes to clients on /video/.
// The counter is process-wide; the metrics and session features read it.
package mediabytes

import (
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

// Wrap returns a handler that counts the bytes next writes to its response.
func (c *Counter) Wrap(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		next.ServeHTTP(&writer{ResponseWriter: w, c: c}, r)
	})
}

// writer counts body bytes. It keeps http.Flusher and io.ReaderFrom, so
// streaming, sendfile and range responses behave as they do unwrapped, and
// Unwrap lets http.ResponseController reach the original writer.
type writer struct {
	http.ResponseWriter
	c *Counter
}

func (w *writer) Write(b []byte) (int, error) {
	n, err := w.ResponseWriter.Write(b)
	w.c.Add(uint64(n))
	return n, err
}

// ReadFrom copies through the underlying writer's ReadFrom when it has one, so
// the kernel fast path is kept. Without one, io.Copy over a writer that hides
// ReadFrom goes through Write and is counted there.
func (w *writer) ReadFrom(src io.Reader) (int64, error) {
	if rf, ok := w.ResponseWriter.(io.ReaderFrom); ok {
		n, err := rf.ReadFrom(src)
		w.c.Add(uint64(n))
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
