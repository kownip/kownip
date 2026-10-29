package server

import (
	"context"
	"net/http"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
)

// catalogFixture is one movie library and one shows library, each with an
// item that has a probed file and an image.
type catalogFixture struct {
	movieLib, showLib              string
	movie, series, season, episode string
	movieFile, episodeFile         string
}

func (e *env) fixture() catalogFixture {
	e.t.Helper()
	ctx := context.Background()
	st := e.app.Store
	must := func(err error) {
		e.t.Helper()
		if err != nil {
			e.t.Fatal(err)
		}
	}
	var f catalogFixture

	movies := catalog.Library{Name: "Films", Kind: catalog.KindMovies, RootPath: e.t.TempDir()}
	must(st.CreateLibrary(ctx, &movies))
	shows := catalog.Library{Name: "Shows", Kind: catalog.KindShows, RootPath: e.t.TempDir()}
	must(st.CreateLibrary(ctx, &shows))
	f.movieLib, f.showLib = movies.ID, shows.ID

	m := catalog.Movie{LibraryID: movies.ID, Title: "Heat", SortTitle: "heat"}
	must(st.CreateMovie(ctx, &m))
	mf := catalog.VideoFile{OwnerKind: catalog.OwnerMovie, OwnerID: m.ID, LibraryID: movies.ID, RelPath: "heat.mkv",
		Size: 1, MTime: time.UnixMilli(1000), Version: "v1", ProbedAt: time.UnixMilli(2000)}
	must(st.SaveVideoFile(ctx, &mf, nil))

	ser := catalog.Series{LibraryID: shows.ID, Title: "Show", SortTitle: "show"}
	must(st.CreateSeries(ctx, &ser))
	sn := catalog.Season{SeriesID: ser.ID, Number: 1}
	must(st.CreateSeason(ctx, &sn))
	ep := catalog.Episode{SeriesID: ser.ID, SeasonID: sn.ID, Number: 1, Title: "Pilot"}
	must(st.SaveEpisode(ctx, &ep))
	ef := catalog.VideoFile{OwnerKind: catalog.OwnerEpisode, OwnerID: ep.ID, LibraryID: shows.ID, RelPath: "s01e01.mkv",
		Size: 1, MTime: time.UnixMilli(1000), Version: "v1", ProbedAt: time.UnixMilli(2000)}
	must(st.SaveVideoFile(ctx, &ef, nil))

	dir := e.app.Config.DataDir
	must(os.MkdirAll(filepath.Join(dir, "img"), 0o755))
	must(os.WriteFile(filepath.Join(dir, "img", "p.jpg"), []byte("jpeg"), 0o644))
	must(st.ReplaceImages(ctx, catalog.OwnerMovie, m.ID, catalog.ImagePoster, []catalog.Image{{FilePath: "img/p.jpg"}}))
	must(st.ReplaceImages(ctx, catalog.OwnerEpisode, ep.ID, catalog.ImageThumb, []catalog.Image{{FilePath: "img/p.jpg"}}))

	f.movie, f.series, f.season, f.episode = m.ID, ser.ID, sn.ID, ep.ID
	f.movieFile, f.episodeFile = mf.ID, ef.ID
	return f
}

var playbackBody = obj{"profile": obj{"protocols": []string{"hls"}, "packagers": []string{"fmp4", "mpegts"}}}

// itemRoutes are the routes a user reaches by an item or library id. Each
// answers 404 not_found for an item the user may not see.
func (f catalogFixture) itemRoutes() []struct {
	method, path string
	body         any
} {
	progress := obj{"position_ms": 1000, "duration_ms": 10000}
	return []struct {
		method, path string
		body         any
	}{
		{"GET", "/api/v1/libraries/" + f.movieLib, nil},
		{"GET", "/api/v1/libraries/" + f.movieLib + "/titles", nil},
		{"GET", "/api/v1/libraries/" + f.movieLib + "/titles?q=heat", nil},
		{"GET", "/api/v1/libraries/" + f.showLib, nil},
		{"GET", "/api/v1/libraries/" + f.showLib + "/titles", nil},
		{"GET", "/api/v1/movies/" + f.movie, nil},
		{"GET", "/api/v1/series/" + f.series, nil},
		{"GET", "/api/v1/seasons/" + f.season + "/episodes", nil},
		{"GET", "/api/v1/episodes/" + f.episode, nil},
		{"GET", "/images/movies/" + f.movie + "/poster", nil},
		{"GET", "/images/episodes/" + f.episode + "/thumb", nil},
		{"POST", "/api/v1/items/" + f.movie + "/playback", playbackBody},
		{"POST", "/api/v1/items/" + f.episode + "/playback", playbackBody},
		{"GET", "/api/v1/items/" + f.movie + "/progress", nil},
		{"PUT", "/api/v1/items/" + f.movie + "/progress", progress},
		{"DELETE", "/api/v1/items/" + f.movie + "/progress", nil},
		{"PUT", "/api/v1/items/" + f.episode + "/progress", progress},
	}
}

func TestUngrantedLibrariesLookMissing(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	f := e.fixture()
	token := e.signIn("viewer", false)

	// An id that names nothing, for comparing the 404 body.
	_, missing, _ := e.callWith(token, "GET", "/api/v1/movies/ghost", nil)

	for _, r := range f.itemRoutes() {
		status, body, _ := e.callWith(token, r.method, r.path, r.body)
		if status != http.StatusNotFound || str(body, "error", "code") != "not_found" {
			t.Errorf("%s %s = %d %v, want 404 not_found", r.method, r.path, status, body)
		}
	}
	if str(missing, "error", "code") != "not_found" {
		t.Fatalf("missing = %v", missing)
	}

	// The list leaves the libraries out.
	_, list, _ := e.callWith(token, "GET", "/api/v1/libraries", nil)
	if items := list["items"].([]any); len(items) != 0 {
		t.Fatalf("libraries = %v, want none", items)
	}
	// And so does the admin's view show both.
	_, list, _ = e.call("GET", "/api/v1/libraries", nil)
	if items := list["items"].([]any); len(items) != 2 {
		t.Fatalf("admin libraries = %v, want 2", items)
	}
}

func TestNoExistenceLeak(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	f := e.fixture()
	token := e.signIn("viewer", false)

	for _, pair := range [][2]string{
		{"/api/v1/movies/" + f.movie, "/api/v1/movies/ghost"},
		{"/api/v1/series/" + f.series, "/api/v1/series/ghost"},
		{"/api/v1/seasons/" + f.season + "/episodes", "/api/v1/seasons/ghost/episodes"},
		{"/api/v1/episodes/" + f.episode, "/api/v1/episodes/ghost"},
		{"/api/v1/libraries/" + f.movieLib, "/api/v1/libraries/ghost"},
		{"/api/v1/libraries/" + f.movieLib + "/titles", "/api/v1/libraries/ghost/titles"},
		{"/images/movies/" + f.movie + "/poster", "/images/movies/ghost/poster"},
	} {
		s1, b1, _ := e.callWith(token, "GET", pair[0], nil)
		s2, b2, _ := e.callWith(token, "GET", pair[1], nil)
		if s1 != s2 || str(b1, "error", "code") != str(b2, "error", "code") || str(b1, "error", "message") != str(b2, "error", "message") {
			t.Errorf("%s = %d %v but %s = %d %v", pair[0], s1, b1, pair[1], s2, b2)
		}
	}
	// Progress and playback use the item id in their message.
	s1, b1, _ := e.callWith(token, "POST", "/api/v1/items/"+f.movie+"/playback", playbackBody)
	s2, b2, _ := e.callWith(token, "POST", "/api/v1/items/ghost/playback", playbackBody)
	if s1 != s2 || str(b1, "error", "message") != str(b2, "error", "message") {
		t.Errorf("playback: %d %v vs %d %v", s1, b1, s2, b2)
	}
}

func TestGrantsMakeLibrariesVisibleAndPlayable(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	f := e.fixture()
	token := e.signIn("viewer", false)
	viewer := e.userID("viewer")
	role := e.newRole("fans")
	e.call("PUT", "/api/v1/admin/users/"+viewer+"/roles", obj{"role_ids": []string{role}})

	grant := func(lib string, roles, users []string) {
		t.Helper()
		if status, body, _ := e.call("PUT", "/api/v1/admin/libraries/"+lib+"/access", obj{"role_ids": roles, "user_ids": users}); status != http.StatusOK {
			t.Fatalf("grant = %d %v", status, body)
		}
	}
	visible := func() []string {
		_, list, _ := e.callWith(token, "GET", "/api/v1/libraries", nil)
		var ids []string
		for _, it := range list["items"].([]any) {
			ids = append(ids, it.(map[string]any)["id"].(string))
		}
		return ids
	}

	// A role grant shows the library and everything in it.
	grant(f.movieLib, []string{role}, []string{})
	if ids := visible(); len(ids) != 1 || ids[0] != f.movieLib {
		t.Fatalf("visible = %v", ids)
	}
	for _, path := range []string{
		"/api/v1/libraries/" + f.movieLib, "/api/v1/libraries/" + f.movieLib + "/titles",
		"/api/v1/movies/" + f.movie, "/images/movies/" + f.movie + "/poster",
	} {
		req, _ := http.NewRequest("GET", e.ts.URL+path, nil)
		req.Header.Set("Authorization", "Bearer "+token)
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		resp.Body.Close()
		if resp.StatusCode != http.StatusOK {
			t.Errorf("GET %s = %d", path, resp.StatusCode)
		}
	}
	// The fixture file has no probed tracks, so playback answers 409; what
	// matters is that it is no longer 404.
	if status, body, _ := e.callWith(token, "POST", "/api/v1/items/"+f.movie+"/playback", playbackBody); status == http.StatusNotFound {
		t.Fatalf("playback = %d %v", status, body)
	}
	if status, _, _ := e.callWith(token, "PUT", "/api/v1/items/"+f.movie+"/progress", obj{"position_ms": 1000, "duration_ms": 10000}); status != http.StatusOK {
		t.Fatalf("progress = %d", status)
	}
	// The other library is still hidden.
	if status, _, _ := e.callWith(token, "GET", "/api/v1/series/"+f.series, nil); status != http.StatusNotFound {
		t.Fatalf("series = %d, want 404", status)
	}

	// A direct grant adds the shows library; the union is both.
	grant(f.showLib, []string{}, []string{viewer})
	if ids := visible(); len(ids) != 2 {
		t.Fatalf("union = %v", ids)
	}
	if status, _, _ := e.callWith(token, "GET", "/api/v1/episodes/"+f.episode, nil); status != http.StatusOK {
		t.Fatalf("episode = %d", status)
	}

	// Removing the grants hides them again.
	grant(f.movieLib, []string{}, []string{})
	grant(f.showLib, []string{}, []string{})
	if ids := visible(); len(ids) != 0 {
		t.Fatalf("after removal = %v", ids)
	}
	if status, _, _ := e.callWith(token, "GET", "/api/v1/movies/"+f.movie, nil); status != http.StatusNotFound {
		t.Fatalf("movie after removal = %d", status)
	}
}

func TestContinueWatchingOmitsLostLibraries(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	f := e.fixture()
	token := e.signIn("viewer", false)
	viewer := e.userID("viewer")
	grant := func(lib string, users []string) {
		t.Helper()
		e.call("PUT", "/api/v1/admin/libraries/"+lib+"/access", obj{"role_ids": []string{}, "user_ids": users})
	}
	grant(f.movieLib, []string{viewer})
	grant(f.showLib, []string{viewer})
	body := obj{"position_ms": 1000, "duration_ms": 10000}
	for _, id := range []string{f.movie, f.episode} {
		if status, _, _ := e.callWith(token, "PUT", "/api/v1/items/"+id+"/progress", body); status != http.StatusOK {
			t.Fatalf("progress %s = %d", id, status)
		}
	}
	count := func(tok string) int {
		_, list, _ := e.callWith(tok, "GET", "/api/v1/continue-watching", nil)
		return len(list["items"].([]any))
	}
	if n := count(token); n != 2 {
		t.Fatalf("continue = %d, want 2", n)
	}
	grant(f.showLib, []string{})
	if n := count(token); n != 1 {
		t.Fatalf("continue after losing shows = %d, want 1", n)
	}
	grant(f.movieLib, []string{})
	if n := count(token); n != 0 {
		t.Fatalf("continue after losing all = %d, want 0", n)
	}
	// The progress rows are untouched: access returns them.
	grant(f.movieLib, []string{viewer})
	if n := count(token); n != 1 {
		t.Fatalf("continue after regrant = %d, want 1", n)
	}
}

func TestAdminSeesEverythingAndAdminOnlyRoutesStayAdminOnly(t *testing.T) {
	e := newEnv(t, &fakeEngine{})
	f := e.fixture()
	for _, path := range []string{
		"/api/v1/libraries/" + f.movieLib, "/api/v1/movies/" + f.movie, "/api/v1/episodes/" + f.episode,
	} {
		if status, _, _ := e.call("GET", path, nil); status != http.StatusOK {
			t.Errorf("admin GET %s = %d", path, status)
		}
	}
	// Activity, jobs and streams are administrator-only, never library-scoped.
	viewer := e.signIn("viewer", false)
	for _, route := range [][2]string{
		{"GET", "/api/v1/activity"}, {"GET", "/api/v1/jobs"}, {"GET", "/api/v1/admin/streams"},
		{"POST", "/api/v1/libraries/" + f.movieLib + "/scan"}, {"PATCH", "/api/v1/libraries/" + f.movieLib},
		{"DELETE", "/api/v1/libraries/" + f.movieLib}, {"POST", "/api/v1/libraries/" + f.movieLib + "/metadata/refresh"},
	} {
		if status, _, _ := e.callWith(viewer, route[0], route[1], obj{}); status != http.StatusForbidden {
			t.Errorf("%v as non-admin = %d, want 403", route, status)
		}
	}
}
