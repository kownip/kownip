package store

import (
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
)

// markerName is the file that proves a work directory was created by vod, so a
// later start may empty it. Without it, a non-empty directory is never touched.
const markerName = ".vod-transcode"

const markerText = "vod transcode work directory: its contents are deleted at start and at close\n"

// diskBackend stores each segment as WorkDir/<stream>/seg-<k>.ts. Uploads are
// staged as temp files in the stream directory, so a commit is a rename within
// one directory.
type diskBackend struct {
	dir string // absolute WorkDir
}

func segPath(root string, k key) string {
	return filepath.Join(root, k.stream, fmt.Sprintf("seg-%d.ts", k.k))
}

func (b *diskBackend) stage(stream string, r io.Reader, limit int64) (staged, error) {
	dir := filepath.Join(b.dir, stream)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, fmt.Errorf("transcode store: %w", err)
	}
	f, err := os.CreateTemp(dir, ".tmp-*")
	if err != nil {
		return nil, fmt.Errorf("transcode store: %w", err)
	}
	name := f.Name()
	n, err := io.Copy(f, io.LimitReader(r, limit+1))
	if err == nil && n > limit {
		err = ErrTooLarge
	}
	if cerr := f.Close(); err == nil {
		err = cerr
	}
	if err != nil {
		_ = os.Remove(name)
		return nil, err
	}
	return &diskStaged{root: b.dir, tmp: name, n: n}, nil
}

func (b *diskBackend) open(e *entry) (io.ReadSeeker, io.Closer, error) {
	f, err := os.Open(segPath(b.dir, e.key))
	if err != nil {
		return nil, nil, fmt.Errorf("transcode store: %w", err)
	}
	return f, f, nil
}

func (b *diskBackend) remove(e *entry) error {
	err := os.Remove(segPath(b.dir, e.key))
	if err != nil && !errors.Is(err, fs.ErrNotExist) {
		return fmt.Errorf("transcode store: %w", err)
	}
	return nil
}

// clear deletes everything in WorkDir except the marker. The marker stays so the
// next start knows the directory is vod's.
func (b *diskBackend) clear() error {
	entries, err := os.ReadDir(b.dir)
	if err != nil {
		return fmt.Errorf("transcode store: %w", err)
	}
	var errs []error
	for _, e := range entries {
		if e.Name() == markerName {
			continue
		}
		if err := os.RemoveAll(filepath.Join(b.dir, e.Name())); err != nil {
			errs = append(errs, err)
		}
	}
	return errors.Join(errs...)
}

type diskStaged struct {
	root string
	tmp  string
	n    int64
}

func (s *diskStaged) size() int64 { return s.n }

// commit links the temp file to its segment name. os.Link refuses an existing
// name, so the first copy wins even if two uploads race past the map check.
func (s *diskStaged) commit(e *entry) error {
	if err := os.Link(s.tmp, segPath(s.root, e.key)); err != nil {
		if errors.Is(err, fs.ErrExist) {
			return errExists
		}
		return fmt.Errorf("transcode store: %w", err)
	}
	// The segment is in place; a temp name left by a failed remove is deleted at
	// the next start or close.
	_ = os.Remove(s.tmp)
	return nil
}

func (s *diskStaged) discard() {
	_ = os.Remove(s.tmp)
}

// prepareWorkDir creates dir with its marker, or empties a directory that has
// the marker, or adopts an empty directory. A non-empty directory without the
// marker is refused.
func prepareWorkDir(dir string) error {
	marker := filepath.Join(dir, markerName)
	info, err := os.Stat(dir)
	switch {
	case errors.Is(err, fs.ErrNotExist):
		if err := os.MkdirAll(dir, 0o700); err != nil {
			return fmt.Errorf("transcode store: %w", err)
		}
		return writeMarker(marker)
	case err != nil:
		return fmt.Errorf("transcode store: %w", err)
	case !info.IsDir():
		return fmt.Errorf("transcode store: %s is not a directory", dir)
	}

	entries, err := os.ReadDir(dir)
	if err != nil {
		return fmt.Errorf("transcode store: %w", err)
	}
	if _, err := os.Stat(marker); err == nil {
		for _, e := range entries {
			if e.Name() == markerName {
				continue
			}
			if err := os.RemoveAll(filepath.Join(dir, e.Name())); err != nil {
				return fmt.Errorf("transcode store: %w", err)
			}
		}
		return nil
	}
	if len(entries) > 0 {
		return fmt.Errorf("transcode store: %s is not empty and has no %s marker; refusing to use it", dir, markerName)
	}
	return writeMarker(marker)
}

func writeMarker(path string) error {
	if err := os.WriteFile(path, []byte(markerText), 0o600); err != nil {
		return fmt.Errorf("transcode store: %w", err)
	}
	return nil
}
