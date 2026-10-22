package progress

import (
	"context"
	"errors"
	"log/slog"

	"github.com/kownip/moss/internal/playback"
)

// ResumeLookup answers the playback start endpoint's saved-position query.
type ResumeLookup struct {
	store *Store
	log   *slog.Logger
}

// NewResumeLookup adapts a Store to start.Progress. log may be nil.
func NewResumeLookup(store *Store, log *slog.Logger) *ResumeLookup {
	return &ResumeLookup{store: store, log: log}
}

// ResumePosition returns the saved position of an item when it exists, has a
// non-zero position and was not watched. Any error is logged and reported as
// no saved position, because failing to resume must not block playback.
func (l *ResumeLookup) ResumePosition(ctx context.Context, itemID string) (int64, bool) {
	e, err := l.store.Get(ctx, playback.UserID(ctx), KindMovie, itemID)
	if err != nil {
		if !errors.Is(err, ErrNotFound) && l.log != nil {
			l.log.Warn("progress: resume position", "item_id", itemID, "error", err)
		}
		return 0, false
	}
	if e.Watched || e.PositionMS <= 0 {
		return 0, false
	}
	return e.PositionMS, true
}
