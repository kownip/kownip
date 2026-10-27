package initcache

import (
	"context"
	"log/slog"
)

// Tiered is the lookup order the session uses: memory, then the database, then
// generate (the session's own step when both tiers miss). The database tier is
// optional and its failures are never fatal: a database error reads as a miss
// and a failed Pin falls back to memory for that call.
type Tiered struct {
	mem    Store
	db     Store // nil = memory only
	logger *slog.Logger
}

// NewTiered composes the tiers. db may be nil, which is the state without
// Options.IndexDB. A nil mem gets the default memory tier so the composition is
// total; logger nil means slog.Default().
func NewTiered(mem Store, db Store, logger *slog.Logger) *Tiered {
	if mem == nil {
		mem = NewMemory(MemoryConfig{})
	}
	if logger == nil {
		logger = slog.Default()
	}
	return &Tiered{mem: mem, db: db, logger: logger}
}

// Get returns the pinned init for k: the memory tier first, then the database.
// A database hit is pinned into memory, so the next lookup for the stream is
// local. A database failure is logged and reported as a miss, never as an
// error, because the caller's next step (generate) is the same either way.
func (t *Tiered) Get(ctx context.Context, k Key) ([]byte, bool, error) {
	init, ok, err := t.mem.Get(ctx, k)
	if err != nil {
		t.logger.Debug("initcache: memory get", "err", err)
	} else if ok {
		return init, true, nil
	}
	if t.db == nil {
		return nil, false, nil
	}
	init, ok, err = t.db.Get(ctx, k)
	if err != nil {
		t.logger.Warn("initcache: database get", "err", err)
		return nil, false, nil
	}
	if !ok {
		return nil, false, nil
	}
	if _, _, err := t.mem.Pin(ctx, k, init); err != nil {
		t.logger.Debug("initcache: memory pin after database hit", "err", err)
	}
	return init, true, nil
}

// Pin stores init for k unless one is pinned. The database is asked first when
// memory does not have the key: the durable first init is the one that wins for
// every process and every restart, and memory then holds that same answer. A
// database error, or no database at all, degrades to the memory tier for this
// call.
func (t *Tiered) Pin(ctx context.Context, k Key, init []byte) ([]byte, bool, error) {
	if err := validateInit(init); err != nil {
		return nil, false, err
	}
	if pinned, ok, err := t.mem.Get(ctx, k); err != nil {
		t.logger.Debug("initcache: memory get", "err", err)
	} else if ok {
		return pinned, false, nil
	}
	if t.db != nil {
		pinned, stored, err := t.db.Pin(ctx, k, init)
		if err == nil {
			if _, _, merr := t.mem.Pin(ctx, k, pinned); merr != nil {
				t.logger.Debug("initcache: memory pin after database pin", "err", merr)
			}
			return pinned, stored, nil
		}
		t.logger.Warn("initcache: database pin, falling back to memory", "err", err)
	}
	pinned, stored, err := t.mem.Pin(ctx, k, init)
	if err != nil {
		return nil, false, err
	}
	return pinned, stored, nil
}
