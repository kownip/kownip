// In-process hook payloads (stage 6 Part D).
//
// These are the internal shapes the engine and the HTTP front end produce;
// the root package converts them to the public RequestEvent/LoadEvent and
// invokes the user callbacks. They deliberately carry no URLs, tokens or
// storage identifiers: an ID is the item the media server asked for, nothing
// about where the bytes came from.
package httpx

import (
	"log/slog"
	"sync/atomic"
	"time"

	"github.com/kownip/vod/internal/source"
)

// RequestEvent describes one served request (public: vod.RequestEvent).
type RequestEvent struct {
	ID      string
	Kind    string // "master", "index", "iframes", "manifest", "init", "segment", "fragment", "subtitle", "subtitle_ass", "attachment"
	Segment int    // 1-based segment number for Kind "segment", else 0
	Status  int
	Bytes   int64
	Range   bool
	// StartMS/EndMS is the media time covered by a segment/fragment response,
	// else 0.
	StartMS, EndMS uint64
	Duration       time.Duration
	Err            error
}

// LoadEvent describes one metadata load (public: vod.LoadEvent). It fires
// only on a memory-cache miss, never per request.
type LoadEvent struct {
	ID      string
	Version string
	Source  string // "index" or "parse"
	// IndexSaved is set for Source "parse" of an MKV when the engine has an
	// index store: the background save finished before this event fired.
	IndexSaved  bool
	ReadAtCalls int
	BytesRead   int64
	Duration    time.Duration
	Err         error
}

// SetLoadHook installs the load callback. It must be called before serving
// begins; nil disables it. The hook runs outside every engine lock.
func (e *Engine) SetLoadHook(f func(LoadEvent)) { e.loadHook = f }

// SetLogger installs the logger for the engine's own problem lines (an index
// read, encode or write failure; a subtitle track dropped). It must be called
// before serving begins; nil means slog.Default().
func (e *Engine) SetLogger(l *slog.Logger) { e.logger = l }

// slogger returns the logger for those lines; it is never nil.
func (e *Engine) slogger() *slog.Logger {
	if e.logger == nil {
		return slog.Default()
	}
	return e.logger
}

// fireLoad invokes the hook if set. Callers must not hold an engine lock.
func (e *Engine) fireLoad(ev LoadEvent) {
	if e.loadHook != nil {
		e.loadHook(ev)
	}
}

// countingFile counts the ReadAt calls and bytes a single load performs. It
// wraps the File the engine already owns; ownership stays with the engine.
type countingFile struct {
	source.File
	calls atomic.Int64
	bytes atomic.Int64
}

func (f *countingFile) ReadAt(p []byte, off int64) (int, error) {
	f.calls.Add(1)
	n, err := f.File.ReadAt(p, off)
	f.bytes.Add(int64(n))
	return n, err
}

func (f *countingFile) stats() (calls int, bytes int64) {
	return int(f.calls.Load()), f.bytes.Load()
}
