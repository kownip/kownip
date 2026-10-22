// Package vodengine is the boundary between moss and the vod packaging engine: the
// DTOs plus the interfaces moss codes against. It imports nothing from moss, so
// the stub can later be replaced by github.com/kownip/vod.
package vodengine

import (
	"context"
	"io"
	"net/http"
	"time"
)

// Engine is the vod contract moss depends on. The real engine arrives in vod
// stage 8; internal/vodengine/stub implements it meanwhile.
type Engine interface {
	Handler() http.Handler                                    // serves /<hls|hlsfmp4|dash>/<id>/<artifact>, NO prefix; mount with http.StripPrefix
	Probe(ctx context.Context, id string) (*MediaInfo, error) // ingest: container facts + tracks; never cached by vod; warms vod's MKV index
	Capabilities() Capabilities
	CanServe(info *MediaInfo, t Target) (Verdict, error)
	Location(id string, t Target) (string, error) // relative path, e.g. "hls/9f3a/master.m3u8"; you prepend mount/origin and sign it
	Invalidate(id string)                         // call when a file changes/is replaced/deleted
	Close() error
}

// Source opens media items by ID. The ID is opaque to vod; moss maps it to
// storage in Open.
type Source interface {
	// Open returns ErrNotFound (errors.Is) for an unknown ID.
	Open(ctx context.Context, id string) (File, error)
}

// File is one opened media item. Implementations must be safe for concurrent
// ReadAt, and ReadAt must return an error on a short read.
type File interface {
	io.ReaderAt
	io.Closer
	Size() int64
	ModTime() time.Time
	// Version identifies this exact content (ETag, or size+mtime+inode).
	// Equal Version => identical bytes. It keys the metadata cache.
	Version() string
}

// Authorizer runs on every request the Handler serves, including segments,
// Range and HEAD. Return a non-nil error to refuse: ErrUnauthorized => 401,
// ErrForbidden => 403, ErrNotFound => 404, anything else => 500.
type Authorizer func(r *http.Request, id string) error

// Hooks report what vod did, for logging, metrics and later debugging. Optional;
// the zero value is a set of no-ops. Called synchronously after the work
// finished (after the response is written for OnRequest) and must not block.
type Hooks struct {
	OnRequest func(RequestEvent)
	OnLoad    func(LoadEvent)
}
