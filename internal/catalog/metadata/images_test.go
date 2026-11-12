package metadata

import (
	"bytes"
	"context"
	"errors"
	"io/fs"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"

	"github.com/kownip/moss/internal/catalog"
)

type imgServer struct {
	*httptest.Server
	hits atomic.Int32
}

// newImgServer serves /poster, /backdrop (jpeg), /png, /text, /missing, /big.
func newImgServer(t *testing.T) *imgServer {
	s := &imgServer{}
	mux := http.NewServeMux()
	count := func(h http.HandlerFunc) http.HandlerFunc {
		return func(w http.ResponseWriter, r *http.Request) { s.hits.Add(1); h(w, r) }
	}
	mux.HandleFunc("/poster", count(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "image/jpeg")
		w.Write([]byte("POSTER"))
	}))
	mux.HandleFunc("/backdrop", count(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "image/jpeg; charset=binary")
		w.Write([]byte("BACKDROP"))
	}))
	mux.HandleFunc("/png", count(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "image/png")
		w.Write([]byte("PNG"))
	}))
	mux.HandleFunc("/text", count(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "text/html")
		w.Write([]byte("<html>"))
	}))
	mux.HandleFunc("/missing", count(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "image/jpeg")
		w.WriteHeader(404)
	}))
	mux.HandleFunc("/big", count(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "image/jpeg")
		chunk := make([]byte, 1<<20)
		for i := 0; i < 21; i++ { // chunked, no Content-Length
			if _, err := w.Write(chunk); err != nil {
				return
			}
			w.(http.Flusher).Flush()
		}
	}))
	s.Server = httptest.NewServer(mux)
	t.Cleanup(s.Close)
	return s
}

func imgSetup(t *testing.T, posterPath, backdropPath string) (*Service, *fakeStore, *imgServer, string) {
	t.Helper()
	srv := newImgServer(t)
	info := &MovieInfo{ExternalID: "1", Title: "Dune", Year: 2021}
	if posterPath != "" {
		info.Posters = []ImageRef{{URL: srv.URL + posterPath + "?api_key=SECRET"}, {URL: srv.URL + "/png"}}
	}
	if backdropPath != "" {
		info.Backdrops = []ImageRef{{URL: srv.URL + backdropPath}}
	}
	st := newFakeStore(dune())
	svc := newSvc(t, st, tmdbProvider(info))
	return svc, st, srv, svc.dataDir
}

func imagesByKind(st *fakeStore) map[string]catalog.Image {
	m := map[string]catalog.Image{}
	for _, i := range st.images["m1"] {
		m[i.Kind] = i
	}
	return m
}

func TestImageDownloadHappyPath(t *testing.T) {
	svc, st, srv, dir := imgSetup(t, "/poster", "/backdrop")
	out, err := svc.RefreshMovie(context.Background(), "m1")
	if err != nil || out != OutcomeMatched {
		t.Fatal(out, err)
	}
	imgs := imagesByKind(st)
	p, b := imgs[catalog.ImagePoster], imgs[catalog.ImageBackdrop]
	if p.FilePath != "images/m1/poster.jpg" || b.FilePath != "images/m1/backdrop.jpg" {
		t.Errorf("paths = %q %q", p.FilePath, b.FilePath)
	}
	if p.SourceURL != srv.URL+"/poster?api_key=SECRET" || p.OwnerKind != catalog.OwnerMovie || p.OwnerID != "m1" || !p.CreatedAt.Equal(fixedNow) {
		t.Errorf("poster record = %+v", p)
	}
	for rel, want := range map[string]string{p.FilePath: "POSTER", b.FilePath: "BACKDROP"} {
		got, err := os.ReadFile(filepath.Join(dir, filepath.FromSlash(rel)))
		if err != nil || string(got) != want {
			t.Errorf("%s = %q, %v", rel, got, err)
		}
	}
	entries, _ := os.ReadDir(filepath.Join(dir, "images", "m1"))
	if len(entries) != 2 {
		t.Errorf("leftover files: %v", entries)
	}
}

func TestImageRejected(t *testing.T) {
	for _, path := range []string{"/text", "/missing", "/big"} {
		t.Run(path, func(t *testing.T) {
			svc, st, _, dir := imgSetup(t, path, "")
			out, err := svc.RefreshMovie(context.Background(), "m1")
			if err != nil || out != OutcomeMatched {
				t.Fatalf("download failure must not fail the refresh: %q %v", out, err)
			}
			if len(st.applied) != 1 || len(st.images["m1"]) != 0 {
				t.Errorf("applied=%d images=%v", len(st.applied), st.images["m1"])
			}
			var files []string
			filepath.WalkDir(dir, func(p string, d fs.DirEntry, _ error) error {
				if !d.IsDir() {
					files = append(files, p)
				}
				return nil
			})
			if len(files) != 0 {
				t.Errorf("files left behind: %v", files)
			}
		})
	}
}

func TestImageExtensionFromContentType(t *testing.T) {
	srv := newImgServer(t)
	st := newFakeStore(dune())
	info := &MovieInfo{ExternalID: "1", Title: "Dune", Year: 2021, Posters: []ImageRef{{URL: srv.URL + "/png"}}}
	svc := newSvc(t, st, tmdbProvider(info))
	if _, err := svc.RefreshMovie(context.Background(), "m1"); err != nil {
		t.Fatal(err)
	}
	if got := imagesByKind(st)["poster"].FilePath; got != "images/m1/poster.png" {
		t.Errorf("path = %q", got)
	}
}

func TestLogoDownloadedOnRefresh(t *testing.T) {
	srv := newImgServer(t)
	st := newFakeStore(dune())
	info := &MovieInfo{ExternalID: "1", Title: "Dune", Year: 2021, Logos: []ImageRef{{URL: srv.URL + "/png"}}}
	svc := newSvc(t, st, tmdbProvider(info))
	if _, err := svc.RefreshMovie(context.Background(), "m1"); err != nil {
		t.Fatal(err)
	}
	logo := imagesByKind(st)[catalog.ImageLogo]
	if logo.FilePath != "images/m1/logo.png" || logo.SourceURL != srv.URL+"/png" {
		t.Fatalf("logo = %+v", logo)
	}
	if body, err := os.ReadFile(filepath.Join(svc.dataDir, filepath.FromSlash(logo.FilePath))); err != nil || string(body) != "PNG" {
		t.Fatalf("logo bytes = %q, %v", body, err)
	}
}

func TestImageContextCancel(t *testing.T) {
	svc, st, srv, _ := imgSetup(t, "/poster", "")
	ctx, cancel := context.WithCancel(context.Background())
	// Cancel as soon as the metadata is applied.
	cs := &cancelStore{fakeStore: st, cancel: cancel}
	svc.store = cs
	out, err := svc.RefreshMovie(ctx, "m1")
	if !errors.Is(err, context.Canceled) || out != OutcomeMatched {
		t.Fatalf("out=%q err=%v", out, err)
	}
	if srv.hits.Load() != 0 || len(st.images["m1"]) != 0 {
		t.Errorf("hits=%d images=%v", srv.hits.Load(), st.images["m1"])
	}
}

type cancelStore struct {
	*fakeStore
	cancel func()
}

func (c *cancelStore) ApplyMovieMetadata(ctx context.Context, id string, u catalog.MovieUpdate) error {
	err := c.fakeStore.ApplyMovieMetadata(ctx, id, u)
	c.cancel()
	return err
}

func TestImageNotRedownloadedWhenSourceMatches(t *testing.T) {
	svc, st, srv, dir := imgSetup(t, "/poster", "/backdrop")
	ctx := context.Background()
	if _, err := svc.RefreshMovie(ctx, "m1"); err != nil {
		t.Fatal(err)
	}
	if srv.hits.Load() != 2 {
		t.Fatalf("hits = %d", srv.hits.Load())
	}
	if _, err := svc.RefreshMovie(ctx, "m1"); err != nil {
		t.Fatal(err)
	}
	if srv.hits.Load() != 2 || st.replaced != 2 {
		t.Errorf("hits=%d replaced=%d, want no new download", srv.hits.Load(), st.replaced)
	}
	// File deleted: download again, only that one.
	if err := os.Remove(filepath.Join(dir, "images", "m1", "poster.jpg")); err != nil {
		t.Fatal(err)
	}
	if _, err := svc.RefreshMovie(ctx, "m1"); err != nil {
		t.Fatal(err)
	}
	if srv.hits.Load() != 3 {
		t.Errorf("hits = %d, want 3", srv.hits.Load())
	}
}

func TestImageOldRecordKeptWhenNewDownloadFails(t *testing.T) {
	svc, st, srv, dir := imgSetup(t, "/poster", "")
	ctx := context.Background()
	if _, err := svc.RefreshMovie(ctx, "m1"); err != nil {
		t.Fatal(err)
	}
	old := imagesByKind(st)["poster"]
	// Provider now offers a different, broken poster.
	p := svc.providers[0].(*fakeProvider)
	p.infos["1"].Posters = []ImageRef{{URL: srv.URL + "/missing"}}
	if _, err := svc.RefreshMovie(ctx, "m1"); err != nil {
		t.Fatal(err)
	}
	if got := imagesByKind(st)["poster"]; got != old {
		t.Errorf("record changed: %+v -> %+v", old, got)
	}
	if b, _ := os.ReadFile(filepath.Join(dir, "images", "m1", "poster.jpg")); !bytes.Equal(b, []byte("POSTER")) {
		t.Errorf("old file damaged: %q", b)
	}
}

func TestImageReplacedWithNewExtensionRemovesOldFile(t *testing.T) {
	svc, st, srv, dir := imgSetup(t, "/poster", "")
	ctx := context.Background()
	if _, err := svc.RefreshMovie(ctx, "m1"); err != nil {
		t.Fatal(err)
	}
	svc.providers[0].(*fakeProvider).infos["1"].Posters = []ImageRef{{URL: srv.URL + "/png"}}
	if _, err := svc.RefreshMovie(ctx, "m1"); err != nil {
		t.Fatal(err)
	}
	if got := imagesByKind(st)["poster"].FilePath; got != "images/m1/poster.png" {
		t.Errorf("path = %q", got)
	}
	if _, err := os.Stat(filepath.Join(dir, "images", "m1", "poster.jpg")); !errors.Is(err, fs.ErrNotExist) {
		t.Errorf("old file still present: %v", err)
	}
}

// A stored path that escapes DataDir must never be stat'ed or deleted.
func TestNeverTouchesFilesOutsideDataDir(t *testing.T) {
	outer := t.TempDir()
	victim := filepath.Join(outer, "victim.jpg")
	if err := os.WriteFile(victim, []byte("keep"), 0o644); err != nil {
		t.Fatal(err)
	}
	srv := newImgServer(t)
	st := newFakeStore(dune())
	info := &MovieInfo{ExternalID: "1", Title: "Dune", Year: 2021, Posters: []ImageRef{{URL: srv.URL + "/poster"}}}
	svc := newSvc(t, st, tmdbProvider(info))
	svc.dataDir = filepath.Join(outer, "data")
	st.images["m1"] = []catalog.Image{{Kind: catalog.ImagePoster, FilePath: "../victim.jpg", SourceURL: srv.URL + "/poster"}}

	if _, err := svc.RefreshMovie(context.Background(), "m1"); err != nil {
		t.Fatal(err)
	}
	if b, err := os.ReadFile(victim); err != nil || string(b) != "keep" {
		t.Errorf("victim = %q, %v", b, err)
	}
	if got := imagesByKind(st)["poster"].FilePath; got != "images/m1/poster.jpg" {
		t.Errorf("path = %q (should have re-downloaded inside DataDir)", got)
	}
	if srv.hits.Load() != 1 {
		t.Errorf("hits = %d", srv.hits.Load())
	}
}

func TestSafeID(t *testing.T) {
	tests := map[string]bool{
		"abc": true, "01HZX-9_a": true, "": false, ".": false, "..": false,
		"a/b": false, `a\b`: false, "../a": false, "a\x00": false,
	}
	for id, want := range tests {
		if got := safeID(id); got != want {
			t.Errorf("safeID(%q) = %v", id, got)
		}
	}
}

func TestRedactDropsQueryAndCredentials(t *testing.T) {
	got := redact("https://user:pw@img.example.com/t/p/poster.jpg?api_key=SECRET")
	if got != "img.example.com/t/p/poster.jpg" || strings.Contains(got, "SECRET") || strings.Contains(got, "pw") {
		t.Errorf("redact = %q", got)
	}
}
