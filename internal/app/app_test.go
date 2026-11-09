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

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/config"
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

func TestCloseClosesTheDatabase(t *testing.T) {
	e := newEnv(t, secrets.Secret{})
	if err := e.app.Close(); err != nil {
		t.Fatal(err)
	}
	lib := catalog.Library{Name: "L", Kind: catalog.KindMovies, RootPath: e.root}
	if err := e.app.Store.CreateLibrary(context.Background(), &lib); err == nil {
		t.Error("the database still accepts writes after Close")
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
