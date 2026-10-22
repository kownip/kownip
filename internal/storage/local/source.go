// Package local serves media files from the local filesystem as vodengine.Source.
package local

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"time"

	"github.com/kownip/moss/internal/vodengine"
)

// Locator maps a vod id to where its file lives. Implementations return an
// error matching vodengine.ErrNotFound for an unknown id.
type Locator interface {
	Locate(ctx context.Context, id string) (root, relPath string, err error)
}

// Source implements vodengine.Source over local files.
type Source struct {
	locator Locator
}

var _ vodengine.Source = (*Source)(nil)

func New(locator Locator) *Source {
	return &Source{locator: locator}
}

// Open returns the file for id. Paths that would leave the library root, and
// anything that is not a regular file, are reported as vodengine.ErrNotFound.
// Symlinks are followed on purpose: libraries are often linked in.
func (s *Source) Open(ctx context.Context, id string) (vodengine.File, error) {
	root, rel, err := s.locator.Locate(ctx, id)
	if err != nil {
		return nil, err
	}
	if !filepath.IsLocal(rel) {
		return nil, fmt.Errorf("local: unsafe path for %q: %w", id, vodengine.ErrNotFound)
	}

	f, err := os.Open(filepath.Join(root, rel))
	if err != nil {
		if os.IsNotExist(err) {
			return nil, fmt.Errorf("local: open %q: %w", id, vodengine.ErrNotFound)
		}
		return nil, fmt.Errorf("local: open %q: %w", id, err)
	}
	info, err := f.Stat()
	if err != nil {
		_ = f.Close()
		return nil, fmt.Errorf("local: stat %q: %w", id, err)
	}
	if !info.Mode().IsRegular() {
		_ = f.Close()
		return nil, fmt.Errorf("local: %q is not a regular file: %w", id, vodengine.ErrNotFound)
	}
	return &file{File: f, info: info, version: version(info)}, nil
}

type file struct {
	*os.File
	info    os.FileInfo
	version string
}

func (f *file) Size() int64        { return f.info.Size() }
func (f *file) ModTime() time.Time { return f.info.ModTime() }
func (f *file) Version() string    { return f.version }
