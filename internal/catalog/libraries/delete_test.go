package libraries

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"slices"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/db"
)

type fakeBusy struct{ busy bool }

func (f *fakeBusy) Busy(string) bool { return f.busy }

type fakeInvalidator struct{ ids []string }

func (f *fakeInvalidator) Invalidate(id string) { f.ids = append(f.ids, id) }

type deleteEnv struct {
	store   *catalog.Store
	dataDir string
	busy    *fakeBusy
	inv     *fakeInvalidator
	mux     *api.Mux
}

func newDeleteEnv(t *testing.T) *deleteEnv {
	t.Helper()
	database, err := db.Open(config.Config{DBDriver: "sqlite", DBDSN: ":memory:"})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { database.Close() })
	if err := db.Migrate(context.Background(), database); err != nil {
		t.Fatal(err)
	}
	store := catalog.NewStore(database)
	e := &deleteEnv{
		store:   store,
		dataDir: t.TempDir(),
		busy:    &fakeBusy{},
		inv:     &fakeInvalidator{},
	}
	e.mux = api.NewMux()
	New(store, slog.New(slog.NewTextHandler(io.Discard, nil))).
		WithDelete(e.busy, e.inv, e.dataDir).Routes(e.mux)
	return e
}

func (e *deleteEnv) library(t *testing.T) (catalog.Library, catalog.Movie) {
	t.Helper()
	ctx := context.Background()
	lib := catalog.Library{Name: "Films", Kind: catalog.KindMovies, RootPath: "/media/films"}
	if err := e.store.CreateLibrary(ctx, &lib); err != nil {
		t.Fatal(err)
	}
	m := catalog.Movie{LibraryID: lib.ID, Title: "Film", SortTitle: "Film"}
	if err := e.store.CreateMovie(ctx, &m); err != nil {
		t.Fatal(err)
	}
	return lib, m
}

func (e *deleteEnv) file(t *testing.T, lib catalog.Library, m catalog.Movie) catalog.VideoFile {
	t.Helper()
	f := catalog.VideoFile{
		OwnerKind: catalog.OwnerMovie, OwnerID: m.ID, LibraryID: lib.ID, RelPath: "film.mkv",
		Size: 10, MTime: time.UnixMilli(1), Version: "v1",
	}
	if err := e.store.SaveVideoFile(context.Background(), &f, nil); err != nil {
		t.Fatal(err)
	}
	return f
}

func (e *deleteEnv) image(t *testing.T, m catalog.Movie, kind, rel string) {
	t.Helper()
	if err := e.store.ReplaceImages(context.Background(), catalog.OwnerMovie, m.ID,
		kind, []catalog.Image{{FilePath: rel}}); err != nil {
		t.Fatal(err)
	}
}

func (e *deleteEnv) write(t *testing.T, path string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte("image"), 0o644); err != nil {
		t.Fatal(err)
	}
}

func (e *deleteEnv) do(t *testing.T, method, target string) *httptest.ResponseRecorder {
	t.Helper()
	rec := httptest.NewRecorder()
	e.mux.ServeHTTP(rec, httptest.NewRequest(method, target, nil))
	return rec
}

func errorCode(t *testing.T, rec *httptest.ResponseRecorder) string {
	t.Helper()
	var body struct {
		Error struct {
			Code string `json:"code"`
		} `json:"error"`
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
		t.Fatalf("decode error body %q: %v", rec.Body.String(), err)
	}
	return body.Error.Code
}

func TestDelete(t *testing.T) {
	e := newDeleteEnv(t)
	lib, m := e.library(t)
	f := e.file(t, lib, m)

	poster := filepath.Join(e.dataDir, "images", "poster.jpg")
	backdrop := filepath.Join(e.dataDir, "images", "backdrop.jpg")
	e.write(t, poster)
	e.write(t, backdrop)
	e.image(t, m, catalog.ImagePoster, "images/poster.jpg")
	e.image(t, m, catalog.ImageBackdrop, "images/backdrop.jpg")

	// An image path that leaves dataDir must not be removed.
	outside := filepath.Join(filepath.Dir(e.dataDir), "escape.jpg")
	e.write(t, outside)
	e.image(t, m, catalog.ImageThumb, "../escape.jpg")

	rec := e.do(t, http.MethodDelete, "/api/v1/libraries/"+lib.ID)
	if rec.Code != http.StatusNoContent {
		t.Fatalf("status = %d, body = %s; want 204", rec.Code, rec.Body.String())
	}
	for _, p := range []string{poster, backdrop} {
		if _, err := os.Stat(p); !os.IsNotExist(err) {
			t.Errorf("image %q still exists (err = %v)", p, err)
		}
	}
	if _, err := os.Stat(outside); err != nil {
		t.Errorf("image outside dataDir was removed: %v", err)
	}
	if !slices.Equal(e.inv.ids, []string{f.ID}) {
		t.Errorf("Invalidate calls = %v, want [%s]", e.inv.ids, f.ID)
	}
	if _, err := e.store.GetLibrary(context.Background(), lib.ID); !errors.Is(err, catalog.ErrNotFound) {
		t.Errorf("library still present after delete: %v", err)
	}
}

func TestDeleteUnknown(t *testing.T) {
	e := newDeleteEnv(t)
	rec := e.do(t, http.MethodDelete, "/api/v1/libraries/nope")
	if rec.Code != http.StatusNotFound {
		t.Fatalf("status = %d, want 404", rec.Code)
	}
	if code := errorCode(t, rec); code != "not_found" {
		t.Errorf("code = %q, want not_found", code)
	}
}

func TestDeleteBusy(t *testing.T) {
	e := newDeleteEnv(t)
	lib, m := e.library(t)
	e.file(t, lib, m)
	e.busy.busy = true

	rec := e.do(t, http.MethodDelete, "/api/v1/libraries/"+lib.ID)
	if rec.Code != http.StatusConflict {
		t.Fatalf("status = %d, want 409", rec.Code)
	}
	if code := errorCode(t, rec); code != "library_busy" {
		t.Errorf("code = %q, want library_busy", code)
	}
	if _, err := e.store.GetLibrary(context.Background(), lib.ID); err != nil {
		t.Errorf("library deleted while busy: %v", err)
	}
}

func TestDeleteNotConfigured(t *testing.T) {
	e := newDeleteEnv(t)
	lib, _ := e.library(t)
	mux := api.NewMux()
	New(e.store, slog.New(slog.NewTextHandler(io.Discard, nil))).Routes(mux)

	rec := httptest.NewRecorder()
	mux.ServeHTTP(rec, httptest.NewRequest(http.MethodDelete, "/api/v1/libraries/"+lib.ID, nil))
	if rec.Code != http.StatusNotImplemented {
		t.Fatalf("status = %d, want 501", rec.Code)
	}
	if code := errorCode(t, rec); code != "not_implemented" {
		t.Errorf("code = %q, want not_implemented", code)
	}
}
