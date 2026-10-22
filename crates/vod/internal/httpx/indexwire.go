// Persistent MKV index wiring (stage 4b, docs/plans/implementation-plan.md).
//
// Lookup order for a load: memory cache (cache.go) -> IndexStore -> cold parse.
// A store hit never writes back. Only a cold parse of an MKV writes, off the
// response path and best effort: a failed write is logged and the asset is
// served from the parse; the next cold load tries again. A bad, old or
// unreadable blob is a miss, never an error.

package httpx

import (
	"context"
	"errors"
	"log"
	"time"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/source"
)

// IndexStore persists encoded MKV indexes keyed by (id, version). The
// internal/indexstore Store implements it.
type IndexStore interface {
	Get(ctx context.Context, id, version string) (blob []byte, ok bool, err error)
	Put(ctx context.Context, id, version, format string, blob []byte) error
}

const indexWriteTimeout = 30 * time.Second

// SetIndexStore enables the persistent index. It must be called before serving
// begins; nil disables it.
func (e *Engine) SetIndexStore(s IndexStore) { e.index = s }

// IndexStats reports store hits and misses (a miss is any lookup that fell
// through to a cold parse, including bad blobs and store errors).
func (e *Engine) IndexStats() (hits, misses uint64) {
	return e.indexHits.Load(), e.indexMisses.Load()
}

// FlushIndexWrites blocks until pending background index writes finish.
func (e *Engine) FlushIndexWrites() { e.indexWrites.Wait() }

// indexLoad describes how parseOrLoadIndex produced an asset for the load
// hook: the source ("index" or "parse") and, when a cold MKV parse queued a
// background store write, a channel that receives the write's success.
type indexLoad struct {
	source string
	saved  <-chan bool
}

// parseOrLoadIndex returns the asset for f: from the store when it has a valid
// blob for f.Version(), else a cold parse (which queues a store write for MKV).
func (e *Engine) parseOrLoadIndex(ctx context.Context, f source.File, id string) (*Asset, indexLoad, error) {
	load := indexLoad{source: "parse"}
	if e.index == nil {
		asset, err := e.parseFile(f, id)
		return asset, load, err
	}
	version := f.Version()
	if blob, ok, err := e.index.Get(ctx, id, version); err != nil {
		if ctx.Err() == nil {
			log.Printf("vod: index read %q: %v", id, err)
		}
	} else if ok {
		if asset, derr := DecodeIndex(blob); derr == nil && asset.FileSize == f.Size() {
			asset.ID = id
			e.indexHits.Add(1)
			return asset, indexLoad{source: "index"}, nil
		}
	}
	e.indexMisses.Add(1)
	asset, err := e.parseFile(f, id)
	if err != nil {
		return nil, load, err
	}
	if asset.Format == media.FormatIDMKV {
		load.saved = e.queueIndexWrite(id, version, asset)
	}
	return asset, load, nil
}

// queueIndexWrite starts the best-effort background save and returns a
// buffered channel receiving whether the save succeeded, or nil when the asset
// cannot be encoded. The buffer means a caller that does not wait leaks
// nothing.
func (e *Engine) queueIndexWrite(id, version string, asset *Asset) <-chan bool {
	blob, err := EncodeIndex(asset)
	if err != nil {
		if !errors.Is(err, ErrIndexUnsupported) {
			log.Printf("vod: index encode %q: %v", id, err)
		}
		return nil
	}
	done := make(chan bool, 1)
	e.indexWrites.Add(1)
	go func() {
		defer e.indexWrites.Done()
		ctx, cancel := context.WithTimeout(context.Background(), indexWriteTimeout)
		defer cancel()
		ok := true
		if err := e.index.Put(ctx, id, version, "matroska", blob); err != nil {
			log.Printf("vod: index write %q: %v", id, err)
			ok = false
		}
		done <- ok
		close(done)
	}()
	return done
}
