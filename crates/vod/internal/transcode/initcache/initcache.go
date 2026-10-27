// Package initcache keeps the fMP4 init segment of each transcoded stream.
//
// Why it is apart from the segment cache: an init is 1 to 2 KB, every segment of
// the stream depends on it, and it must not change under a player that already
// holds segments. So the first init of a stream is pinned, never evicted by the
// segment cache's byte budget, and a later run that produces other bytes is an
// error (plan T10). Lookup order is memory, then the database, then generate
// (the session starts a run at segment 0 and takes the init ffmpeg uploads).
//
// The database tier is optional: without Options.IndexDB the cache is memory
// only, and the library never needs a database.
package initcache

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
)

// maxInitSize bounds one init. An init is 1 to 2 KB; a megabyte leaves room for
// a longer moov without letting a bad upload into the database.
const maxInitSize = 1 << 20

var (
	// ErrMismatch reports an init upload whose bytes differ from the pinned init
	// of the same key. The session ends the run with it.
	ErrMismatch = errors.New("initcache: init differs from the pinned one")
	// ErrEmptyInit reports a Pin without bytes; an init is never empty, so an
	// empty upload is a broken run, not something to cache.
	ErrEmptyInit = errors.New("initcache: init is empty")
	// ErrInitTooLarge reports a Pin larger than maxInitSize.
	ErrInitTooLarge = errors.New("initcache: init is larger than 1 MiB")
)

// validateInit rejects what is not an init at all. Every tier calls it, so a
// caller gets the same error from memory, database and tiered.
func validateInit(init []byte) error {
	if len(init) == 0 {
		return ErrEmptyInit
	}
	if len(init) > maxInitSize {
		return fmt.Errorf("%w: %d bytes", ErrInitTooLarge, len(init))
	}
	return nil
}

// clone returns a copy of b that shares no storage with it, so no tier retains
// a caller's slice and no caller can mutate a stored init.
func clone(b []byte) []byte {
	out := make([]byte, len(b))
	copy(out, b)
	return out
}

// Key names one init. Stream is session.StreamKey.Hash() (item id, version,
// spec, tracks, grid); FFmpeg is the version line of the binary; Args is
// ffargs.Fingerprint of the arguments that do not depend on the start segment.
// An ffmpeg upgrade or a changed encoder setting therefore misses old rows.
type Key struct {
	Stream string
	FFmpeg string
	Args   string
}

// String is the row key: a SHA-256 over the quoted fields, so that no field can
// run into the next one.
func (k Key) String() string {
	h := sha256.New()
	fmt.Fprintf(h, "%q %q %q", k.Stream, k.FFmpeg, k.Args)
	return hex.EncodeToString(h.Sum(nil))
}

// Store is one tier of the cache. Implementations are safe for concurrent use.
type Store interface {
	// Get returns the pinned init for k. A miss is ok == false with a nil error;
	// an error means the tier failed, and the caller treats it as a miss.
	Get(ctx context.Context, k Key) (init []byte, ok bool, err error)
	// Pin stores init for k unless one is already pinned (first writer wins). It
	// returns the bytes that are pinned after the call, and stored reports
	// whether this call pinned them. The caller compares pinned with init to
	// detect a mismatch.
	Pin(ctx context.Context, k Key, init []byte) (pinned []byte, stored bool, err error)
}
