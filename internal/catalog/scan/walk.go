package scan

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path"
	"path/filepath"
	"strings"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/platform/tasks"
	"github.com/kownip/moss/internal/storage/local"
)

// enqueueBatch is how many files the walk indexes, stamps and turns into probe
// tasks at a time. A variable so tests can shrink it.
var enqueueBatch = 500

// walkState is the walk's checkpoint (saved on its task row, Q21). Everything
// the final result needs is in it, so a resumed walk continues the counts.
type walkState struct {
	// ScanID stamps every file the walk sees. A resumed walk keeps it, so the
	// removed-files pass needs no barrier.
	ScanID string `json:"scan_id"`
	// Last is the last directory whose own files are finished, in walk order
	// (a directory, then its subdirectories, each in name order). Nil before
	// the first one.
	Last *string `json:"last,omitempty"`
	// Unreadable lists the paths the walk could not read; files under them are
	// never flagged removed.
	Unreadable []string `json:"unreadable,omitempty"`
	Result     Result   `json:"result"`
}

// walk is the scan.walk handler: the old scanner's walking, indexing and
// cleaning phases as one resumable task. It visits directories in a fixed
// order, indexes and stamps the files of each, enqueues a probe task for every
// file that needs one, and saves a checkpoint after each directory. When the
// tree is done, live files without the scan's stamp are flagged removed.
func (s *Scanner) walk(ctx context.Context, t tasks.Task, rt tasks.Runtime) error {
	lib, err := s.store.GetLibrary(ctx, t.Key)
	if err != nil {
		if errors.Is(err, catalog.ErrNotFound) {
			return tasks.FatalToJob(fmt.Errorf("scan: %w", err))
		}
		return fmt.Errorf("scan: %w", err)
	}
	switch lib.Kind {
	case catalog.KindMovies, catalog.KindShows:
	default:
		return tasks.FatalToJob(fmt.Errorf("scan: library %q is %q, only movies and shows libraries are supported", lib.Name, lib.Kind))
	}
	if lib.StorageType != "local" {
		return tasks.FatalToJob(fmt.Errorf("scan: library %q has unsupported storage %q", lib.Name, lib.StorageType))
	}
	if st, err := os.Stat(lib.RootPath); err != nil || !st.IsDir() {
		return tasks.FatalToJob(fmt.Errorf("scan: library root %q is unavailable", lib.RootPath))
	}

	var st walkState
	if cp := rt.Checkpoint(); len(cp) > 0 {
		if err := json.Unmarshal(cp, &st); err != nil {
			return fmt.Errorf("scan: unreadable checkpoint: %w", err)
		}
	}
	if st.ScanID == "" {
		st.ScanID = newScanID()
	}
	rt.SaveCheckpoint(&st) // so a stop before the first directory ends still keeps the id
	w := &walker{s: s, rt: rt, lib: lib, st: &st, prio: t.Priority}
	w.resolve = s.ownerResolver(lib, func(kind, id string) {
		w.created = append(w.created, metadata.TitleRef{Kind: kind, ID: id})
	})
	if err := w.dir(ctx, ""); err != nil {
		return err
	}

	// Cleaning: live files this scan (or its earlier part) did not stamp.
	rt.Report(Progress{Phase: "cleaning", Found: st.Result.Found})
	now := s.now()
	gone, err := s.store.UnstampedFiles(ctx, lib.ID, st.ScanID)
	if err != nil {
		return fmt.Errorf("scan: %w", err)
	}
	for _, f := range gone {
		if err := ctx.Err(); err != nil {
			return err
		}
		if underAny(f.RelPath, st.Unreadable) {
			continue
		}
		s.engine.Invalidate(f.ID)
		if err := s.store.MarkFileRemoved(ctx, f.ID, now); err != nil {
			return fmt.Errorf("scan: %w", err)
		}
		st.Result.Removed++
	}
	if s.PurgeGrace >= 0 {
		n, err := s.store.PurgeRemoved(ctx, lib.ID, now.Add(-s.PurgeGrace))
		if err != nil {
			return fmt.Errorf("scan: %w", err)
		}
		st.Result.Purged = n
	}
	if err := s.store.TouchScan(ctx, lib.ID, now); err != nil {
		return fmt.Errorf("scan: %w", err)
	}
	rt.SetResult(func(json.RawMessage) any { return st.Result })
	rt.Report(Progress{Phase: "walked", Found: st.Result.Found})
	rt.Logger().Info("scan: walk finished",
		"found", st.Result.Found, "added", st.Result.Added, "updated", st.Result.Updated,
		"unchanged", st.Result.Unchanged, "restored", st.Result.Restored,
		"removed", st.Result.Removed, "purged", st.Result.Purged)
	return nil
}

func newScanID() string {
	var b [16]byte
	_, _ = rand.Read(b[:])
	return hex.EncodeToString(b[:])
}

type walker struct {
	s       *Scanner
	rt      tasks.Runtime
	lib     catalog.Library
	st      *walkState
	resolve ownerResolver
	prio    tasks.Priority
	// created holds the titles made since the last hand-off to metadata.
	created []metadata.TitleRef
}

// handOff passes the titles created so far to the library's metadata job (Q17,
// Q18), at the scan's priority. It runs after each batch of files, so a walk
// that stops and resumes does not lose the titles it made before the stop.
// Failing to start the lookups never fails the scan: the log says so, and a
// later refresh finds the titles.
func (w *walker) handOff(ctx context.Context) {
	if len(w.created) == 0 {
		return
	}
	refs := w.created
	w.created = nil
	if _, err := metadata.HandOff(ctx, w.rt, w.lib, w.prio, refs...); err != nil && ctx.Err() == nil {
		w.rt.Logger().Warn("scan: could not hand titles to the metadata job", "titles", len(refs), "error", err.Error())
	}
}

// dir visits rel (slash-separated, "" for the root): its video files first,
// then each subdirectory in name order. Directories at or before the
// checkpoint are not indexed again, and subtrees wholly before it are not read.
func (w *walker) dir(ctx context.Context, rel string) error {
	if err := ctx.Err(); err != nil {
		return err
	}
	done := w.st.Last != nil && dirCompare(rel, *w.st.Last) <= 0
	// A subtree wholly before the checkpoint is skipped. The checkpoint's own
	// directory and its ancestors are entered: their subdirectories may lie
	// after it.
	if done && dirCompare(rel, *w.st.Last) < 0 && !isAncestorDir(rel, *w.st.Last) {
		return nil
	}
	abs := filepath.Join(w.lib.RootPath, filepath.FromSlash(rel))
	entries, err := os.ReadDir(abs)
	if err != nil {
		if !done {
			w.unreadable(rel, err)
			w.checkpoint(ctx, rel)
		}
		return nil
	}
	if !done {
		var names []string
		for _, e := range entries {
			if !e.IsDir() && IsVideoFile(e.Name()) {
				names = append(names, e.Name())
			}
		}
		for start := 0; start < len(names); start += enqueueBatch {
			if err := w.files(ctx, rel, names[start:min(start+enqueueBatch, len(names))]); err != nil {
				return err
			}
		}
	}
	if !done {
		w.checkpoint(ctx, rel) // this directory's files are finished; its subdirectories follow
	}
	for _, e := range entries {
		if !e.IsDir() || strings.HasPrefix(e.Name(), ".") {
			continue
		}
		if err := w.dir(ctx, path.Join(rel, e.Name())); err != nil {
			return err
		}
	}
	return nil
}

func (w *walker) checkpoint(ctx context.Context, rel string) {
	w.st.Last = &rel
	w.rt.SaveCheckpoint(w.st)
	if w.s.afterDir != nil {
		w.s.afterDir(ctx, rel)
	}
}

func (w *walker) unreadable(rel string, err error) {
	if rel == "" {
		rel = "."
	}
	w.st.Unreadable = append(w.st.Unreadable, rel)
	w.st.Result.addFailures([]FileError{{RelPath: rel, Message: err.Error()}})
}

// files indexes one batch of video files of directory dir: stats them, looks
// up their rows, creates or updates rows, stamps all of them with the scan id
// and enqueues probe tasks for those that need one.
func (w *walker) files(ctx context.Context, dir string, names []string) error {
	s, res := w.s, &w.st.Result
	type onDisk struct {
		rel  string
		info os.FileInfo
	}
	var found []onDisk
	for _, name := range names {
		rel := path.Join(dir, name)
		info, err := os.Stat(filepath.Join(w.lib.RootPath, filepath.FromSlash(rel))) // follows symlinks, like local.Source
		if err != nil {
			if !errors.Is(err, fs.ErrNotExist) { // a dangling symlink counts as missing
				w.unreadable(rel, err)
			}
			continue
		}
		if info.Mode().IsRegular() {
			found = append(found, onDisk{rel, info})
		}
	}
	rels := make([]string, len(found))
	for i, d := range found {
		rels[i] = d.rel
	}
	existing, err := s.store.FilesByPath(ctx, w.lib.ID, rels)
	if err != nil {
		return fmt.Errorf("scan: %w", err)
	}

	var (
		stamp  = make([]string, 0, len(found))
		probes []tasks.NewTask
	)
	probe := func(f catalog.VideoFile) {
		probes = append(probes, probeTask(f))
	}
	for _, d := range found {
		res.Found++
		version := local.VersionOf(d.info)
		ex, ok := existing[d.rel]
		switch {
		case !ok:
			o, keep, err := w.resolve(ctx, d.rel)
			if err != nil {
				return err
			}
			if !keep {
				continue
			}
			f := catalog.VideoFile{
				OwnerKind: o.kind, OwnerID: o.id, LibraryID: w.lib.ID,
				RelPath: d.rel, Size: d.info.Size(), MTime: d.info.ModTime(),
				Version: version, Edition: o.edition,
			}
			if err := s.store.SaveVideoFile(ctx, &f, nil); err != nil {
				return fmt.Errorf("scan: %w", err)
			}
			res.Added++
			stamp = append(stamp, f.ID)
			probe(f)
		case ex.Version != version:
			s.engine.Invalidate(ex.ID)
			ex.Size, ex.MTime, ex.Version = d.info.Size(), d.info.ModTime(), version
			ex.MediaInfo, ex.ProbedAt, ex.RemovedAt = nil, timeZero, timeZero
			if err := s.store.SaveVideoFile(ctx, &ex, nil); err != nil {
				return fmt.Errorf("scan: %w", err)
			}
			res.Updated++
			stamp = append(stamp, ex.ID)
			probe(ex)
		case ex.ProbedAt.IsZero():
			// Never probed, or the probe failed: ask again. A failed task of
			// this version blocks the new one (the kind is SkipIfFailed), so a
			// broken file is retried by the idle retries, not by every scan.
			if ex.Removed() {
				if err := s.store.MarkFileRestored(ctx, ex.ID); err != nil {
					return fmt.Errorf("scan: %w", err)
				}
			}
			res.Updated++
			stamp = append(stamp, ex.ID)
			probe(ex)
		case ex.Removed():
			if err := s.store.MarkFileRestored(ctx, ex.ID); err != nil {
				return fmt.Errorf("scan: %w", err)
			}
			res.Restored++
			stamp = append(stamp, ex.ID)
		default:
			res.Unchanged++
			stamp = append(stamp, ex.ID)
		}
	}
	if err := s.store.StampFiles(ctx, stamp, w.st.ScanID); err != nil {
		return fmt.Errorf("scan: %w", err)
	}
	if err := w.rt.Enqueue(ctx, probes...); err != nil {
		return fmt.Errorf("scan: %w", err)
	}
	w.handOff(ctx)
	w.rt.Report(Progress{Phase: "walking", Found: res.Found, Dir: dir})
	return nil
}

// dirCompare orders directories the way the walk visits them: a directory
// before its subdirectories, siblings by name. It returns -1, 0 or 1.
func dirCompare(a, b string) int {
	as, bs := dirParts(a), dirParts(b)
	for i := 0; i < len(as) && i < len(bs); i++ {
		if c := strings.Compare(as[i], bs[i]); c != 0 {
			return c
		}
	}
	switch {
	case len(as) < len(bs):
		return -1
	case len(as) > len(bs):
		return 1
	}
	return 0
}

func dirParts(rel string) []string {
	if rel == "" {
		return nil
	}
	return strings.Split(rel, "/")
}

// isAncestorDir reports whether dir is a proper ancestor of other ("" is
// everyone's ancestor).
func isAncestorDir(dir, other string) bool {
	return dir == "" && other != "" || other != dir && strings.HasPrefix(other, dir+"/")
}
