package settings

import (
	"context"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
)

// workDirKey is the one path setting the API may change. vod keeps its
// transcoded segments there, so the directory must be one moss can create,
// write and never scan as media.
const workDirKey = "MOSS_TRANSCODE_WORK_DIR"

// vodMarker is the file vod writes into a work dir it creates. vod clears a
// directory that carries it at startup and refuses a non-empty one without it.
// The name must match vod's internal/transcode/store.markerName.
const vodMarker = ".vod-transcode"

// LibraryRoots lists the root path of every library. The work dir check uses
// it so vod's segments are never placed where a scan would index them.
// internal/app implements it over the catalog.
type LibraryRoots interface {
	RootPaths(ctx context.Context) ([]string, error)
}

// CheckStoredWorkDir reports why a stored work dir cannot be used at boot, or
// nil when it can. It applies the rules of a PATCH, except that a non-empty
// directory carrying vod's marker is accepted, because vod clears it at
// startup. Nothing is left behind: a directory created to test the path is
// removed again.
func CheckStoredWorkDir(raw string, roots []string) error {
	_, created, err := prepareWorkDir(raw, roots, "", true)
	removeDirs(created)
	return err
}

// checkWorkDir validates a new work dir and returns its resolved path, the one
// that is stored. Nothing is stored when it returns an error. A directory that
// does not exist is created with mode 0700; one that exists must be empty
// unless it is the directory the process already uses, because vod refuses a
// non-empty directory it did not create and clears a marked one at startup.
func (s *Service) checkWorkDir(ctx context.Context, raw string) (string, error) {
	roots, err := s.libraryRoots(ctx)
	if err != nil {
		return "", err
	}
	resolved, _, err := prepareWorkDir(raw, roots, s.runningWorkDir, false)
	if err != nil {
		return "", invalidValue(workDirKey, err.Error())
	}
	return resolved, nil
}

// prepareWorkDir checks raw as a work dir and returns its resolved path and the
// directories it created, which the caller keeps or removes. running is the
// directory in use, which may stay as it is. adoptMarked accepts a non-empty
// directory that carries vod's marker.
func prepareWorkDir(raw string, roots []string, running string, adoptMarked bool) (string, []string, error) {
	if !filepath.IsAbs(raw) {
		return "", nil, errors.New("must be an absolute path")
	}
	resolved, err := resolveDir(raw)
	if err != nil {
		return "", nil, fmt.Errorf("cannot resolve the path: %w", err)
	}
	if err := checkLibraryRoots(resolved, roots); err != nil {
		return "", nil, err
	}

	var created []string
	info, err := os.Stat(resolved)
	switch {
	case errors.Is(err, fs.ErrNotExist):
		created, err = makeDirs(resolved)
		if err != nil {
			return "", nil, fmt.Errorf("cannot create the directory: %w", err)
		}
	case err != nil:
		return "", nil, fmt.Errorf("cannot read the directory: %w", err)
	case !info.IsDir():
		return "", nil, errors.New("is not a directory")
	default:
		if err := checkReusable(resolved, running, adoptMarked); err != nil {
			return "", nil, err
		}
	}

	if err := probeWritable(resolved); err != nil {
		removeDirs(created)
		return "", nil, fmt.Errorf("the directory is not writable by moss: %w", err)
	}
	return resolved, created, nil
}

// checkReusable accepts an existing directory that is the running one, is
// empty, or, when adoptMarked is set, carries vod's marker.
func checkReusable(dir, running string, adoptMarked bool) error {
	if samePath(dir, running) {
		return nil
	}
	entries, err := os.ReadDir(dir)
	if err != nil {
		return fmt.Errorf("cannot read the directory: %w", err)
	}
	if len(entries) == 0 {
		return nil
	}
	if _, err := os.Stat(filepath.Join(dir, vodMarker)); adoptMarked && err == nil {
		return nil
	}
	return errors.New("the directory is not empty; choose an empty or new directory")
}

// libraryRoots lists the library root paths, or nil when the service has no
// libraries to check against.
func (s *Service) libraryRoots(ctx context.Context) ([]string, error) {
	if s.libraries == nil {
		return nil, nil
	}
	roots, err := s.libraries.RootPaths(ctx)
	if err != nil {
		return nil, fmt.Errorf("settings: library roots: %w", err)
	}
	return roots, nil
}

// checkLibraryRoots refuses a directory that is a library root, inside one, or
// that contains one. The scanner skips only hidden directories, so vod's
// segments inside a library would be indexed as media.
func checkLibraryRoots(resolved string, roots []string) error {
	for _, root := range roots {
		rootResolved, err := resolveDir(root)
		if err != nil {
			return fmt.Errorf("settings: library root %s: %w", root, err)
		}
		if contains(rootResolved, resolved) {
			return errors.New("must not be inside a library root")
		}
		if contains(resolved, rootResolved) {
			return errors.New("must not contain a library root")
		}
	}
	return nil
}

// maxSymlinks bounds symlink hops in resolveDir, as the kernel does.
const maxSymlinks = 40

// resolveDir returns the absolute path with symlinks and ".." resolved the way
// the kernel resolves them: ".." after a symlink goes to the parent of the
// link's target. The directory need not exist; the part after the first
// missing name is kept as written. A relative raw is taken from the working
// directory, as vod takes it.
func resolveDir(raw string) (string, error) {
	if !filepath.IsAbs(raw) {
		abs, err := filepath.Abs(raw)
		if err != nil {
			return "", err
		}
		raw = abs
	}
	return resolvePath(raw, 0)
}

func resolvePath(raw string, hops int) (string, error) {
	if hops > maxSymlinks {
		return "", errors.New("too many levels of symbolic links")
	}
	sep := string(filepath.Separator)
	parts := strings.Split(raw, sep)
	cur := sep // always a resolved, existing directory
	for i, part := range parts {
		switch part {
		case "", ".":
			continue
		case "..":
			cur = filepath.Dir(cur)
			continue
		}
		next := filepath.Join(cur, part)
		info, err := os.Lstat(next)
		if errors.Is(err, fs.ErrNotExist) {
			return filepath.Join(append([]string{next}, parts[i+1:]...)...), nil
		}
		if err != nil {
			return "", err
		}
		if info.Mode()&fs.ModeSymlink == 0 {
			cur = next
			continue
		}
		target, err := os.Readlink(next)
		if err != nil {
			return "", err
		}
		if !filepath.IsAbs(target) {
			target = filepath.Join(cur, target)
		}
		// The rest of the path is resolved from the target, so it is joined
		// unclean: a ".." after the link must see the target's real parent.
		return resolvePath(target+sep+strings.Join(parts[i+1:], sep), hops+1)
	}
	return cur, nil
}

// samePath reports whether two directory paths name the same place. An empty
// path matches only an empty path.
func samePath(a, b string) bool {
	if a == "" || b == "" {
		return a == b
	}
	ra, errA := resolveDir(a)
	rb, errB := resolveDir(b)
	if errA != nil || errB != nil {
		return filepath.Clean(a) == filepath.Clean(b)
	}
	return ra == rb
}

// contains reports whether path is root or lies below it. Both are resolved.
func contains(root, path string) bool {
	rel, err := filepath.Rel(root, path)
	return err == nil && rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator))
}

// makeDirs creates dir and any missing parents with mode 0700. It returns the
// directories it created, outermost first, so a later failure can undo them.
func makeDirs(dir string) ([]string, error) {
	var missing []string
	for p := dir; ; p = filepath.Dir(p) {
		_, err := os.Stat(p)
		if err == nil {
			break
		}
		if !errors.Is(err, fs.ErrNotExist) {
			return nil, err
		}
		missing = append(missing, p)
		if filepath.Dir(p) == p {
			break
		}
	}
	var created []string
	for i := len(missing) - 1; i >= 0; i-- {
		if err := os.Mkdir(missing[i], 0o700); err != nil {
			removeDirs(created)
			return nil, err
		}
		created = append(created, missing[i])
	}
	return created, nil
}

// removeDirs deletes directories makeDirs created, innermost first. It only
// removes empty directories, so nothing another process wrote is lost.
func removeDirs(created []string) {
	for i := len(created) - 1; i >= 0; i-- {
		_ = os.Remove(created[i])
	}
}

// probeWritable creates and removes a file in dir to prove moss can write there.
func probeWritable(dir string) error {
	f, err := os.CreateTemp(dir, ".moss-write-probe-*")
	if err != nil {
		return err
	}
	name := f.Name()
	if err := f.Close(); err != nil {
		_ = os.Remove(name)
		return err
	}
	return os.Remove(name)
}
