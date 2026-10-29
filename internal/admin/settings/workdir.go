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

// LibraryRoots lists the root path of every library. The work dir check uses
// it so vod's segments are never placed where a scan would index them.
// internal/app implements it over the catalog.
type LibraryRoots interface {
	RootPaths(ctx context.Context) ([]string, error)
}

// checkWorkDir validates a new work dir and returns its resolved path, the one
// that is stored. Nothing is stored when it returns an error. A directory that
// does not exist is created with mode 0700; one that exists must be empty
// unless it is the directory the process already uses, because vod refuses a
// non-empty directory it did not create and clears a marked one at startup.
func (s *Service) checkWorkDir(ctx context.Context, raw string) (string, error) {
	if !filepath.IsAbs(raw) {
		return "", invalidValue(workDirKey, "must be an absolute path")
	}
	resolved, err := resolveDir(raw)
	if err != nil {
		return "", invalidValue(workDirKey, fmt.Sprintf("cannot resolve the path: %v", err))
	}

	if err := s.checkNotInLibrary(ctx, resolved); err != nil {
		return "", err
	}

	var created []string
	info, err := os.Stat(resolved)
	switch {
	case errors.Is(err, fs.ErrNotExist):
		created, err = makeDirs(resolved)
		if err != nil {
			return "", invalidValue(workDirKey, fmt.Sprintf("cannot create the directory: %v", err))
		}
	case err != nil:
		return "", invalidValue(workDirKey, fmt.Sprintf("cannot read the directory: %v", err))
	case !info.IsDir():
		return "", invalidValue(workDirKey, "is not a directory")
	default:
		if !samePath(resolved, s.runningWorkDir) {
			entries, err := os.ReadDir(resolved)
			if err != nil {
				return "", invalidValue(workDirKey, fmt.Sprintf("cannot read the directory: %v", err))
			}
			if len(entries) > 0 {
				return "", invalidValue(workDirKey, "the directory is not empty; choose an empty or new directory")
			}
		}
	}

	if err := probeWritable(resolved); err != nil {
		removeDirs(created)
		return "", invalidValue(workDirKey, fmt.Sprintf("the directory is not writable by moss: %v", err))
	}
	return resolved, nil
}

// checkNotInLibrary refuses a directory that is a library root, inside one, or
// that contains one. The scanner skips only hidden directories, so vod's
// segments inside a library would be indexed as media.
func (s *Service) checkNotInLibrary(ctx context.Context, resolved string) error {
	if s.libraries == nil {
		return nil
	}
	roots, err := s.libraries.RootPaths(ctx)
	if err != nil {
		return fmt.Errorf("settings: library roots: %w", err)
	}
	for _, root := range roots {
		rootResolved, err := resolveDir(root)
		if err != nil {
			return fmt.Errorf("settings: library root %s: %w", root, err)
		}
		if contains(rootResolved, resolved) {
			return invalidValue(workDirKey, "must not be inside a library root")
		}
		if contains(resolved, rootResolved) {
			return invalidValue(workDirKey, "must not contain a library root")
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
