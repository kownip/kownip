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
	if _, err := s.probeAndSave(ctx, f); err != nil {
		if errors.Is(err, vodengine.ErrUnsupportedFormat) {
			// The parser understood the file and refused it: more attempts
			// would say the same. The idle retries still follow.
			return tasks.Permanent(err)
		}
		if errors.Is(err, errBadMediaInfo) {
			return tasks.Permanent(err)
		}
		return err
	}
	return nil
}

var errBadMediaInfo = errors.New("probe: media info does not encode")

// ProbeNow probes one file right away and returns the saved row. It is for a
// person who asked to play a file the scan has not reached yet, so it skips
// the queue. A file that already has a probe result is returned as is. The
// caller sets the deadline through ctx. Any scheduled probe task for the file
// finds it probed and does nothing.
func (s *Scanner) ProbeNow(ctx context.Context, fileID string) (catalog.VideoFile, error) {
	f, err := s.store.GetVideoFile(ctx, fileID)
	if err != nil {
		return catalog.VideoFile{}, fmt.Errorf("probe: %w", err)
	}
	if f.Removed() {
		return catalog.VideoFile{}, fmt.Errorf("probe: %w", catalog.ErrNotFound)
	}
	if !f.ProbedAt.IsZero() && len(f.MediaInfo) > 0 {
		return f, nil
	}
	return s.probeAndSave(ctx, f)
}

// probeAndSave asks the engine about f and saves the media info and tracks.
// The file may have changed while the engine worked; the row is saved over
// only if it is still the version f had. When it is not, the row is returned
// unsaved and the newer probe task redoes it.
func (s *Scanner) probeAndSave(ctx context.Context, f catalog.VideoFile) (catalog.VideoFile, error) {
	info, err := s.engine.Probe(ctx, f.ID)
	if err != nil {
		return catalog.VideoFile{}, err
	}
	raw, err := json.Marshal(info)
	if err != nil {
		return catalog.VideoFile{}, fmt.Errorf("%w: %v", errBadMediaInfo, err)
	}
	cur, err := s.store.GetVideoFile(ctx, f.ID)
	if errors.Is(err, catalog.ErrNotFound) {
		return catalog.VideoFile{}, nil
	}
	if err != nil {
		return catalog.VideoFile{}, fmt.Errorf("probe: %w", err)
	}
	if cur.Version != f.Version {
		return cur, nil
	}
	cur.Container = info.Container
	cur.DurationMS = int64(info.DurationMS)
	cur.MediaInfo = raw
	cur.ProbedAt = s.now()
	if err := s.store.SaveVideoFile(ctx, &cur, tracksFrom(info)); err != nil {
		return catalog.VideoFile{}, fmt.Errorf("probe: %w", err)
	}
	return cur, nil
}
