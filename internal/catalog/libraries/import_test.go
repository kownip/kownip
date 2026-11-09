package libraries

import (
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"path/filepath"
	"testing"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
)

// previewItems calls the preview and returns its items by name.
func previewItems(t *testing.T, ts *httptest.Server, path string) map[string]map[string]any {
	t.Helper()
	status, body := callJSON(t, ts, "GET", "/api/v1/libraries/import/preview?path="+url.QueryEscape(path), nil)
	if status != http.StatusOK {
		t.Fatalf("preview = %d %v", status, body)
	}
	out := map[string]map[string]any{}
	for _, it := range body["items"].([]any) {
		m := it.(map[string]any)
		out[m["name"].(string)] = m
	}
	return out
}

func TestImportPreview(t *testing.T) {
	store, ts := newTestServer(t)
	root := t.TempDir()
	tree(t, root, 1,
		"Films/Heat (1995)/Heat (1995).mkv", "Films/Alien (1979)/Alien (1979).mkv", "Films/Se7en (1995)/Se7en (1995).mkv",
		"TV/Lupin/Season 1/e.mkv", "TV/Rome/Season 1/e.mkv", "TV/Dexter/Season 1/e.mkv",
		"Empty/", "_meta/x.mkv", ".hidden/x.mkv", "loose.txt")
	films := catalog.Library{Name: "Old films", Kind: catalog.KindMovies, RootPath: filepath.Join(realPath(t, root), "Films")}
	if err := store.CreateLibrary(context.Background(), &films); err != nil {
		t.Fatal(err)
	}

	items := previewItems(t, ts, root)
	if len(items) != 5 { // folders only; hidden ones are listed but not recommended
		t.Fatalf("items = %v", items)
	}
	if k := items["TV"]["kind"]; k != "shows" || items["TV"]["recommended"] != true {
		t.Errorf("TV = %v", items["TV"])
	}
	f := items["Films"]
	if f["kind"] != "movies" || f["recommended"] != false || f["existing_library"].(map[string]any)["id"] != films.ID {
		t.Errorf("Films = %v", f)
	}
	if e := items["Empty"]; e["kind"] != nil || e["recommended"] != false {
		t.Errorf("Empty = %v", e)
	}
	for _, n := range []string{"_meta", ".hidden"} {
		if m := items[n]; m["recommended"] != false || m["note"] == "" {
			t.Errorf("%s = %v", n, m)
		}
	}
}

func TestImportPreviewErrors(t *testing.T) {
	_, ts := newTestServer(t)
	cases := []struct {
		query string
		code  string
	}{
		{"", "invalid_path"},
		{"?path=relative/dir", "invalid_path"},
		{"?path=" + url.QueryEscape(filepath.Join(t.TempDir(), "nope")), "path_not_found"},
	}
	for _, tc := range cases {
		status, body := callJSON(t, ts, "GET", "/api/v1/libraries/import/preview"+tc.query, nil)
		if status < 400 || patchErrorCode(body) != tc.code {
			t.Errorf("%q = %d %v, want code %s", tc.query, status, body, tc.code)
		}
	}
}

func TestImportPreviewRefusesRemote(t *testing.T) {
	req := httptest.NewRequest("GET", "/api/v1/libraries/import/preview?path=/", nil)
	req.RemoteAddr = "203.0.113.9:4000"
	rec := httptest.NewRecorder()
	mux := api.NewMux()
	New(catalog.NewStore(nil), nil).Routes(mux)
	mux.ServeHTTP(rec, req)
	body, _ := io.ReadAll(rec.Body)
	if rec.Code != http.StatusForbidden {
		t.Errorf("status = %d: %s", rec.Code, body)
	}
}

func TestImportLibraries(t *testing.T) {
	store, ts := newTestServer(t)
	a, b := t.TempDir(), t.TempDir()
	taken := t.TempDir()
	if err := store.CreateLibrary(context.Background(), &catalog.Library{Name: "Taken", Kind: catalog.KindMovies, RootPath: taken}); err != nil {
		t.Fatal(err)
	}
	status, body := callJSON(t, ts, "POST", "/api/v1/libraries/import", map[string]any{
		"scan_interval_s": 3600,
		"items": []map[string]any{
			{"name": "A", "kind": "movies", "root_path": a},
			{"name": "Taken again", "kind": "movies", "root_path": taken},
			{"name": "Bad kind", "kind": "music", "root_path": b},
			{"name": "B", "kind": "shows", "root_path": b},
			{"name": "Missing", "kind": "shows", "root_path": filepath.Join(a, "nope")},
		},
	})
	if status != http.StatusOK {
		t.Fatalf("import = %d %v", status, body)
	}
	results := body["results"].([]any)
	want := []string{"created", "exists", "failed", "created", "failed"}
	for i, w := range want {
		r := results[i].(map[string]any)
		if r["status"] != w {
			t.Errorf("result %d = %v, want %s", i, r, w)
		}
	}
	if iv := results[0].(map[string]any)["library"].(map[string]any)["scan_interval_s"]; iv != float64(3600) {
		t.Errorf("scan_interval_s = %v", iv)
	}
	libs, _ := store.ListLibraries(context.Background())
	if len(libs) != 3 {
		t.Errorf("libraries = %d, want 3", len(libs))
	}
}

func TestImportLibrariesLimits(t *testing.T) {
	_, ts := newTestServer(t)
	for _, items := range [][]map[string]any{nil, make([]map[string]any, maxImportItems+1)} {
		status, body := callJSON(t, ts, "POST", "/api/v1/libraries/import", map[string]any{"items": items})
		if status != http.StatusBadRequest || patchErrorCode(body) != "invalid_items" {
			t.Errorf("%d items = %d %v", len(items), status, body)
		}
	}
}

func realPath(t *testing.T, p string) string {
	t.Helper()
	r, err := filepath.EvalSymlinks(p)
	if err != nil {
		t.Fatal(err)
	}
	return r
}

// detect calls the preview and returns the whole body.
func detect(t *testing.T, ts *httptest.Server, path string) map[string]any {
	t.Helper()
	status, body := callJSON(t, ts, "GET", "/api/v1/libraries/import/preview?path="+url.QueryEscape(path), nil)
	if status != http.StatusOK {
		t.Fatalf("preview = %d %v", status, body)
	}
	return body
}

func TestDetectShape(t *testing.T) {
	_, ts := newTestServer(t)
	root := t.TempDir()
	tree(t, root, 1,
		"Media/Movies/Heat/Heat.mkv", "Media/Movies/Alien/Alien.mkv", "Media/Movies/Se7en/Se7en.mkv",
		"Media/TV/Lupin/Season 1/e.mkv", "Media/TV/Rome/Season 1/e.mkv",
		"OnlyMovies/Movies/Heat/Heat.mkv", "OnlyMovies/Movies/Alien/Alien.mkv",
		"Films/Heat/Heat.mkv", "Films/Alien/Alien.mkv", "Films/Se7en/Se7en.mkv",
		"TV/Lupin/Season 1/e.mkv", "TV/Rome/Season 1/e.mkv", "TV/Dexter/Season 1/e.mkv",
		"Show/Season 1/e.mkv", "Show/Season 2/e.mkv",
		"Empty/",
		"Mixed/Movies/Heat/Heat.mkv", "Mixed/Movies/Alien/Alien.mkv", "Mixed/TV/Lupin/Season 1/e.mkv", "Mixed/TV/Rome/Season 1/e.mkv",
		"Mixed/Loose/a.mkv", "Mixed/Loose/b.mkv", "Mixed/Loose/c.mkv")
	cases := []struct{ dir, shape, kind string }{
		{"Media", ShapeCollection, "shows"},
		{"OnlyMovies", ShapeCollection, "shows"},
		{"Films", ShapeLibrary, "movies"},
		{"TV", ShapeLibrary, "shows"},
		{"Show", ShapeLibrary, "shows"},
		{"Empty", ShapeEmpty, ""},
		{"Mixed", ShapeCollection, ""},
	}
	for _, c := range cases {
		b := detect(t, ts, filepath.Join(root, c.dir))
		if b["shape"] != c.shape {
			t.Errorf("%s shape = %v, want %s", c.dir, b["shape"], c.shape)
		}
		if c.kind != "" && b["kind"] != c.kind {
			t.Errorf("%s kind = %v, want %s", c.dir, b["kind"], c.kind)
		}
		if b["name"] != c.dir {
			t.Errorf("%s name = %v", c.dir, b["name"])
		}
		items := b["items"].([]any)
		if (c.shape == ShapeCollection) != (len(items) > 0) {
			t.Errorf("%s items = %v", c.dir, items)
		}
	}
	// The odd folder out is offered, but not selected: the admin decides.
	for _, it := range detect(t, ts, filepath.Join(root, "Mixed"))["items"].([]any) {
		m := it.(map[string]any)
		if got, want := m["recommended"], m["name"] != "Loose"; got != want || (!want && m["note"] == "") {
			t.Errorf("Mixed/%v recommended = %v note %q, want recommended %v with a note when not", m["name"], got, m["note"], want)
		}
	}
	media := detect(t, ts, filepath.Join(root, "Media"))
	kinds := map[string]any{}
	for _, it := range media["items"].([]any) {
		m := it.(map[string]any)
		kinds[m["name"].(string)] = m["kind"]
	}
	if kinds["Movies"] != "movies" || kinds["TV"] != "shows" {
		t.Errorf("media items = %v", kinds)
	}
}
