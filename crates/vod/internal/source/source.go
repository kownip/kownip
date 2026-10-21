// Package source defines how vod reads media: a Source opens an item by ID
// and returns a File. The engine never touches the filesystem directly.
//
// The types here are re-exported by the root package (type aliases), so a
// media server implements vod.Source and vod.File without importing internal/.
// See docs/api.md §1.
package source

import (
	"context"
	"errors"
	"io"
	"time"
)

// ErrNotFound is returned (wrapped is fine; callers use errors.Is) by Source.Open
// for an unknown or unreadable ID.
var ErrNotFound = errors.New("vod: not found")

// Source opens media items by ID. The ID is opaque to vod.
type Source interface {
	// Open returns ErrNotFound (errors.Is) for an unknown ID.
	Open(ctx context.Context, id string) (File, error)
}

// File is one opened media item. Implementations must be safe for concurrent
// ReadAt, and ReadAt must return an error on a short read (io.ReaderAt
// contract: n < len(p) implies a non-nil error; io.EOF at end of file is the
// expected form). vod never serves a truncated segment.
type File interface {
	io.ReaderAt
	io.Closer
	Size() int64
	ModTime() time.Time
	// Version identifies this exact content (ETag, or size+mtime+inode).
	// Equal Version => identical bytes. It keys the metadata cache from stage 3.
	Version() string
}
