package scan

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/tasks"
	"github.com/kownip/moss/internal/vodengine"
)

var timeZero time.Time

// probePayload is a probe task's payload. Path is for the admin's failed list;
// the handler works from the file id and version.
type probePayload struct {
	FileID  string `json:"file_id"`
	Version string `json:"version"`
	Path    string `json:"path"`
}

// probeTask returns the task that probes file f at its current version. Its
// key is "<file id>@<version>", so a changed file gets a new task and the old
// one finds itself superseded.
func probeTask(f catalog.VideoFile) tasks.NewTask {
	payload, _ := json.Marshal(probePayload{FileID: f.ID, Version: f.Version, Path: f.RelPath})
	return tasks.NewTask{Kind: KindProbe, Key: f.ID + "@" + f.Version, Payload: payload, SkipIfFailed: true}
}

// probe is the probe handler. It first checks that its work is still needed,
// and returns nil when it is not: the file is gone, removed, already probed at
// this version, or has a different version on record (a newer task exists).
// Otherwise it asks the engine and saves the media info and tracks.
func (s *Scanner) probe(ctx context.Context, t tasks.Task, _ tasks.Runtime) error {
	var p probePayload
	if err := json.Unmarshal(t.Payload, &p); err != nil {
		return tasks.Permanent(fmt.Errorf("probe: bad payload: %w", err))
	}
	f, err := s.store.GetVideoFile(ctx, p.FileID)
	if errors.Is(err, catalog.ErrNotFound) {
		return nil
	}
	if err != nil {
		return fmt.Errorf("probe: %w", err)
	}
	if f.Removed() || f.Version != p.Version || (!f.ProbedAt.IsZero() && len(f.MediaInfo) > 0) {
		return nil
	}
	info, err := s.engine.Probe(ctx, f.ID)
	if err != nil {
		if errors.Is(err, vodengine.ErrUnsupportedFormat) {
			// The parser understood the file and refused it: more attempts
			// would say the same. The idle retries still follow.
			return tasks.Permanent(err)
		}
		return err
	}
	raw, err := json.Marshal(info)
	if err != nil {
		return tasks.Permanent(err)
	}
	// The file may have changed while the engine worked. Save over the row only
	// if it is still the version this task probed; the newer task redoes it.
	cur, err := s.store.GetVideoFile(ctx, f.ID)
	if errors.Is(err, catalog.ErrNotFound) {
		return nil
	}
	if err != nil {
		return fmt.Errorf("probe: %w", err)
	}
	if cur.Version != p.Version {
		return nil
	}
	cur.Container = info.Container
	cur.DurationMS = int64(info.DurationMS)
	cur.MediaInfo = raw
	cur.ProbedAt = s.now()
	if err := s.store.SaveVideoFile(ctx, &cur, tracksFrom(info)); err != nil {
		return fmt.Errorf("probe: %w", err)
	}
	return nil
}
