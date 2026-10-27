package catalog_test

import (
	"context"
	"testing"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/platform/db/dbtest"
)

var _ metadata.Store = (*catalog.Store)(nil)

// TestLibraryCountsContract runs the item-counting query on whichever driver
// dbtest selects, so the Postgres contract suite exercises its SQL too.
func TestLibraryCountsContract(t *testing.T) {
	s := catalog.NewStore(dbtest.Open(t))

	got, err := s.LibraryCounts(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if got == nil {
		t.Fatal("got a nil slice, want empty non-nil")
	}
	if len(got) != 0 {
		t.Fatalf("got %d rows, want 0: %+v", len(got), got)
	}
}
