package catalog

import (
	"context"
	"encoding/json"
	"errors"
	"reflect"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/db"
)

func fullUpdate() MovieUpdate {
	return MovieUpdate{
		Title: "Heat", SortTitle: "heat", OriginalTitle: "Heat (orig)", OriginalLanguage: "en",
		Year: 1995, ReleaseDate: "1995-12-15", RuntimeS: 10200, Status: "Released",
		Overview: "A crew.", Tagline: "A Los Angeles crime saga", Homepage: "https://example.com",
		ContentRating: "R", Adult: true,
		Ratings:             json.RawMessage(`[{"source":"tmdb","value":8.2,"votes":100}]`),
		Genres:              []string{"Crime", "Drama"},
		Keywords:            []string{"heist"},
		ProductionCompanies: []string{"Regency"},
		ProductionCountries: []string{"US"},
		SpokenLanguages:     []string{"en", "es"},
		CollectionName:      "Collection", MatchStatus: MatchManual,
	}
}

func TestApplyMovieMetadataRoundTrip(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	stamp := time.UnixMilli(1_700_000_000_000)
	s.now = func() time.Time { return stamp }
	m := mustMovie(t, s, mustLibrary(t, s), "heat", 0)

	u := fullUpdate()
	if err := s.ApplyMovieMetadata(ctx, m.ID, u); err != nil {
		t.Fatal(err)
	}
	got, err := s.GetMovie(ctx, m.ID)
	if err != nil {
		t.Fatal(err)
	}
	want := Movie{
		ID: m.ID, LibraryID: m.LibraryID, Title: u.Title, SortTitle: u.SortTitle, Year: u.Year,
		MatchStatus: MatchManual, AddedAt: stamp, UpdatedAt: stamp,
		OriginalTitle: u.OriginalTitle, OriginalLanguage: u.OriginalLanguage, ReleaseDate: u.ReleaseDate,
		RuntimeS: u.RuntimeS, Status: u.Status, Overview: u.Overview, Tagline: u.Tagline, Homepage: u.Homepage,
		ContentRating: u.ContentRating, Adult: true, Ratings: u.Ratings, Genres: u.Genres, Keywords: u.Keywords,
		ProductionCompanies: u.ProductionCompanies, ProductionCountries: u.ProductionCountries,
		SpokenLanguages: u.SpokenLanguages, CollectionName: u.CollectionName, MetadataUpdatedAt: stamp,
	}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("movie =\n%+v\nwant\n%+v", got, want)
	}
	found, err := s.FindMovie(ctx, m.LibraryID, "Heat", 1995)
	if err != nil || !reflect.DeepEqual(found, want) {
		t.Errorf("FindMovie = %+v, %v", found, err)
	}
}

func TestApplyMovieMetadataTimestampsAndDefaultStatus(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	m := mustMovie(t, s, mustLibrary(t, s), "A", 2000)
	if !m.UpdatedAt.Equal(m.AddedAt) {
		t.Fatal("setup")
	}
	before, _ := s.GetMovie(ctx, m.ID)
	if !before.MetadataUpdatedAt.IsZero() || before.MatchStatus != MatchUnmatched {
		t.Fatalf("fresh movie = %+v", before)
	}
	later := time.UnixMilli(m.AddedAt.UnixMilli() + 5000)
	s.now = func() time.Time { return later }
	if err := s.ApplyMovieMetadata(ctx, m.ID, MovieUpdate{Title: "A", SortTitle: "a"}); err != nil {
		t.Fatal(err)
	}
	got, _ := s.GetMovie(ctx, m.ID)
	if got.MatchStatus != MatchMatched {
		t.Errorf("status = %q, want matched", got.MatchStatus)
	}
	if !got.MetadataUpdatedAt.Equal(later) || !got.UpdatedAt.Equal(later) || got.AddedAt.UnixMilli() != m.AddedAt.UnixMilli() {
		t.Errorf("timestamps = %v %v %v", got.MetadataUpdatedAt, got.UpdatedAt, got.AddedAt)
	}
	// Empty values overwrite.
	if got.Year != 0 {
		t.Errorf("year = %d, want 0", got.Year)
	}
	if err := s.ApplyMovieMetadata(ctx, m.ID, MovieUpdate{Title: "A", SortTitle: "a", MatchStatus: "bogus"}); err == nil {
		t.Error("invalid match status accepted")
	}
}

func TestApplyMovieMetadataUnknownMovie(t *testing.T) {
	s := newTestStore(t)
	if err := s.ApplyMovieMetadata(context.Background(), "nope", fullUpdate()); !errors.Is(err, ErrNotFound) {
		t.Errorf("err = %v, want ErrNotFound", err)
	}
}

func TestApplyMovieMetadataLockedFields(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	m := mustMovie(t, s, mustLibrary(t, s), "Mine", 2001)
	if err := s.SetLockedFields(ctx, m.ID, []string{"title", "overview", "genres", "ratings"}); err != nil {
		t.Fatal(err)
	}
	if err := s.ApplyMovieMetadata(ctx, m.ID, fullUpdate()); err != nil {
		t.Fatal(err)
	}
	got, _ := s.GetMovie(ctx, m.ID)
	if got.Title != "Mine" || got.Overview != "" || got.Genres != nil || got.Ratings != nil {
		t.Errorf("locked fields overwritten: %+v", got)
	}
	if got.SortTitle != "heat" || got.Tagline == "" || got.Keywords == nil || got.Year != 1995 {
		t.Errorf("unlocked fields not written: %+v", got)
	}
	if !reflect.DeepEqual(got.LockedFields, []string{"title", "overview", "genres", "ratings"}) {
		t.Errorf("locked fields = %v", got.LockedFields)
	}

	if err := s.SetLockedFields(ctx, m.ID, nil); err != nil {
		t.Fatal(err)
	}
	if err := s.ApplyMovieMetadata(ctx, m.ID, fullUpdate()); err != nil {
		t.Fatal(err)
	}
	got, _ = s.GetMovie(ctx, m.ID)
	if got.Title != "Heat" || got.Overview != "A crew." || got.LockedFields != nil {
		t.Errorf("after unlock: %+v", got)
	}
}

func TestNilVersusEmptyLists(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	m := mustMovie(t, s, mustLibrary(t, s), "L", 0)
	u := fullUpdate()
	if err := s.ApplyMovieMetadata(ctx, m.ID, u); err != nil {
		t.Fatal(err)
	}
	u.Genres, u.Keywords = []string{}, nil
	u.ProductionCompanies, u.ProductionCountries, u.SpokenLanguages = []string{}, nil, []string{}
	u.Ratings = json.RawMessage{}
	if err := s.ApplyMovieMetadata(ctx, m.ID, u); err != nil {
		t.Fatal(err)
	}
	got, _ := s.GetMovie(ctx, m.ID)
	if got.Genres != nil || got.Keywords != nil || got.ProductionCompanies != nil ||
		got.ProductionCountries != nil || got.SpokenLanguages != nil || got.Ratings != nil {
		t.Errorf("empty lists not read back as nil: %+v", got)
	}
	var n int
	if err := s.conn.QueryRowContext(ctx, "SELECT COUNT(*) FROM movies WHERE genres IS NULL AND ratings IS NULL").Scan(&n); err != nil || n != 1 {
		t.Errorf("columns not NULL: %d, %v", n, err)
	}
}

func TestCreateMovieStoresMetadataFields(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	m := Movie{LibraryID: lib.ID, Title: "T", SortTitle: "t", Overview: "o", Adult: true,
		Genres: []string{"a"}, LockedFields: []string{"title"}, Ratings: json.RawMessage(`[]`)}
	if err := s.CreateMovie(ctx, &m); err != nil {
		t.Fatal(err)
	}
	got, err := s.GetMovie(ctx, m.ID)
	if err != nil || got.Overview != "o" || !got.Adult || !reflect.DeepEqual(got.Genres, []string{"a"}) ||
		!reflect.DeepEqual(got.LockedFields, []string{"title"}) || string(got.Ratings) != "[]" {
		t.Errorf("got %+v, %v", got, err)
	}
}

func TestMatchStatusAndLockHelpers(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	m := mustMovie(t, s, mustLibrary(t, s), "H", 0)
	for _, st := range []string{MatchMatched, MatchManual, MatchUnmatched} {
		if err := s.SetMatchStatus(ctx, m.ID, st); err != nil {
			t.Fatal(err)
		}
		if got, _ := s.GetMovie(ctx, m.ID); got.MatchStatus != st {
			t.Errorf("status = %q, want %q", got.MatchStatus, st)
		}
	}
	if err := s.SetMatchStatus(ctx, m.ID, "weird"); err == nil {
		t.Error("invalid status accepted")
	}
	if err := s.SetMatchStatus(ctx, "nope", MatchManual); !errors.Is(err, ErrNotFound) {
		t.Errorf("SetMatchStatus unknown = %v", err)
	}
	if err := s.SetLockedFields(ctx, "nope", []string{"title"}); !errors.Is(err, ErrNotFound) {
		t.Errorf("SetLockedFields unknown = %v", err)
	}
	if err := s.SetLockedFields(ctx, m.ID, []string{"title"}); err != nil {
		t.Fatal(err)
	}
	if got, _ := s.GetMovie(ctx, m.ID); !reflect.DeepEqual(got.LockedFields, []string{"title"}) {
		t.Errorf("locked = %v", got.LockedFields)
	}
}

func TestExternalIDs(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	if ids, err := s.ExternalIDs(ctx, OwnerMovie, "m1"); err != nil || ids == nil || len(ids) != 0 {
		t.Fatalf("empty ExternalIDs = %v, %v", ids, err)
	}
	for i := 0; i < 2; i++ { // idempotent
		if err := s.SetExternalID(ctx, OwnerMovie, "m1", "tmdb", "603"); err != nil {
			t.Fatal(err)
		}
	}
	if err := s.SetExternalID(ctx, OwnerMovie, "m1", "imdb", "tt0133093"); err != nil {
		t.Fatal(err)
	}
	if err := s.SetExternalID(ctx, OwnerMovie, "m2", "tmdb", "604"); err != nil {
		t.Fatal(err)
	}
	ids, _ := s.ExternalIDs(ctx, OwnerMovie, "m1")
	if !reflect.DeepEqual(ids, map[string]string{"tmdb": "603", "imdb": "tt0133093"}) {
		t.Errorf("ids = %v", ids)
	}
	if err := s.SetExternalID(ctx, OwnerMovie, "m1", "tmdb", "999"); err != nil {
		t.Fatal(err)
	}
	ids, _ = s.ExternalIDs(ctx, OwnerMovie, "m1")
	if ids["tmdb"] != "999" || len(ids) != 2 {
		t.Errorf("after replace ids = %v", ids)
	}
	if id, err := s.FindByExternalID(ctx, OwnerMovie, "tmdb", "604"); err != nil || id != "m2" {
		t.Errorf("FindByExternalID = %q, %v", id, err)
	}
	if _, err := s.FindByExternalID(ctx, OwnerMovie, "tmdb", "603"); !errors.Is(err, ErrNotFound) {
		t.Errorf("replaced id still found: %v", err)
	}
	if _, err := s.FindByExternalID(ctx, OwnerMovie, "tvdb", "1"); !errors.Is(err, ErrNotFound) {
		t.Errorf("err = %v, want ErrNotFound", err)
	}
}

func TestProviderData(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	m := mustMovie(t, s, mustLibrary(t, s), "P", 0)
	if _, _, err := s.ProviderData(ctx, m.ID, "tmdb"); !errors.Is(err, ErrNotFound) {
		t.Fatalf("absent = %v", err)
	}
	at := time.UnixMilli(1234567)
	if err := s.SaveProviderData(ctx, m.ID, "tmdb", at, []byte(`{"a":1}`)); err != nil {
		t.Fatal(err)
	}
	p, gotAt, err := s.ProviderData(ctx, m.ID, "tmdb")
	if err != nil || string(p) != `{"a":1}` || !gotAt.Equal(at) {
		t.Fatalf("got %s %v %v", p, gotAt, err)
	}
	at2 := time.UnixMilli(7654321)
	if err := s.SaveProviderData(ctx, m.ID, "tmdb", at2, []byte(`{"b":2}`)); err != nil {
		t.Fatal(err)
	}
	p, gotAt, _ = s.ProviderData(ctx, m.ID, "tmdb")
	if string(p) != `{"b":2}` || !gotAt.Equal(at2) {
		t.Errorf("after replace %s %v", p, gotAt)
	}
	if _, _, err := s.ProviderData(ctx, m.ID, "other"); !errors.Is(err, ErrNotFound) {
		t.Errorf("other provider = %v", err)
	}
}

func TestReplaceImages(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	if err := s.ReplaceImages(ctx, OwnerMovie, "m1", ImagePoster, []Image{
		{FilePath: "p1.jpg", SourceURL: "http://x/p1", OwnerID: "ignored", Kind: ImageThumb, ID: "fixed"},
		{FilePath: "p2.jpg"},
	}); err != nil {
		t.Fatal(err)
	}
	if err := s.ReplaceImages(ctx, OwnerMovie, "m1", ImageBackdrop, []Image{{FilePath: "b1.jpg"}}); err != nil {
		t.Fatal(err)
	}
	if err := s.ReplaceImages(ctx, OwnerMovie, "m2", ImagePoster, []Image{{FilePath: "other.jpg"}}); err != nil {
		t.Fatal(err)
	}
	imgs, err := s.ListImages(ctx, OwnerMovie, "m1")
	if err != nil || len(imgs) != 3 {
		t.Fatalf("images = %+v, %v", imgs, err)
	}
	for _, img := range imgs {
		if img.OwnerKind != OwnerMovie || img.OwnerID != "m1" || img.ID == "" || img.ID == "fixed" || img.CreatedAt.IsZero() {
			t.Errorf("bad image %+v", img)
		}
	}
	if imgs[0].Kind != ImageBackdrop || imgs[1].Kind != ImagePoster || imgs[2].Kind != ImagePoster {
		t.Errorf("order = %v %v %v", imgs[0].Kind, imgs[1].Kind, imgs[2].Kind)
	}
	if imgs[1].SourceURL != "http://x/p1" || imgs[2].SourceURL != "" {
		t.Errorf("source urls = %q %q", imgs[1].SourceURL, imgs[2].SourceURL)
	}

	if err := s.ReplaceImages(ctx, OwnerMovie, "m1", ImagePoster, []Image{{FilePath: "new.jpg"}}); err != nil {
		t.Fatal(err)
	}
	imgs, _ = s.ListImages(ctx, OwnerMovie, "m1")
	if len(imgs) != 2 || imgs[0].FilePath != "b1.jpg" || imgs[1].FilePath != "new.jpg" {
		t.Errorf("after replace = %+v", imgs)
	}
	if other, _ := s.ListImages(ctx, OwnerMovie, "m2"); len(other) != 1 {
		t.Errorf("other owner touched: %+v", other)
	}
	if err := s.ReplaceImages(ctx, OwnerMovie, "m1", ImagePoster, nil); err != nil {
		t.Fatal(err)
	}
	if imgs, _ = s.ListImages(ctx, OwnerMovie, "m1"); len(imgs) != 1 || imgs[0].Kind != ImageBackdrop {
		t.Errorf("after clearing posters = %+v", imgs)
	}
}

func TestReplaceImagesAtomic(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	if err := s.ReplaceImages(ctx, OwnerMovie, "m1", ImagePoster, []Image{{FilePath: "old1.jpg"}, {FilePath: "old2.jpg"}}); err != nil {
		t.Fatal(err)
	}
	// Make the second insert fail after the delete and the first insert ran.
	boom := []string{`CREATE TRIGGER images_boom BEFORE INSERT ON images
		WHEN NEW.source_url = 'boom' BEGIN SELECT RAISE(ABORT, 'boom'); END`}
	if db.IsPostgres(s.conn) {
		boom = []string{`CREATE FUNCTION images_boom_fn() RETURNS trigger LANGUAGE plpgsql AS $$
			BEGIN RAISE EXCEPTION 'boom'; END $$`,
			`CREATE TRIGGER images_boom BEFORE INSERT ON images
			FOR EACH ROW WHEN (NEW.source_url = 'boom') EXECUTE FUNCTION images_boom_fn()`}
	}
	for _, stmt := range boom {
		if _, err := s.conn.ExecContext(ctx, stmt); err != nil {
			t.Fatal(err)
		}
	}
	err := s.ReplaceImages(ctx, OwnerMovie, "m1", ImagePoster, []Image{
		{FilePath: "new1.jpg"}, {FilePath: "new2.jpg", SourceURL: "boom"},
	})
	if err == nil {
		t.Fatal("expected failure")
	}
	imgs, _ := s.ListImages(ctx, OwnerMovie, "m1")
	if len(imgs) != 2 || imgs[0].FilePath == "new1.jpg" || imgs[1].FilePath == "new1.jpg" {
		t.Errorf("not rolled back: %+v", imgs)
	}
	for _, img := range imgs {
		if img.FilePath != "old1.jpg" && img.FilePath != "old2.jpg" {
			t.Errorf("unexpected image %+v", img)
		}
	}
}

func TestListMovies(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	other := Library{Name: "Other", Kind: KindMovies, RootPath: "/o"}
	if err := s.CreateLibrary(ctx, &other); err != nil {
		t.Fatal(err)
	}
	if got, err := s.ListMovies(ctx, lib.ID); err != nil || len(got) != 0 {
		t.Fatalf("empty = %v, %v", got, err)
	}
	var ids []string
	for _, title := range []string{"b", "c", "a"} {
		ids = append(ids, mustMovie(t, s, lib, title, 0).ID)
	}
	twin := Movie{ID: "zzz", LibraryID: lib.ID, Title: "B2", SortTitle: "b"}
	if err := s.CreateMovie(ctx, &twin); err != nil {
		t.Fatal(err)
	}
	mustMovie(t, s, other, "x", 0)
	got, err := s.ListMovies(ctx, lib.ID)
	if err != nil || len(got) != 4 {
		t.Fatalf("ListMovies = %d, %v", len(got), err)
	}
	if got[0].SortTitle != "a" || got[1].SortTitle != "b" || got[2].SortTitle != "b" || got[3].SortTitle != "c" {
		t.Errorf("sort order wrong: %v", got)
	}
	if got[1].ID > got[2].ID {
		t.Errorf("ties not ordered by id: %q %q", got[1].ID, got[2].ID)
	}
	_ = ids
}
