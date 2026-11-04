package access

import (
	"context"
	"testing"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/db/dbtest"
)

// TestSetLibraryAccessMovesTheLibraryStamp checks the stamp that title caches
// revalidate against: a change of who may see a library moves its updated_at.
func TestSetLibraryAccessMovesTheLibraryStamp(t *testing.T) {
	ctx := context.Background()
	database := dbtest.Open(t)
	cat := catalog.NewStore(database)
	lib := catalog.Library{Name: "Films", Kind: catalog.KindMovies, RootPath: "/films"}
	if err := cat.CreateLibrary(ctx, &lib); err != nil {
		t.Fatal(err)
	}
	stamp := func() int64 {
		t.Helper()
		stamps, err := cat.LibraryStamps(ctx, false, []string{lib.ID})
		if err != nil || len(stamps) != 1 {
			t.Fatalf("stamps = %v, %v", stamps, err)
		}
		return stamps[0].UpdatedAt
	}

	before := stamp()
	if err := NewStore(database).SetLibraryAccess(ctx, lib.ID, nil, nil); err != nil {
		t.Fatal(err)
	}
	if after := stamp(); after <= before {
		t.Fatalf("stamp after an access change = %d, want past %d", after, before)
	}
}
