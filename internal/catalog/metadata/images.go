package metadata

import (
	"context"
	"errors"
	"fmt"
	"io"
	"mime"
	"net/http"
	"net/url"
	"os"
	"path"
	"path/filepath"
	"strings"

	"github.com/kownip/moss/internal/catalog"
)

const maxImageBytes = 20 << 20

var imageExts = map[string]string{
	"image/jpeg": ".jpg",
	"image/png":  ".png",
	"image/webp": ".webp",
}

// safeID reports whether id can be a single directory name. Ids with
// separators, dots-only names or NULs are rejected rather than sanitised, so
// two distinct ids can never share a directory.
func safeID(id string) bool {
	return id != "" && id != "." && id != ".." &&
		!strings.ContainsAny(id, "/\\\x00") && filepath.Base(id) == id
}

// safeRel resolves a stored relative path under DataDir, or false if it would
// escape it.
func (s *Service) safeRel(rel string) (string, bool) {
	if rel == "" || !filepath.IsLocal(filepath.FromSlash(rel)) {
		return "", false
	}
	return filepath.Join(s.dataDir, filepath.FromSlash(rel)), true
}

// redact keeps host and path only; query strings often carry credentials.
func redact(raw string) string {
	u, err := url.Parse(raw)
	if err != nil {
		return "(invalid url)"
	}
	return u.Host + u.Path
}

// imageKinds pairs an image kind with the candidate refs to choose from.
type imageKinds struct {
	kind string
	refs []ImageRef
}

// refreshImages downloads the best poster and backdrop. Failures are logged
// and leave the previous record in place; only store errors are returned.
func (s *Service) refreshImages(ctx context.Context, movieID string, m MovieInfo) error {
	return s.refreshImagesFor(ctx, catalog.OwnerMovie, movieID, []imageKinds{
		{catalog.ImagePoster, m.Posters},
		{catalog.ImageBackdrop, m.Backdrops},
		{catalog.ImageLogo, m.Logos},
	})
}

// refreshImagesFor downloads the first candidate of each kind for one owner.
// Failures are logged and leave the previous record in place; only store
// errors are returned.
func (s *Service) refreshImagesFor(ctx context.Context, ownerKind, ownerID string, kinds []imageKinds) error {
	existing, err := s.store.ListImages(ctx, ownerKind, ownerID)
	if err != nil {
		return fmt.Errorf("metadata: list images: %w", err)
	}
	for _, k := range kinds {
		if len(k.refs) == 0 {
			continue
		}
		src := k.refs[0].URL
		var old *catalog.Image
		for i := range existing {
			if existing[i].Kind == k.kind {
				old = &existing[i]
				break
			}
		}
		if old != nil && old.SourceURL == src {
			if p, ok := s.safeRel(old.FilePath); ok {
				if st, err := os.Stat(p); err == nil && st.Mode().IsRegular() {
					continue
				}
			}
		}
		rel, err := s.download(ctx, ownerID, k.kind, src)
		if err != nil {
			s.log.Warn("image download failed", "owner_kind", ownerKind, "owner", ownerID, "kind", k.kind, "url", redact(src), "err", err)
			continue
		}
		img := catalog.Image{
			OwnerKind: ownerKind,
			OwnerID:   ownerID,
			Kind:      k.kind,
			FilePath:  rel,
			SourceURL: src,
			CreatedAt: s.now(),
		}
		if err := s.store.ReplaceImages(ctx, ownerKind, ownerID, k.kind, []catalog.Image{img}); err != nil {
			return fmt.Errorf("metadata: replace images: %w", err)
		}
		// The extension may differ from the old file's; drop the orphan.
		if old != nil && old.FilePath != rel {
			if p, ok := s.safeRel(old.FilePath); ok {
				_ = os.Remove(p)
			}
		}
	}
	return nil
}

// download fetches src into <DataDir>/images/<ownerID>/<kind><ext> atomically
// and returns the slash-separated path relative to DataDir.
func (s *Service) download(ctx context.Context, ownerID, kind, src string) (string, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, src, nil)
	if err != nil {
		return "", errors.New("bad url")
	}
	resp, err := s.client.Do(req)
	if err != nil {
		// Do's error embeds the full URL; keep only the cause.
		var ue *url.Error
		if errors.As(err, &ue) {
			err = ue.Err
		}
		return "", err
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return "", fmt.Errorf("status %d", resp.StatusCode)
	}
	mt, _, err := mime.ParseMediaType(resp.Header.Get("Content-Type"))
	if err != nil {
		return "", fmt.Errorf("bad content type: %w", err)
	}
	ext, ok := imageExts[mt]
	if !ok {
		return "", fmt.Errorf("unsupported content type %q", mt)
	}
	if resp.ContentLength > maxImageBytes {
		return "", errors.New("image too large")
	}

	dir := filepath.Join(s.dataDir, "images", ownerID)
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return "", err
	}
	tmp, err := os.CreateTemp(dir, kind+".*.tmp")
	if err != nil {
		return "", err
	}
	defer os.Remove(tmp.Name()) // no-op after a successful rename

	n, err := io.Copy(tmp, io.LimitReader(resp.Body, maxImageBytes+1))
	if cerr := tmp.Close(); err == nil {
		err = cerr
	}
	if err != nil {
		return "", err
	}
	if n > maxImageBytes {
		return "", errors.New("image too large")
	}
	if err := ctx.Err(); err != nil {
		return "", err
	}
	final := filepath.Join(dir, kind+ext)
	if err := os.Chmod(tmp.Name(), 0o644); err != nil {
		return "", err
	}
	if err := os.Rename(tmp.Name(), final); err != nil {
		return "", err
	}
	return path.Join("images", ownerID, kind+ext), nil
}
