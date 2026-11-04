package scan

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"log/slog"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/jobs"
	"github.com/kownip/moss/internal/storage/local"
	"github.com/kownip/moss/internal/vodengine"
)

const (
	DefaultWorkers    = 4
	DefaultPurgeGrace = 30 * 24 * time.Hour

	// maxFailed caps Result.Failed so one scan over a broken library cannot
	// produce an unbounded response. Result.FailedTotal keeps the real count.
	maxFailed = 100
)

// Scanner brings the catalog in line with the files of a movies or shows
// library.
type Scanner struct {
	store  *catalog.Store
	engine vodengine.Engine

	Workers    int           // concurrent probes
	PurgeGrace time.Duration // how long removed files are kept; negative disables purging
	Logger     *slog.Logger

	now func() time.Time
}

func New(store *catalog.Store, engine vodengine.Engine) *Scanner {
	return &Scanner{
		store:      store,
		engine:     engine,
		Workers:    DefaultWorkers,
		PurgeGrace: DefaultPurgeGrace,
		Logger:     slog.Default(),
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

type diskFile struct {
	rel  string // slash-separated, relative to the library root
	info os.FileInfo
}

// Progress is a snapshot of a running scan.
type Progress struct {
	Phase   string `json:"phase"`    // walking, indexing, probing or cleaning
	Found   int    `json:"found"`    // video files seen on disk
	ToProbe int    `json:"to_probe"` // files that need probing
	Probed  int    `json:"probed"`   // files probed so far, successfully or not

	// PhaseDone and PhaseTotal are the x-of-y counters for the current phase.
	// Walking has no known total, so PhaseTotal is omitted there and clients
	// show no bar. Both are omitted while they are still zero.
	PhaseDone  int `json:"phase_done,omitempty"`
	PhaseTotal int `json:"phase_total,omitempty"`
}

// Scan walks the library, probes new and changed files, flags missing ones and
// purges old removals. A failure on one file is recorded in Result.Failed and
// does not stop the scan. If the root or a subdirectory cannot be read, the
// files beneath it are left alone instead of being flagged as removed.
func (s *Scanner) Scan(ctx context.Context, libraryID string) (Result, error) {
	return s.ScanWithProgress(ctx, libraryID, nil)
}

// ScanWithProgress is Scan, reporting progress to report (which may be nil).
// report is called from several goroutines and must be safe for that.
func (s *Scanner) ScanWithProgress(ctx context.Context, libraryID string, report func(Progress)) (Result, error) {
	if report == nil {
		report = func(Progress) {}
	}
	// Per-file lines go to the job's log ring. A scan run outside a job (the
	// scheduler) has no ring, so they are discarded.
	log := jobs.Logger(ctx)
	if log == nil {
		log = slog.New(slog.DiscardHandler)
	}
	var res Result
	lib, err := s.store.GetLibrary(ctx, libraryID)
	if err != nil {
		return res, fmt.Errorf("scan: %w", err)
	}
	switch lib.Kind {
	case catalog.KindMovies, catalog.KindShows:
	default:
		return res, fmt.Errorf("scan: library %q is %q, only movies and shows libraries are supported", lib.Name, lib.Kind)
	}
	if lib.StorageType != "local" {
		return res, fmt.Errorf("scan: library %q has unsupported storage %q", lib.Name, lib.StorageType)
	}
	if st, err := os.Stat(lib.RootPath); err != nil || !st.IsDir() {
		return res, fmt.Errorf("scan: library root %q is unavailable", lib.RootPath)
	}

	report(Progress{Phase: "walking"})
	found, unreadable, walkErrs := walk(lib.RootPath, func(n int) {
		report(Progress{Phase: "walking", Found: n, PhaseDone: n})
	})
	res.Found = len(found)
	res.addFailures(walkErrs)
	// Failures recorded so far came from walking, not from probing: no added or
	// updated file corresponds to them.
	walkFailures := res.FailedTotal
	if err := ctx.Err(); err != nil {
		return res, err
	}
	report(Progress{Phase: "indexing", Found: res.Found, PhaseTotal: res.Found})

	stored, err := s.store.ListVideoFiles(ctx, lib.ID)
	if err != nil {
		return res, fmt.Errorf("scan: %w", err)
	}
	existing := make(map[string]catalog.VideoFile, len(stored))
	for _, f := range stored {
		existing[f.RelPath] = f
	}

	// Phase 1, sequential: decide what each file needs and create owner and
	// file rows, so concurrent probes never race on owner creation and every
	// id handed to Probe is already resolvable by the Source.
	var toProbe []catalog.VideoFile
	resolve := s.ownerResolver(lib)
	seen := make(map[string]bool, len(found))
	for i, d := range found {
		report(Progress{Phase: "indexing", Found: res.Found, PhaseDone: i, PhaseTotal: res.Found})
		seen[d.rel] = true
		version := local.VersionOf(d.info)
		ex, ok := existing[d.rel]
		switch {
		case !ok:
			o, keep, err := resolve(ctx, d.rel)
			if err != nil {
				return res, err
			}
			if !keep {
				continue
			}
			f := catalog.VideoFile{
				OwnerKind: o.kind, OwnerID: o.id, LibraryID: lib.ID,
				RelPath: d.rel, Size: d.info.Size(), MTime: d.info.ModTime(),
				Version: version, Edition: o.edition,
			}
			if err := s.store.SaveVideoFile(ctx, &f, nil); err != nil {
				return res, fmt.Errorf("scan: %w", err)
			}
			res.Added++
			if jobs.Sample(i) {
				log.Info("scan: file added", "path", d.rel)
			}
			toProbe = append(toProbe, f)
		case ex.Version != version:
			s.engine.Invalidate(ex.ID)
			ex.Size, ex.MTime, ex.Version = d.info.Size(), d.info.ModTime(), version
			ex.MediaInfo, ex.ProbedAt, ex.RemovedAt = nil, time.Time{}, time.Time{}
			if err := s.store.SaveVideoFile(ctx, &ex, nil); err != nil {
				return res, fmt.Errorf("scan: %w", err)
			}
			res.Updated++
			if jobs.Sample(i) {
				log.Info("scan: file changed", "path", d.rel, "reason", "modified")
			}
			toProbe = append(toProbe, ex)
		case ex.ProbedAt.IsZero():
			// An earlier probe failed; try again.
			ex.RemovedAt = time.Time{}
			res.Updated++
			if jobs.Sample(i) {
				log.Info("scan: file changed", "path", d.rel, "reason", "probe retry")
			}
			toProbe = append(toProbe, ex)
		case ex.Removed():
			if err := s.store.MarkFileRestored(ctx, ex.ID); err != nil {
				return res, fmt.Errorf("scan: %w", err)
			}
			res.Restored++
			if jobs.Sample(i) {
				log.Info("scan: file restored", "path", d.rel)
			}
		default:
			res.Unchanged++
		}
	}
	report(Progress{Phase: "indexing", Found: res.Found, PhaseDone: res.Found, PhaseTotal: res.Found})

	// Phase 2, concurrent: probe and record.
	report(Progress{Phase: "probing", Found: res.Found, ToProbe: len(toProbe), PhaseTotal: len(toProbe)})
	res.addFailures(s.probeAll(ctx, toProbe, log, func(done int) {
		report(Progress{
			Phase: "probing", Found: res.Found, ToProbe: len(toProbe), Probed: done,
			PhaseDone: done, PhaseTotal: len(toProbe),
		})
	}))
	probeFailures := res.FailedTotal - walkFailures
	if err := ctx.Err(); err != nil {
		return res, err
	}

	// Phase 3: files that vanished.
	report(Progress{
		Phase: "cleaning", Found: res.Found, ToProbe: len(toProbe), Probed: len(toProbe),
		PhaseTotal: len(stored),
	})
	now := s.now()
	for i, ex := range stored {
		report(Progress{
			Phase: "cleaning", Found: res.Found, ToProbe: len(toProbe), Probed: len(toProbe),
			PhaseDone: i, PhaseTotal: len(stored),
		})
		if seen[ex.RelPath] || ex.Removed() || underAny(ex.RelPath, unreadable) {
			continue
		}
		s.engine.Invalidate(ex.ID)
		if err := s.store.MarkFileRemoved(ctx, ex.ID, now); err != nil {
			return res, fmt.Errorf("scan: %w", err)
		}
		res.Removed++
		if jobs.Sample(res.Removed - 1) {
			log.Info("scan: file removed", "path", ex.RelPath)
		}
	}
	report(Progress{
		Phase: "cleaning", Found: res.Found, ToProbe: len(toProbe), Probed: len(toProbe),
		PhaseDone: len(stored), PhaseTotal: len(stored),
	})

	if s.PurgeGrace >= 0 {
		n, err := s.store.PurgeRemoved(ctx, lib.ID, now.Add(-s.PurgeGrace))
		if err != nil {
			return res, fmt.Errorf("scan: %w", err)
		}
		res.Purged = n
	}
	if err := s.store.TouchScan(ctx, lib.ID, now); err != nil {
		return res, fmt.Errorf("scan: %w", err)
	}
	// Added and Updated count a file before its probe, so a probe failure still
	// appears in them. Subtract those failures to count files that were
	// processed without error; walk failures have no matching file counter and
	// do not reduce it. This is the conservative reading of "succeeded".
	succeeded := res.Added + res.Updated + res.Unchanged + res.Restored - probeFailures
	res.Outcome = classifyOutcome(succeeded, res.FailedTotal)
	log.Info("scan: finished",
		"found", res.Found, "added", res.Added, "updated", res.Updated,
		"unchanged", res.Unchanged, "restored", res.Restored,
		"removed", res.Removed, "purged", res.Purged, "failed", res.FailedTotal)
	return res, nil
}

// ownerResolver returns the resolver for the library's kind. A movies library
// resolves every video file to a movie; a shows library resolves episode files
// and skips the rest.
func (s *Scanner) ownerResolver(lib catalog.Library) ownerResolver {
	if lib.Kind == catalog.KindShows {
		return newShowIndex(s.store, lib.ID).ownerFor
	}
	movieIDs := map[string]string{}
	return func(ctx context.Context, rel string) (owner, bool, error) {
		parsed := ParseMovie(rel)
		id, err := s.movieFor(ctx, lib.ID, parsed, movieIDs)
		if err != nil {
			return owner{}, false, err
		}
		return owner{kind: catalog.OwnerMovie, id: id, edition: parsed.Edition}, true, nil
	}
}

func (s *Scanner) movieFor(ctx context.Context, libraryID string, p ParsedMovie, cache map[string]string) (string, error) {
	key := p.Key()
	if id, ok := cache[key]; ok {
		return id, nil
	}
	m, err := s.store.FindMovie(ctx, libraryID, p.Title, p.Year)
	if errors.Is(err, catalog.ErrNotFound) {
		m = catalog.Movie{LibraryID: libraryID, Title: p.Title, SortTitle: SortTitle(p.Title), Year: p.Year}
		err = s.store.CreateMovie(ctx, &m)
	}
	if err != nil {
		return "", fmt.Errorf("scan: %w", err)
	}
	cache[key] = m.ID
	return m.ID, nil
}

// probeAll probes files with a pool of workers and returns the failures.
// onProbed is told how many files are done after each one, in order.
func (s *Scanner) probeAll(ctx context.Context, files []catalog.VideoFile, log *slog.Logger, onProbed func(done int)) []FileError {
	workers := s.Workers
	if workers < 1 {
		workers = 1
	}
	var (
		wg     sync.WaitGroup
		mu     sync.Mutex
		failed []FileError
		done   int
		queue  = make(chan catalog.VideoFile)
	)
	finish := func(rel string, err error) {
		mu.Lock()
		at := done
		done++
		if err != nil {
			failed = append(failed, FileError{RelPath: rel, Message: err.Error()})
		}
		onProbed(done)
		mu.Unlock()
		if err != nil {
			s.Logger.Warn("scan: probe failed", "path", rel, "error", err)
			if jobs.Sample(at) {
				log.Warn("scan: probe failed", "path", rel, "error", err)
			}
		}
	}
	for i := 0; i < workers; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for f := range queue {
				finish(f.RelPath, s.probeOne(ctx, f))
			}
		}()
	}
	for _, f := range files {
		if ctx.Err() != nil {
			break
		}
		queue <- f
	}
	close(queue)
	wg.Wait()
	return failed
}

// probeOne probes and records one file. A panic inside the engine (a malformed
// file hitting a parser bug) becomes an error for that file instead of taking
// the server down.
func (s *Scanner) probeOne(ctx context.Context, f catalog.VideoFile) (err error) {
	defer func() {
		if r := recover(); r != nil {
			err = fmt.Errorf("probe panicked: %v", r)
		}
	}()
	info, err := s.engine.Probe(ctx, f.ID)
	if err != nil {
		return err
	}
	raw, err := json.Marshal(info)
	if err != nil {
		return err
	}
	f.Container = info.Container
	f.DurationMS = int64(info.DurationMS)
	f.MediaInfo = raw
	f.ProbedAt = s.now()
	return s.store.SaveVideoFile(ctx, &f, tracksFrom(info))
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

// walk lists the video files under root, calling onFound with the count so far
// after each one. Hidden directories are skipped, symlinked files are followed,
// and anything that could not be read is reported both as an error and as an
// unreadable path.
func walk(root string, onFound func(found int)) (found []diskFile, unreadable []string, errs []FileError) {
	_ = filepath.WalkDir(root, func(p string, d fs.DirEntry, err error) error {
		rel, relErr := filepath.Rel(root, p)
		if relErr != nil {
			return nil
		}
		rel = filepath.ToSlash(rel)
		if err != nil {
			errs = append(errs, FileError{RelPath: rel, Message: err.Error()})
			unreadable = append(unreadable, rel)
			if d != nil && d.IsDir() {
				return fs.SkipDir
			}
			return nil
		}
		if rel == "." {
			return nil
		}
		if d.IsDir() {
			if strings.HasPrefix(d.Name(), ".") {
				return fs.SkipDir
			}
			return nil
		}
		if !IsVideoFile(d.Name()) {
			return nil
		}
		info, err := os.Stat(p) // follows symlinks, like local.Source
		if err != nil {
			if !errors.Is(err, fs.ErrNotExist) { // a dangling symlink counts as missing
				errs = append(errs, FileError{RelPath: rel, Message: err.Error()})
				unreadable = append(unreadable, rel)
			}
			return nil
		}
		if info.Mode().IsRegular() {
			found = append(found, diskFile{rel: rel, info: info})
			if onFound != nil {
				onFound(len(found))
			}
		}
		return nil
	})
	return found, unreadable, errs
}

func underAny(rel string, prefixes []string) bool {
	for _, p := range prefixes {
		if rel == p || strings.HasPrefix(rel, p+"/") {
			return true
		}
	}
	return false
}
