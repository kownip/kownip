package catalog_test

import (
	"context"
	"fmt"
	"path/filepath"
	"testing"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/db"
)

// BenchmarkStampFiles500k measures the cost of the scan stamp (Q21): marking
// 500,000 file rows with a scan id, 500 per statement, as the walk does, on a
// file-backed SQLite database. Run with:
//
//	go test ./internal/catalog -run '^$' -bench StampFiles500k -benchtime 1x
func BenchmarkStampFiles500k(b *testing.B) {
	const rows = 500_000
	ctx := context.Background()
	database, err := db.Open(config.Config{DBDriver: "sqlite", DBDSN: filepath.Join(b.TempDir(), "bench.db")})
	if err != nil {
		b.Fatal(err)
	}
	defer database.Close()
	if err := db.Migrate(ctx, database); err != nil {
		b.Fatal(err)
	}
	store := catalog.NewStore(database)
	lib := catalog.Library{Name: "Big", Kind: catalog.KindMovies, RootPath: "/big"}
	if err := store.CreateLibrary(ctx, &lib); err != nil {
		b.Fatal(err)
	}
	tx, err := database.BeginTx(ctx, nil)
	if err != nil {
		b.Fatal(err)
	}
	stmt, err := tx.PrepareContext(ctx, `INSERT INTO video_files
		(id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, added_at)
		VALUES (?, 'movie', ?, ?, ?, 1, 1, 'v', 1)`)
	if err != nil {
		b.Fatal(err)
	}
	ids := make([]string, rows)
	for i := range ids {
		ids[i] = fmt.Sprintf("file-%07d", i)
		if _, err := stmt.ExecContext(ctx, ids[i], fmt.Sprintf("movie-%07d", i), lib.ID,
			fmt.Sprintf("Movies/Film %07d (2000)/Film %07d (2000).mkv", i, i)); err != nil {
			b.Fatal(err)
		}
	}
	if err := tx.Commit(); err != nil {
		b.Fatal(err)
	}

	b.ResetTimer()
	for n := 0; n < b.N; n++ {
		scanID := fmt.Sprintf("scan-%d", n)
		for start := 0; start < rows; start += 500 {
			if err := store.StampFiles(ctx, ids[start:start+500], scanID); err != nil {
				b.Fatal(err)
			}
		}
		b.StopTimer()
		left, err := store.UnstampedFiles(ctx, lib.ID, scanID)
		if err != nil || len(left) != 0 {
			b.Fatalf("unstamped after a full stamp: %d, %v", len(left), err)
		}
		b.StartTimer()
	}
	b.ReportMetric(float64(b.Elapsed().Microseconds())/rows, "us/row")
}
