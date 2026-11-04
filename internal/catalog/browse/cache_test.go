package browse

import (
	"context"
	"io"
	"net/http"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
)

// conditional fetches target as user with If-None-Match set to etag.
func (e *titlesEnv) conditional(user, target, etag string) (int, []byte, http.Header) {
	e.t.Helper()
	req, err := http.NewRequest(http.MethodGet, e.url+target, nil)
	if err != nil {
		e.t.Fatal(err)
	}
	if user != "" {
		req.Header.Set("X-User", user)
	}
	req.Header.Set("If-None-Match", etag)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		e.t.Fatal(err)
	}
	defer resp.Body.Close()
	raw, _ := io.ReadAll(resp.Body)
	return resp.StatusCode, raw, resp.Header
}

// etagOf fetches target and returns its ETag, checking the caching headers.
func (e *titlesEnv) etagOf(user, target string) string {
	e.t.Helper()
	req, err := http.NewRequest(http.MethodGet, e.url+target, nil)
	if err != nil {
		e.t.Fatal(err)
	}
	if user != "" {
		req.Header.Set("X-User", user)
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		e.t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		e.t.Fatalf("%s = %d, want 200", target, resp.StatusCode)
	}
	if got := resp.Header.Get("Cache-Control"); got != "private, max-age=60" {
		e.t.Errorf("%s Cache-Control = %q", target, got)
	}
	etag := resp.Header.Get("ETag")
	if etag == "" {
		e.t.Fatalf("%s has no ETag", target)
	}
	return etag
}

func TestTitlesAnswer304WhileUnchanged(t *testing.T) {
	e := newTitlesEnv(t, nil)
	seedTitles(t, e)

	etag := e.etagOf("", "/api/v1/titles")
	status, raw, header := e.conditional("", "/api/v1/titles", etag)
	if status != http.StatusNotModified || len(raw) != 0 {
		t.Fatalf("revalidation = %d %q, want an empty 304", status, raw)
	}
	if header.Get("ETag") != etag || header.Get("Cache-Control") != "private, max-age=60" {
		t.Errorf("304 headers = ETag %q, Cache-Control %q", header.Get("ETag"), header.Get("Cache-Control"))
	}
	if status, _, _ := e.conditional("", "/api/v1/titles", `"other"`); status != http.StatusOK {
		t.Errorf("a different ETag = %d, want 200", status)
	}
}

func TestRowsAnswer304WithoutRunningTheQuery(t *testing.T) {
	e := newTitlesEnv(t, nil)
	seedTitles(t, e)

	// tag reads title_tags. Once that table is gone the query fails, so only a
	// 304 that skips the query can still answer.
	target := "/api/v1/rows/just_added?tag=favourite"
	etag := e.etagOf("", target)
	if _, err := e.db.ExecContext(context.Background(), "DROP TABLE title_tags"); err != nil {
		t.Fatal(err)
	}
	if status, _, _ := e.conditional("", target, etag); status != http.StatusNotModified {
		t.Fatalf("revalidation = %d, want 304 without the query", status)
	}
	if status, _, _ := e.get("", target); status != http.StatusInternalServerError {
		t.Fatalf("the query without a tag table = %d, want the query to fail", status)
	}
}

func TestTitleETagChangesWhenALibraryChanges(t *testing.T) {
	e := newTitlesEnv(t, nil)
	films, _, _ := seedTitles(t, e)
	ctx := context.Background()

	target := "/api/v1/libraries/" + films.ID + "/titles?sort=added_desc"
	before := e.etagOf("", target)

	// A new title in the library: a scan writes it.
	m := catalog.Movie{LibraryID: films.ID, Title: "Echo", SortTitle: "Echo"}
	if err := e.store.CreateMovie(ctx, &m); err != nil {
		t.Fatal(err)
	}
	status, raw, _ := e.conditional("", target, before)
	if status != http.StatusOK {
		t.Fatalf("after a new title = %d %s, want 200", status, raw)
	}
	after := e.etagOf("", target)
	if after == before {
		t.Fatal("the ETag did not change after a new title")
	}

	// A metadata write moves the stamp too, even though no title is added.
	u := catalog.MovieUpdate{Title: "Echo", SortTitle: "Echo", Ratings: []byte(`[{"source":"tmdb","value":8,"votes":1}]`),
		MatchStatus: catalog.MatchMatched}
	if err := e.store.ApplyMovieMetadata(ctx, m.ID, u); err != nil {
		t.Fatal(err)
	}
	if e.etagOf("", target) == after {
		t.Fatal("the ETag did not change after a metadata write")
	}

	// A library edit and a scan finishing move the stamp as well.
	edited := e.etagOf("", target)
	name := "Films renamed"
	if _, err := e.store.UpdateLibrary(ctx, films.ID, catalog.LibraryPatch{Name: &name}); err != nil {
		t.Fatal(err)
	}
	if e.etagOf("", target) == edited {
		t.Fatal("the ETag did not change after a library edit")
	}
	edited = e.etagOf("", target)
	if err := e.store.TouchScan(ctx, films.ID, time.Now()); err != nil {
		t.Fatal(err)
	}
	if e.etagOf("", target) == edited {
		t.Fatal("the ETag did not change after a scan")
	}
}

func TestTitleETagChangesWhenAccessChanges(t *testing.T) {
	access := fixedAccess{}
	e := newTitlesEnv(t, access)
	films, filmsB, _ := seedTitles(t, e)
	access["u1"] = []string{films.ID}

	before := e.etagOf("u1", "/api/v1/titles")
	// Granting films B to u1 changes what the list holds, so the tag changes.
	access["u1"] = []string{films.ID, filmsB.ID}
	if after := e.etagOf("u1", "/api/v1/titles"); after == before {
		t.Fatal("the ETag did not change when the user gained a library")
	}
	// Another user's view of the same request is not affected by u1's grants.
	access["u2"] = []string{films.ID}
	if e.etagOf("u2", "/api/v1/titles") == e.etagOf("u1", "/api/v1/titles") {
		t.Fatal("two users with different libraries share an ETag")
	}
}
