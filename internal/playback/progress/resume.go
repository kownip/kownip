package progress

import (
	"context"
	"errors"
	"log/slog"

	"github.com/kownip/moss/internal/playback"
)

// ResumeLookup answers the playback start endpoint's saved-position query.
type ResumeLookup struct {
	store      *Store
	log        *slog.Logger
	thresholds *Thresholds
}

// NewResumeLookup adapts a Store to start.Progress. log may be nil.
func NewResumeLookup(store *Store, log *slog.Logger) *ResumeLookup {
	return &ResumeLookup{store: store, log: log}
}

// WithThresholds sets the resume minimum. Nil means the built-in thresholds.
func (l *ResumeLookup) WithThresholds(t *Thresholds) *ResumeLookup {
	l.thresholds = t
	return l
}

// ResumePosition returns the saved position of an item when it exists, has a
// non-zero position, was not watched and is past the resume minimum. ownerKind is the owner kind of the
// item, so movies and episodes with unrelated ids never collide. Any error is
// logged and reported as no saved position, because failing to resume must not
// block playback.
func (l *ResumeLookup) ResumePosition(ctx context.Context, ownerKind, itemID string) (int64, bool) {
	e, err := l.store.Get(ctx, playback.UserID(ctx), ownerKind, itemID)
	if err != nil {
		if !errors.Is(err, ErrNotFound) && l.log != nil {
			l.log.Warn("progress: resume position", "item_id", itemID, "owner_kind", ownerKind, "error", err)
		}
		return 0, false
	}
	if e.Watched || e.PositionMS <= 0 || !thresholdsOrDefault(l.thresholds).resumable(e.PositionMS, e.DurationMS) {
		return 0, false
	}
	return e.PositionMS, true
}
