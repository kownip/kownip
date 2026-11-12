package progress

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/identity"
	"github.com/kownip/moss/internal/playback"
)

type fakeItems struct {
	movies   map[string]Summary
	episodes map[string]Summary
	files    map[string]map[string]bool // item id -> file ids
	next     map[string]playback.NextEpisode
	series   map[string][]string // series id -> episode ids in watch order
}

func (f *fakeItems) SeriesEpisodes(_ context.Context, id string) ([]string, bool, error) {
	ids, ok := f.series[id]
	return ids, ok, nil
}

func (f *fakeItems) ItemKind(_ context.Context, id string) (string, bool, error) {
	if _, ok := f.movies[id]; ok {
		return KindMovie, true, nil
	}
	if _, ok := f.episodes[id]; ok {
		return KindEpisode, true, nil
	}
	return "", false, nil
}

func (f *fakeItems) FileExists(_ context.Context, _, itemID, fileID string) (bool, error) {
	return f.files[itemID][fileID], nil
}

func (f *fakeItems) Summary(_ context.Context, kind, id string) (Summary, error) {
	if kind == KindEpisode {
		summary, ok := f.episodes[id]
		if !ok {
			return Summary{}, catalog.ErrNotFound
		}
		return summary, nil
	}
	summary, ok := f.movies[id]
	if !ok {
		return Summary{}, catalog.ErrNotFound
	}
	return summary, nil
}

func (f *fakeItems) NextEpisode(_ context.Context, id string) (playback.NextEpisode, bool, error) {
	next, ok := f.next[id]
	return next, ok, nil
}

type handlerEnv struct {
	t     *testing.T
	store *Store
	now   *time.Time
	mux   *api.Mux
	items *fakeItems
}

func newHandlerEnv(t *testing.T) *handlerEnv {
	t.Helper()
	store, now := newTestStore(t)
	items := &fakeItems{
		movies: map[string]Summary{
			"m1": {ID: "m1", Title: "First", Year: 2001},
			"m2": {ID: "m2", Title: "Second", Year: 2002},
			"m3": {ID: "m3", Title: "Third", Year: 2003},
		},
		episodes: map[string]Summary{
			"e1": {ID: "e1", SeriesID: "s1", Title: "The Show", Year: 2010},
			"e2": {ID: "e2", SeriesID: "s1", Title: "The Show", Year: 2010},
			"e3": {ID: "e3", SeriesID: "s1", Title: "The Show", Year: 2010},
		},
		files: map[string]map[string]bool{
			"m1": {"f1": true},
			"e1": {"ef1": true},
		},
		next: map[string]playback.NextEpisode{
			"e1": {ID: "e2", SeriesID: "s1", SeasonID: "se1", SeasonNumber: 1, Number: 2, Title: "Second"},
		},
	}
	mux := api.NewMux()
	New(store, items, slog.New(slog.NewTextHandler(io.Discard, nil))).Routes(mux)
	return &handlerEnv{t: t, store: store, now: now, mux: mux, items: items}
}

// serve runs req as the signed-in user "local", as the server's auth
// middleware would.
func (e *handlerEnv) serve(rec *httptest.ResponseRecorder, req *http.Request) {
	e.mux.ServeHTTP(rec, req.WithContext(identity.WithUser(req.Context(), identity.User{ID: "local"})))
}

func (e *handlerEnv) do(method, target, body string) *httptest.ResponseRecorder {
	e.t.Helper()
	var reader io.Reader
	if body != "" {
		reader = strings.NewReader(body)
	}
	req := httptest.NewRequest(method, target, reader)
	rec := httptest.NewRecorder()
	e.serve(rec, req)
	return rec
}

func decode[T any](t *testing.T, rec *httptest.ResponseRecorder) T {
	t.Helper()
	var v T
	if err := json.Unmarshal(rec.Body.Bytes(), &v); err != nil {
		t.Fatalf("decode %q: %v", rec.Body.String(), err)
	}
	return v
}

func errorCode(t *testing.T, rec *httptest.ResponseRecorder) string {
	t.Helper()
	body := decode[struct {
		Error struct {
			Code string `json:"code"`
		} `json:"error"`
	}](t, rec)
	return body.Error.Code
}

func TestHeartbeatStoresProgress(t *testing.T) {
	e := newHandlerEnv(t)
	rec := e.do(http.MethodPut, "/api/v1/items/m1/progress",
		`{"position_ms":1000,"duration_ms":10000,"file_id":"f1"}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("status = %d, body = %s", rec.Code, rec.Body)
	}
	got := decode[stateResponse](t, rec)
	if got.ItemID != "m1" || got.PositionMS != 1000 || got.DurationMS != 10000 || got.Watched {
		t.Errorf("state = %+v", got)
	}
	if got.UpdatedAt.IsZero() {
		t.Error("updated_at is zero")
	}

	rec = e.do(http.MethodGet, "/api/v1/items/m1/progress", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("get status = %d, body = %s", rec.Code, rec.Body)
	}
	if got := decode[stateResponse](t, rec); got.PositionMS != 1000 {
		t.Errorf("get state = %+v", got)
	}
}

func TestHeartbeatWatchedRules(t *testing.T) {
	e := newHandlerEnv(t)
	tests := []struct {
		name    string
		body    string
		watched bool
	}{
		{"ninety percent", `{"position_ms":9000,"duration_ms":10000}`, true},
		{"below ninety percent", `{"position_ms":8999,"duration_ms":10000}`, false},
		{"explicit true", `{"position_ms":10,"duration_ms":10000,"watched":true}`, true},
		{"explicit false", `{"position_ms":9900,"duration_ms":10000,"watched":false}`, false},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			rec := e.do(http.MethodPut, "/api/v1/items/m1/progress", tc.body)
			if rec.Code != http.StatusOK {
				t.Fatalf("status = %d, body = %s", rec.Code, rec.Body)
			}
			if got := decode[stateResponse](t, rec); got.Watched != tc.watched {
				t.Errorf("watched = %v, want %v", got.Watched, tc.watched)
			}
		})
	}
}

func TestHeartbeatValidation(t *testing.T) {
	e := newHandlerEnv(t)
	tests := []struct {
		name   string
		target string
		body   string
		status int
		code   string
	}{
		{"negative position", "/api/v1/items/m1/progress", `{"position_ms":-1,"duration_ms":10}`, 400, "invalid_position"},
		{"zero duration", "/api/v1/items/m1/progress", `{"position_ms":0,"duration_ms":0}`, 400, "invalid_position"},
		{"position past duration", "/api/v1/items/m1/progress", `{"position_ms":11,"duration_ms":10}`, 400, "invalid_position"},
		{"missing fields", "/api/v1/items/m1/progress", `{}`, 400, "invalid_position"},
		{"unknown field", "/api/v1/items/m1/progress", `{"position_ms":1,"duration_ms":10,"bogus":1}`, 400, "invalid_json"},
		{"unknown item", "/api/v1/items/nope/progress", `{"position_ms":1,"duration_ms":10}`, 404, "not_found"},
		{"unknown file", "/api/v1/items/m1/progress", `{"position_ms":1,"duration_ms":10,"file_id":"nope"}`, 404, "file_not_found"},
		{"delete unknown item", "/api/v1/items/nope/progress", "", 404, "not_found"},
		{"bad limit", "/api/v1/continue-watching?limit=0", "", 400, "invalid_limit"},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			method := http.MethodPut
			if strings.HasPrefix(tc.name, "delete") {
				method = http.MethodDelete
			}
			if strings.HasPrefix(tc.name, "bad limit") {
				method = http.MethodGet
			}
			rec := e.do(method, tc.target, tc.body)
			if rec.Code != tc.status {
				t.Fatalf("status = %d, want %d; body = %s", rec.Code, tc.status, rec.Body)
			}
			if got := errorCode(t, rec); got != tc.code {
				t.Errorf("code = %q, want %q", got, tc.code)
			}
		})
	}
}

func TestHeartbeatRejectsOversizeBody(t *testing.T) {
	e := newHandlerEnv(t)
	body := `{"position_ms":1,"duration_ms":10,"file_id":"` + strings.Repeat("a", api.MaxBodyBytes+1) + `"}`
	rec := e.do(http.MethodPut, "/api/v1/items/m1/progress", body)
	if rec.Code != http.StatusRequestEntityTooLarge {
		t.Fatalf("status = %d, body = %s", rec.Code, rec.Body)
	}
	if got := errorCode(t, rec); got != "body_too_large" {
		t.Errorf("code = %q, want body_too_large", got)
	}
}

func TestDeleteThenGet(t *testing.T) {
	e := newHandlerEnv(t)
	if rec := e.do(http.MethodPut, "/api/v1/items/m1/progress",
		`{"position_ms":1000,"duration_ms":10000}`); rec.Code != http.StatusOK {
		t.Fatalf("put status = %d", rec.Code)
	}
	for i := 0; i < 2; i++ {
		if rec := e.do(http.MethodDelete, "/api/v1/items/m1/progress", ""); rec.Code != http.StatusNoContent {
			t.Fatalf("delete %d status = %d, body = %s", i, rec.Code, rec.Body)
		}
	}
	rec := e.do(http.MethodGet, "/api/v1/items/m1/progress", "")
	if rec.Code != http.StatusNotFound {
		t.Fatalf("get status = %d, want 404", rec.Code)
	}
	if got := errorCode(t, rec); got != "no_progress" {
		t.Errorf("code = %q, want no_progress", got)
	}
}

func TestContinueWatching(t *testing.T) {
	e := newHandlerEnv(t)
	upsert := func(id string) {
		t.Helper()
		if err := e.store.Upsert(context.Background(), Entry{
			UserID: "local", OwnerKind: KindMovie, OwnerID: id,
			PositionMS: 1000, DurationMS: 10000,
		}); err != nil {
			t.Fatal(err)
		}
		*e.now = (*e.now).Add(time.Second)
	}
	upsert("m3")
	upsert("m1")
	upsert("m2")
	// m3 disappears from the catalog after progress was saved.
	delete(e.items.movies, "m3")
	// Watched and zero-position entries are not continue-watching.
	if err := e.store.Upsert(context.Background(), Entry{
		UserID: "local", OwnerKind: KindMovie, OwnerID: "m2",
		PositionMS: 9000, DurationMS: 10000, Watched: true,
	}); err != nil {
		t.Fatal(err)
	}

	rec := e.do(http.MethodGet, "/api/v1/continue-watching", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("status = %d, body = %s", rec.Code, rec.Body)
	}
	got := decode[continueResponse](t, rec)
	if len(got.Items) != 1 || got.Items[0].ItemID != "m1" || got.Items[0].Title != "First" {
		t.Fatalf("items = %+v", got.Items)
	}

	// The default and explicit limit are capped by what exists.
	rec = e.do(http.MethodGet, "/api/v1/continue-watching?limit=1", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("limit status = %d", rec.Code)
	}
	if got := decode[continueResponse](t, rec); len(got.Items) != 1 {
		t.Errorf("limit items = %+v", got.Items)
	}

	// An empty list is [], not null.
	empty := newHandlerEnv(t)
	rec = empty.do(http.MethodGet, "/api/v1/continue-watching", "")
	if strings.TrimSpace(rec.Body.String()) != `{"items":[]}` {
		t.Errorf("empty body = %s", rec.Body)
	}
}

func TestEpisodeHeartbeat(t *testing.T) {
	e := newHandlerEnv(t)
	ctx := context.Background()

	rec := e.do(http.MethodPut, "/api/v1/items/e1/progress",
		`{"position_ms":2000,"duration_ms":10000,"file_id":"ef1"}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("put status = %d, body = %s", rec.Code, rec.Body)
	}
	if got := decode[stateResponse](t, rec); got.ItemID != "e1" || got.PositionMS != 2000 {
		t.Errorf("state = %+v", got)
	}
	stored, err := e.store.Get(ctx, "local", KindEpisode, "e1")
	if err != nil {
		t.Fatal(err)
	}
	if stored.OwnerKind != KindEpisode || stored.PositionMS != 2000 {
		t.Errorf("stored = %+v", stored)
	}
	// The same id never writes a movie row.
	if _, err := e.store.Get(ctx, "local", KindMovie, "e1"); !errors.Is(err, ErrNotFound) {
		t.Errorf("movie row for e1 err = %v, want ErrNotFound", err)
	}

	rec = e.do(http.MethodGet, "/api/v1/items/e1/progress", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("get status = %d, body = %s", rec.Code, rec.Body)
	}
	if got := decode[stateResponse](t, rec); got.PositionMS != 2000 {
		t.Errorf("get state = %+v", got)
	}

	// A file must belong to the resolved item: a movie's file is not an
	// episode's file.
	rec = e.do(http.MethodPut, "/api/v1/items/e1/progress",
		`{"position_ms":1,"duration_ms":10,"file_id":"f1"}`)
	if rec.Code != http.StatusNotFound || errorCode(t, rec) != "file_not_found" {
		t.Errorf("foreign file = %d %s", rec.Code, rec.Body)
	}

	if rec := e.do(http.MethodDelete, "/api/v1/items/e1/progress", ""); rec.Code != http.StatusNoContent {
		t.Fatalf("delete status = %d, body = %s", rec.Code, rec.Body)
	}
	rec = e.do(http.MethodGet, "/api/v1/items/e1/progress", "")
	if rec.Code != http.StatusNotFound || errorCode(t, rec) != "no_progress" {
		t.Errorf("after delete = %d %s", rec.Code, rec.Body)
	}
}

func TestEpisodeWatchedRule(t *testing.T) {
	e := newHandlerEnv(t)
	rec := e.do(http.MethodPut, "/api/v1/items/e1/progress", `{"position_ms":9000,"duration_ms":10000}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("status = %d, body = %s", rec.Code, rec.Body)
	}
	if got := decode[stateResponse](t, rec); !got.Watched {
		t.Errorf("watched = %v, want true at 90%%", got.Watched)
	}
}

func TestContinueWatchingWithEpisodes(t *testing.T) {
	e := newHandlerEnv(t)
	ctx := context.Background()
	upsert := func(kind, id string) {
		t.Helper()
		if err := e.store.Upsert(ctx, Entry{
			UserID: "local", OwnerKind: kind, OwnerID: id,
			PositionMS: 1000, DurationMS: 10000,
		}); err != nil {
			t.Fatal(err)
		}
		*e.now = (*e.now).Add(time.Second)
	}
	upsert(KindEpisode, "e1")
	upsert(KindMovie, "m1")
	upsert(KindEpisode, "e2") // e2 has no next episode
	upsert(KindEpisode, "gone")
	delete(e.items.episodes, "gone") // deleted from the catalog after progress

	rec := e.do(http.MethodGet, "/api/v1/continue-watching", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("status = %d, body = %s", rec.Code, rec.Body)
	}
	got := decode[continueResponse](t, rec)
	if len(got.Items) != 2 {
		t.Fatalf("items = %+v", got.Items)
	}
	// Newest first; the vanished episode and older episode of the same show are skipped.
	want := []string{"e2", "m1"}
	for i, id := range want {
		if got.Items[i].ItemID != id {
			t.Errorf("items[%d] = %q, want %q", i, got.Items[i].ItemID, id)
		}
	}
	if got.Items[0].Title != "The Show" || got.Items[0].Year != 2010 {
		t.Errorf("episode summary = %+v", got.Items[0])
	}
	if got.Items[0].NextEpisode != nil {
		t.Errorf("last episode next_episode = %+v, want null", got.Items[0].NextEpisode)
	}
	if got.Items[1].NextEpisode != nil {
		t.Errorf("movie next_episode = %+v, want null", got.Items[1].NextEpisode)
	}
	if !strings.Contains(rec.Body.String(), `"next_episode":null`) {
		t.Errorf("movie next_episode must encode as null, body = %s", rec.Body)
	}
}

func TestContinueWatchingGroupsSeriesBeforeLimit(t *testing.T) {
	e := newHandlerEnv(t)
	ctx := context.Background()
	e.items.episodes["other"] = Summary{ID: "other", SeriesID: "s2", Title: "The Show", Year: 2010}
	for _, id := range []string{"other", "e2", "e1"} {
		if err := e.store.Upsert(ctx, Entry{UserID: "local", OwnerKind: KindEpisode, OwnerID: id, PositionMS: 1000, DurationMS: 10000}); err != nil {
			t.Fatal(err)
		}
		*e.now = (*e.now).Add(time.Second)
	}
	rec := e.do(http.MethodGet, "/api/v1/continue-watching?limit=2", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("status = %d, body = %s", rec.Code, rec.Body)
	}
	got := decode[continueResponse](t, rec)
	if len(got.Items) != 2 || got.Items[0].ItemID != "e1" || got.Items[1].ItemID != "other" {
		t.Fatalf("items = %+v", got.Items)
	}
	if ep := got.Items[0].NextEpisode; ep == nil || ep.ID != "e2" {
		t.Errorf("next episode = %+v", ep)
	}
}

func TestContinueWatchingMalformedQuery(t *testing.T) {
	e := newHandlerEnv(t)
	req := httptest.NewRequest(http.MethodGet, "/api/v1/continue-watching", nil)
	req.URL.RawQuery = "%zz"
	rec := httptest.NewRecorder()
	e.serve(rec, req)
	if rec.Code != http.StatusBadRequest {
		t.Fatalf("status = %d, body = %s", rec.Code, rec.Body)
	}
	if got := errorCode(t, rec); got != "invalid_query_string" {
		t.Errorf("code = %q", got)
	}
}

func TestResumeLookup(t *testing.T) {
	e := newHandlerEnv(t)
	ctx := identity.WithUser(context.Background(), identity.User{ID: "local"})
	lookup := NewResumeLookup(e.store, nil)

	if ms, ok := lookup.ResumePosition(ctx, KindMovie, "m1"); ok || ms != 0 {
		t.Fatalf("missing = (%d, %v), want (0, false)", ms, ok)
	}

	if err := e.store.Upsert(ctx, Entry{
		UserID: "local", OwnerKind: KindMovie, OwnerID: "m1",
		PositionMS: 1234, DurationMS: 10000,
	}); err != nil {
		t.Fatal(err)
	}
	if ms, ok := lookup.ResumePosition(ctx, KindMovie, "m1"); !ok || ms != 1234 {
		t.Errorf("resume = (%d, %v), want (1234, true)", ms, ok)
	}

	if err := e.store.Upsert(ctx, Entry{
		UserID: "local", OwnerKind: KindMovie, OwnerID: "m1",
		PositionMS: 1234, DurationMS: 10000, Watched: true,
	}); err != nil {
		t.Fatal(err)
	}
	if ms, ok := lookup.ResumePosition(ctx, KindMovie, "m1"); ok || ms != 0 {
		t.Errorf("watched = (%d, %v), want (0, false)", ms, ok)
	}

	if err := e.store.Upsert(ctx, Entry{
		UserID: "local", OwnerKind: KindMovie, OwnerID: "m1",
		PositionMS: 0, DurationMS: 10000,
	}); err != nil {
		t.Fatal(err)
	}
	if ms, ok := lookup.ResumePosition(ctx, KindMovie, "m1"); ok || ms != 0 {
		t.Errorf("zero position = (%d, %v), want (0, false)", ms, ok)
	}

	// Progress is keyed by owner kind: an episode id never reads a movie row.
	if err := e.store.Upsert(ctx, Entry{
		UserID: "local", OwnerKind: KindEpisode, OwnerID: "e1",
		PositionMS: 4321, DurationMS: 10000,
	}); err != nil {
		t.Fatal(err)
	}
	if ms, ok := lookup.ResumePosition(ctx, KindEpisode, "e1"); !ok || ms != 4321 {
		t.Errorf("episode resume = (%d, %v), want (4321, true)", ms, ok)
	}
	if ms, ok := lookup.ResumePosition(ctx, KindMovie, "e1"); ok || ms != 0 {
		t.Errorf("movie lookup of an episode = (%d, %v), want (0, false)", ms, ok)
	}
}
