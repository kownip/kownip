package search_test

import (
	"context"
	"database/sql"
	"fmt"
	"math/rand/v2"
	"os"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog/search"
	"github.com/kownip/moss/internal/platform/db"
	"github.com/kownip/moss/internal/platform/db/dbtest"
)

// The latency target (decision Q22) is p95 under 50 ms for a 2-3 character
// query at 10k titles plus 100k episodes. TestSearchLatency checks it when
// MOSS_SEARCH_LATENCY=1, since seeding takes a while; BenchmarkSearch reports
// the per-query time on the same corpus.

const (
	benchMovies   = 10_000
	benchSeries   = 2_000
	benchEpisodes = 50 // per series: 100k in total
)

var benchWords = strings.Fields(`the a of and night day star war love man woman king queen dark light
	last first great little big lost found return rise fall city river mountain sea island house home
	road blood fire ice storm shadow ghost dream secret story time life death world space planet moon
	sun winter summer spring autumn red blue black white green gold silver iron stone glass heart soul
	mind eye hand game hunt run escape chase battle legend myth hero villain spy agent doctor captain
	brother sister father mother son daughter friend stranger family school murder mystery wild garden`)

func benchTitle(r *rand.Rand, n int) string {
	w := make([]string, n)
	for i := range w {
		w[i] = benchWords[r.IntN(len(benchWords))]
	}
	t := strings.Join(w, " ")
	return strings.ToUpper(t[:1]) + t[1:]
}

// seedCorpus fills an empty catalog with the benchmark corpus through plain
// inserts, then builds the index with Rebuild.
func seedCorpus(tb testing.TB, database *sql.DB) *search.Index {
	tb.Helper()
	ctx := context.Background()
	r := rand.New(rand.NewPCG(1, 2))
	tx, err := database.BeginTx(ctx, nil)
	if err != nil {
		tb.Fatal(err)
	}
	defer tx.Rollback()
	exec := func(query string, args ...any) {
		if _, err := tx.ExecContext(ctx, db.Rebind(database, query), args...); err != nil {
			tb.Fatalf("%s: %v", query, err)
		}
	}
	id := 0
	next := func() string { id++; return fmt.Sprintf("00000000-0000-4000-8000-%012d", id) }

	movies, shows := next(), next()
	exec(`INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES (?, 'Films', 'movies', '/m', 1)`, movies)
	exec(`INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES (?, 'Shows', 'shows', '/s', 1)`, shows)
	for i := range benchMovies {
		m := next()
		title := benchTitle(r, 1+r.IntN(4))
		exec(`INSERT INTO movies (id, library_id, title, sort_title, year, match_status, overview, added_at, updated_at)
			VALUES (?, ?, ?, ?, ?, 'matched', ?, 1, 1)`, m, movies, title, strings.ToLower(title),
			1950+r.IntN(75), benchTitle(r, 25))
		exec(`INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, added_at)
			VALUES (?, 'movie', ?, ?, ?, 1, 1, 'v1', 1)`, next(), m, movies, fmt.Sprintf("m%d.mkv", i))
	}
	for i := range benchSeries {
		s, season := next(), next()
		title := benchTitle(r, 1+r.IntN(3))
		exec(`INSERT INTO series (id, library_id, title, sort_title, year, match_status, overview, added_at, updated_at)
			VALUES (?, ?, ?, ?, ?, 'matched', ?, 1, 1)`, s, shows, title, strings.ToLower(title),
			1960+r.IntN(65), benchTitle(r, 25))
		exec(`INSERT INTO seasons (id, series_id, number, added_at, updated_at) VALUES (?, ?, 1, 1, 1)`, season, s)
		for n := 1; n <= benchEpisodes; n++ {
			e := next()
			exec(`INSERT INTO episodes (id, season_id, series_id, number, title, overview, match_status, added_at, updated_at)
				VALUES (?, ?, ?, ?, ?, ?, 'matched', 1, 1)`, e, season, s, n, benchTitle(r, 1+r.IntN(4)), benchTitle(r, 20))
			exec(`INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, added_at)
				VALUES (?, 'episode', ?, ?, ?, 1, 1, 'v1', 1)`, next(), e, shows, fmt.Sprintf("s%d/e%d.mkv", i, n))
		}
	}
	if err := tx.Commit(); err != nil {
		tb.Fatal(err)
	}
	t0 := time.Now()
	idx := search.New(database)
	if _, err := idx.EnsureSchema(ctx); err != nil {
		tb.Fatal(err)
	}
	tb.Logf("index built in %s", time.Since(t0).Round(time.Millisecond))
	return idx
}

// benchQueries are 2-3 character type-ahead prefixes, common and rare.
var benchQueries = []string{"th", "the", "da", "dar", "st", "sta", "lo", "los", "wi", "win", "bl", "blo",
	"mo", "moo", "gh", "gho", "ki", "kin", "se", "sec", "ri", "riv", "my", "mys", "a", "ma"}

func TestSearchLatency(t *testing.T) {
	if os.Getenv("MOSS_SEARCH_LATENCY") == "" {
		t.Skip("set MOSS_SEARCH_LATENCY=1 to seed 110k titles and check p95 latency")
	}
	database := dbtest.Open(t)
	start := time.Now()
	idx := seedCorpus(t, database)
	t.Logf("seeded and indexed %d titles and %d episodes in %s",
		benchMovies+benchSeries, benchSeries*benchEpisodes, time.Since(start).Round(time.Millisecond))

	ctx := context.Background()
	var took []time.Duration
	for round := 0; round < 5; round++ {
		for _, q := range benchQueries {
			if len([]rune(q)) < 2 {
				continue
			}
			t0 := time.Now()
			page, err := idx.Search(ctx, search.Query{Text: q, Limit: 20, Scope: search.Scope{All: true}})
			if err != nil {
				t.Fatal(err)
			}
			took = append(took, time.Since(t0))
			if len(page.Hits) == 0 {
				t.Fatalf("query %q found nothing", q)
			}
		}
	}
	slices.Sort(took)
	p50, p95, worst := took[len(took)/2], took[len(took)*95/100], took[len(took)-1]
	t.Logf("%d queries: p50 %s, p95 %s, max %s", len(took), p50, p95, worst)
	if p95 > 50*time.Millisecond {
		t.Errorf("p95 = %s, want under 50ms", p95)
	}
}

func BenchmarkSearch(b *testing.B) {
	database := dbtest.Open(b)
	idx := seedCorpus(b, database)
	ctx := context.Background()
	b.ResetTimer()
	for i := 0; b.Loop(); i++ {
		q := benchQueries[i%len(benchQueries)]
		if _, err := idx.Search(ctx, search.Query{Text: q, Limit: 20, Scope: search.Scope{All: true}}); err != nil {
			b.Fatal(err)
		}
	}
}
