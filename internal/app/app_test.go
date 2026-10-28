package app

import (
	"bytes"
	"context"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/catalog/scan"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/jobs"
	"github.com/kownip/moss/internal/platform/secrets"
	"github.com/kownip/moss/internal/vodengine"
)

const tmdbKey = "wiring-test-tmdb-key"

// fakeEngine probes every id successfully; its other methods are unused.
type fakeEngine struct{ vodengine.Engine }

func (fakeEngine) Probe(_ context.Context, id string) (*vodengine.MediaInfo, error) {
	return &vodengine.MediaInfo{ID: id, Container: "matroska", DurationMS: 8_160_000}, nil
}
func (fakeEngine) Invalidate(string) {}

// syncBuffer collects log output from many goroutines.
type syncBuffer struct {
	mu sync.Mutex
	b  bytes.Buffer
}

func (s *syncBuffer) Write(p []byte) (int, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.b.Write(p)
}

func (s *syncBuffer) String() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.b.String()
}

type env struct {
	t        *testing.T
	app      *App
	logs     *syncBuffer
	root     string // the library directory
	dataDir  string
	requests atomic.Int32 // requests the fake TMDB received
}

func fixture(t *testing.T, name string) []byte {
	t.Helper()
	b, err := os.ReadFile(filepath.Join("..", "catalog", "metadata", "tmdb", "testdata", name))
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func newEnv(t *testing.T, key secrets.Secret) *env {
	t.Helper()
	e := &env{t: t, logs: &syncBuffer{}, dataDir: t.TempDir(), root: t.TempDir()}

	cdn := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "image/jpeg")
		io.WriteString(w, "JPEG")
	}))
	t.Cleanup(cdn.Close)
	api := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		e.requests.Add(1)
		if r.URL.Query().Get("api_key") != tmdbKey {
			http.Error(w, "bad key", http.StatusUnauthorized)
			return
		}
		switch r.URL.Path {
		case "/search/movie":
			w.Write(fixture(t, "search.json"))
		case "/movie/603":
			w.Write(fixture(t, "movie.json"))
		case "/configuration":
			io.WriteString(w, `{"images":{"secure_base_url":"`+cdn.URL+`/t/p/","poster_sizes":["w780"],"backdrop_sizes":["w1280"]}}`)
		default:
			http.NotFound(w, r)
		}
	}))
	t.Cleanup(api.Close)

	cfg := config.Config{
		HTTPAddr:   ":8080",
		DataDir:    e.dataDir,
		DBDriver:   "sqlite",
		DBDSN:      ":memory:",
		LogLevel:   "info",
		SigningKey: secrets.New("signing-key"),
		TMDBAPIKey: key,
	}
	a, err := New(context.Background(), cfg, Deps{
		Engine:      fakeEngine{},
		Logger:      slog.New(slog.NewTextHandler(e.logs, nil)),
		TMDBBaseURL: api.URL,
	})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { a.Close() })
	e.app = a
	return e
}

func (e *env) addMovieFile(rel string) catalog.Library {
	e.t.Helper()
	path := filepath.Join(e.root, filepath.FromSlash(rel))
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		e.t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte("video"), 0o644); err != nil {
		e.t.Fatal(err)
	}
	lib := catalog.Library{Name: "Films", Kind: catalog.KindMovies, RootPath: e.root}
	if err := e.app.Store.CreateLibrary(context.Background(), &lib); err != nil {
		e.t.Fatal(err)
	}
	return lib
}

func waitUntil(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for !cond() {
		if time.Now().After(deadline) {
			t.Fatalf("timed out waiting for %s", what)
		}
		time.Sleep(2 * time.Millisecond)
	}
}

// scanAndRefresh runs a scan and then a metadata refresh through the App.
func (e *env) scanAndRefresh(libraryID string) (scanErr, refreshErr string, refresh metadata.Job) {
	e.t.Helper()
	ctx := context.Background()
	sj, err := e.app.Scans.Start(ctx, libraryID)
	if err != nil {
		e.t.Fatal(err)
	}
	waitUntil(e.t, "scan", func() bool { j, _ := e.app.Scans.Get(sj.ID); return j.State != jobs.StateRunning })
	scanned, _ := e.app.Scans.Get(sj.ID)

	rj, err := e.app.Metadata.Start(ctx, libraryID)
	if err != nil {
		e.t.Fatal(err)
	}
	waitUntil(e.t, "refresh", func() bool { j, _ := e.app.Metadata.Get(rj.ID); return j.State != jobs.StateRunning })
	refresh, _ = e.app.Metadata.Get(rj.ID)
	return scanned.Error, refresh.Error, refresh
}

func TestScanThenRefreshThroughTheApp(t *testing.T) {
	ctx := context.Background()
	e := newEnv(t, secrets.New(tmdbKey))
	lib := e.addMovieFile("The Matrix (1999)/The Matrix (1999).mkv")

	scanErr, refreshErr, refresh := e.scanAndRefresh(lib.ID)
	if scanErr != "" || refreshErr != "" {
		t.Fatalf("scan error %q, refresh error %q", scanErr, refreshErr)
	}
	if refresh.State != jobs.StateCompleted || refresh.Result.Matched != 1 {
		t.Fatalf("refresh job = %+v", refresh)
	}

	movies, err := e.app.Store.ListMovies(ctx, lib.ID)
	if err != nil || len(movies) != 1 {
		t.Fatalf("ListMovies = %+v, %v", movies, err)
	}
	m := movies[0]
	if m.Title != "The Matrix" || m.Overview != "A hacker learns the truth." || m.MatchStatus != catalog.MatchMatched {
		t.Errorf("movie after refresh = %+v", m)
	}
	imgs, err := e.app.Store.ListImages(ctx, catalog.OwnerMovie, m.ID)
	if err != nil || len(imgs) != 2 {
		t.Fatalf("ListImages = %+v, %v", imgs, err)
	}
	for _, img := range imgs {
		// Images land under the configured data directory.
		if _, err := os.Stat(filepath.Join(e.dataDir, filepath.FromSlash(img.FilePath))); err != nil {
			t.Errorf("%s image missing from the data dir: %v", img.Kind, err)
		}
	}
	// The probe result from the scan is still there after the refresh.
	files, err := e.app.Store.ListVideoFiles(ctx, lib.ID)
	if err != nil || len(files) != 1 || files[0].OwnerID != m.ID || files[0].DurationMS != 8_160_000 {
		t.Errorf("video files = %+v, %v", files, err)
	}

	// Scans and refreshes run on the one shared runner, so Close stops both and
	// a single list shows every job.
	kinds := map[string]bool{}
	for _, j := range e.app.Jobs.List() {
		kinds[j.Kind] = true
	}
	if !kinds[scan.Kind] || !kinds[metadata.JobKind] || len(kinds) != 2 {
		t.Errorf("job kinds on the shared runner = %v, want scan and metadata", kinds)
	}

	if logs := e.logs.String(); strings.Contains(logs, tmdbKey) {
		t.Errorf("the TMDB key appears in the logs:\n%s", logs)
	}
}

func TestRefreshWithoutKeyMakesNoRequests(t *testing.T) {
	e := newEnv(t, secrets.Secret{})
	lib := e.addMovieFile("The Matrix (1999)/The Matrix (1999).mkv")

	scanErr, refreshErr, refresh := e.scanAndRefresh(lib.ID)
	if scanErr != "" || refreshErr != "" {
		t.Fatalf("scan error %q, refresh error %q", scanErr, refreshErr)
	}
	if refresh.State != jobs.StateCompleted || refresh.Result.Skipped != 1 || refresh.Result.Matched != 0 {
		t.Errorf("refresh job = %+v, want the movie skipped", refresh)
	}
	if n := e.requests.Load(); n != 0 {
		t.Errorf("%d requests reached TMDB without a key", n)
	}
	movies, _ := e.app.Store.ListMovies(context.Background(), lib.ID)
	if len(movies) != 1 || movies[0].Overview != "" || movies[0].MatchStatus != catalog.MatchUnmatched {
		t.Errorf("movie changed without a key: %+v", movies)
	}
}

func TestNewRejectsBadInput(t *testing.T) {
	valid := config.Config{
		HTTPAddr: ":8080", DataDir: t.TempDir(), DBDriver: "sqlite", DBDSN: ":memory:",
		LogLevel: "info", SigningKey: secrets.New("k"),
	}
	tests := []struct {
		name    string
		cfg     func() config.Config
		deps    Deps
		wantErr string
	}{
		{"missing signing key", func() config.Config { c := valid; c.SigningKey = secrets.Secret{}; return c },
			Deps{Engine: fakeEngine{}}, "MOSS_SIGNING_KEY"},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			a, err := New(context.Background(), tc.cfg(), tc.deps)
			if err == nil {
				a.Close()
				t.Fatal("New succeeded")
			}
			if !strings.Contains(err.Error(), tc.wantErr) {
				t.Errorf("err = %v, want one mentioning %q", err, tc.wantErr)
			}
		})
	}
}

func TestNewCreatesTheDataDirectory(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "nested", "data")
	a, err := New(context.Background(), config.Config{
		HTTPAddr: ":8080", DataDir: dir, DBDriver: "sqlite", DBDSN: filepath.Join(dir, "moss.db"),
		LogLevel: "info", SigningKey: secrets.New("k"),
	}, Deps{Engine: fakeEngine{}})
	if err != nil {
		t.Fatal(err)
	}
	defer a.Close()
	if _, err := os.Stat(filepath.Join(dir, "moss.db")); err != nil {
		t.Errorf("database file not created in the data dir: %v", err)
	}
	if libs, err := a.Store.ListLibraries(context.Background()); err != nil || len(libs) != 0 {
		t.Errorf("fresh database: %v, %v (migrations not applied?)", libs, err)
	}
}

func TestCloseStopsJobsAndTheDatabase(t *testing.T) {
	e := newEnv(t, secrets.Secret{})
	if err := e.app.Close(); err != nil {
		t.Fatal(err)
	}
	if _, err := e.app.Scans.Start(context.Background(), "x"); err == nil {
		t.Error("Scans.Start succeeded after Close")
	}
	lib := catalog.Library{Name: "L", Kind: catalog.KindMovies, RootPath: e.root}
	if err := e.app.Store.CreateLibrary(context.Background(), &lib); err == nil {
		t.Error("the database still accepts writes after Close")
	}
	if _, err := e.app.Metadata.Start(context.Background(), "x"); err == nil {
		t.Error("Metadata.Start succeeded after Close")
	}
}

// The activity recorder is built even when the caller injects the engine, and
// App.Close shuts it down. Events fired by an injected engine's owner after
// that are dropped safely.
func TestActivityIsWiredAndClosed(t *testing.T) {
	e := newEnv(t, secrets.Secret{})
	if e.app.Activity == nil {
		t.Fatal("App.Activity is nil")
	}
	e.app.Activity.Hooks().OnRequest(vodengine.RequestEvent{ID: "file-1", Kind: "segment", Status: 200})
	if err := e.app.Close(); err != nil {
		t.Fatal(err)
	}
	e.app.Activity.Hooks().OnLoad(vodengine.LoadEvent{ID: "file-1", Source: "parse"})
	if err := e.app.Activity.Close(); err != nil {
		t.Errorf("second recorder Close: %v", err)
	}
}
