package scan

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/vodengine"
)

const (
	DefaultPurgeGrace = 30 * 24 * time.Hour

	// maxFailed caps Result.Failed so one scan over a broken library cannot
	// produce an unbounded response. Result.FailedTotal keeps the real count.
	maxFailed = 100
)

// Scanner brings the catalog in line with the files of a movies or shows
// library. It does its work as scheduler tasks: Register adds the scan.walk and
// probe kinds.
type Scanner struct {
	store  *catalog.Store
	engine vodengine.Engine

	PurgeGrace time.Duration // how long removed files are kept; negative disables purging

	now func() time.Time
	// afterDir, when set, runs after each directory's checkpoint is saved; a
	// test hook that holds a walk at a known place.
	afterDir func(ctx context.Context, rel string)
}

func New(store *catalog.Store, engine vodengine.Engine) *Scanner {
	return &Scanner{
		store:      store,
		engine:     engine,
		PurgeGrace: DefaultPurgeGrace,
		now:        time.Now,
	}
}

// Result counts what one scan did.
type Result struct {
	Found     int         `json:"found"`   // video files seen on disk (a shows library also counts files it cannot map to an episode)
	Added     int         `json:"added"`   // new files
	Updated   int         `json:"updated"` // changed files, plus files whose earlier probe failed
	Unchanged int         `json:"unchanged"`
	Restored  int         `json:"restored"` // removed files that came back unchanged
	Removed   int         `json:"removed"`  // files that disappeared
	Purged    int         `json:"purged"`   // removed files deleted after the grace period
	Failed    []FileError `json:"failed"`   // at most maxFailed failures
	// FailedTotal counts every failed file, including those beyond the cap.
	FailedTotal int `json:"failed_total"`
	// Outcome summarises the run: ok, partial or all_failed. Empty on a zero
	// Result that never ran a scan.
	Outcome Outcome `json:"outcome,omitempty"`
}

// Outcome describes how a scan ended.
type Outcome string

const (
	// OutcomeOK means no file failed.
	OutcomeOK Outcome = "ok"
	// OutcomePartial means some files failed and at least one succeeded.
	OutcomePartial Outcome = "partial"
	// OutcomeAllFailed means every processed file failed, and at least one did.
	OutcomeAllFailed Outcome = "all_failed"
)

// classifyOutcome returns the outcome for succeeded files processed without
// error and failed files counted by FailedTotal. A scan that processed no files
// is ok.
func classifyOutcome(succeeded, failed int) Outcome {
	switch {
	case failed == 0:
		return OutcomeOK
	case succeeded > 0:
		return OutcomePartial
	default:
		return OutcomeAllFailed
	}
}

// MarshalJSON writes an empty failure list as [] rather than null, so clients
// can always iterate it.
func (r Result) MarshalJSON() ([]byte, error) {
	type plain Result
	if r.Failed == nil {
		r.Failed = []FileError{}
	}
	return json.Marshal(plain(r))
}

// addFailures records errs, counting all of them in FailedTotal but keeping at
// most maxFailed entries in Failed.
func (r *Result) addFailures(errs []FileError) {
	r.FailedTotal += len(errs)
	room := maxFailed - len(r.Failed)
	if room <= 0 {
		return
	}
	if len(errs) > room {
		errs = errs[:room]
	}
	r.Failed = append(r.Failed, errs...)
}

type FileError struct {
	RelPath string `json:"path"`
	Message string `json:"message"`
}

// Progress is the job progress of a running walk. Probing progress is the job's
// task counters; the walk knows no total, so clients show no bar for it.
type Progress struct {
	Phase string `json:"phase"` // walking, cleaning or walked
	Found int    `json:"found"` // video files seen on disk so far
	Dir   string `json:"dir"`   // the directory being walked, relative to the root
}

// ownerResolver returns the resolver for the library's kind. A movies library
// resolves every video file to a movie; a shows library resolves episode files
// and skips the rest.
//
// created, when set, is called with the kind and id of every movie or series the
// resolver creates, so the walk can hand new titles to the metadata job.
func (s *Scanner) ownerResolver(lib catalog.Library, created func(kind, id string)) ownerResolver {
	if lib.Kind == catalog.KindShows {
		x := newShowIndex(s.store, lib.ID)
		x.created = created
		return x.ownerFor
	}
	movieIDs := map[string]string{}
	return func(ctx context.Context, rel string) (owner, bool, error) {
		parsed := ParseMovie(rel)
		id, err := s.movieFor(ctx, lib.ID, parsed, movieIDs, created)
		if err != nil {
			return owner{}, false, err
		}
		return owner{kind: catalog.OwnerMovie, id: id, edition: parsed.Edition}, true, nil
	}
}

func (s *Scanner) movieFor(ctx context.Context, libraryID string, p ParsedMovie, cache map[string]string, created func(kind, id string)) (string, error) {
	key := p.Key()
	if id, ok := cache[key]; ok {
		return id, nil
	}
	m, err := s.store.FindMovie(ctx, libraryID, p.Title, p.Year)
	if errors.Is(err, catalog.ErrNotFound) {
		m = catalog.Movie{LibraryID: libraryID, Title: p.Title, SortTitle: SortTitle(p.Title), Year: p.Year}
		err = s.store.CreateMovie(ctx, &m)
		if err == nil && created != nil {
			created(catalog.OwnerMovie, m.ID)
		}
	}
	if err != nil {
		return "", fmt.Errorf("scan: %w", err)
	}
	cache[key] = m.ID
	return m.ID, nil
}

// audioProfile names the audio profile the probe can see. Only a codec whose
// name is itself the profile is named today: TrueHD. DTS-HD MA, E-AC-3 JOC and
// Atmos need data the probe does not report yet, so those stay empty.
func audioProfile(t vodengine.Track) string {
	if t.Type == vodengine.TrackAudio && t.CodecName == "truehd" {
		return "truehd"
	}
	return ""
}

func tracksFrom(info *vodengine.MediaInfo) []catalog.Track {
	tracks := make([]catalog.Track, 0, len(info.Tracks))
	for _, t := range info.Tracks {
		track := catalog.Track{
			Type: string(t.Type), Number: t.Number, Codec: t.CodecName,
			Language: t.Language, Title: t.Title, Default: t.Default, Forced: t.Forced,
		}
		if t.Video != nil {
			track.Width, track.Height = t.Video.Width, t.Video.Height
			track.HDRFormat = t.Video.HDR
		}
		if t.Audio != nil {
			track.Channels = t.Audio.Channels
		}
		track.Profile = audioProfile(t)
		tracks = append(tracks, track)
	}
	return tracks
}

func underAny(rel string, prefixes []string) bool {
	for _, p := range prefixes {
		if rel == p || strings.HasPrefix(rel, p+"/") {
			return true
		}
	}
	return false
}
