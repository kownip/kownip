// Command seedcatalog writes the search benchmark's corpus into a fresh SQLite
// database and builds the search index over it.
//
// It exists for step 9.5 (performance, Go against Rust): both servers run over
// copies of one seeded database, so the catalog is identical and only the
// server differs. The rows are the ones internal/catalog/search's bench_test.go
// seeds (10k movies, 2k series of 50 episodes each = 110k titles), through
// plain inserts, with every file marked probed the way a scan leaves it (an
// unprobed file makes the titles list's playable EXISTS scan every episode of
// every series); the index is built with Index.Rebuild.
//
// It is a benchmark tool, not part of moss.
package main

import (
	"context"
	"database/sql"
	"errors"
	"flag"
	"fmt"
	"math/rand/v2"
	"os"
	"strings"
	"time"

	"github.com/kownip/moss/internal/catalog/search"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/db"
)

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

func main() {
	path := flag.String("db", "", "path of the SQLite database file to create")
	flag.Parse()
	if *path == "" {
		fmt.Fprintln(os.Stderr, "seedcatalog: -db is required")
		os.Exit(2)
	}
	if _, err := os.Stat(*path); err == nil {
		fail("create database", errors.New(*path+" already exists"))
	}
	ctx := context.Background()
	database, err := db.Open(config.Config{DBDriver: "sqlite", DBDSN: *path})
	if err != nil {
		fail("open database", err)
	}
	defer database.Close()
	if err := db.Migrate(ctx, database); err != nil {
		fail("migrate", err)
	}
	start := time.Now()
	seed(ctx, database)
	fmt.Fprintf(os.Stderr, "seeded %d movies, %d series and %d episodes in %s\n",
		benchMovies, benchSeries, benchSeries*benchEpisodes, time.Since(start).Round(time.Millisecond))

	start = time.Now()
	index := search.New(database)
	if _, err := index.EnsureSchema(ctx); err != nil {
		fail("search schema", err)
	}
	if err := index.Rebuild(ctx, nil); err != nil {
		fail("search rebuild", err)
	}
	fmt.Fprintf(os.Stderr, "index built in %s\n", time.Since(start).Round(time.Millisecond))
}

func seed(ctx context.Context, database *sql.DB) {
	r := rand.New(rand.NewPCG(1, 2))
	tx, err := database.BeginTx(ctx, nil)
	if err != nil {
		fail("begin", err)
	}
	defer tx.Rollback()
	exec := func(query string, args ...any) {
		if _, err := tx.ExecContext(ctx, db.Rebind(database, query), args...); err != nil {
			fail(query, err)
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
		exec(`INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, probed_at, added_at)
			VALUES (?, 'movie', ?, ?, ?, 1, 1, 'v1', 1, 1)`, next(), m, movies, fmt.Sprintf("m%d.mkv", i))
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
			exec(`INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, probed_at, added_at)
				VALUES (?, 'episode', ?, ?, ?, 1, 1, 'v1', 1, 1)`, next(), e, shows, fmt.Sprintf("s%d/e%d.mkv", i, n))
		}
	}
	if err := tx.Commit(); err != nil {
		fail("commit", err)
	}
}

func fail(what string, err error) {
	fmt.Fprintf(os.Stderr, "seedcatalog: %s: %v\n", what, err)
	os.Exit(1)
}
