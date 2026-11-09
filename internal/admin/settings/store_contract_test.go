package settings_test

import (
	"context"
	"testing"

	"github.com/kownip/moss/internal/admin/settings"
	"github.com/kownip/moss/internal/platform/db/dbtest"
)

// TestStoreContract runs the settings store against whichever driver dbtest
// selects: in-memory SQLite by default, or Postgres when
// MOSS_TEST_POSTGRES_DSN is set.
func TestStoreContract(t *testing.T) {
	ctx := context.Background()
	store := settings.NewStore(dbtest.Open(t))

	all, err := store.All(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if len(all) != 0 {
		t.Fatalf("new store = %v, want empty", all)
	}

	if err := store.Apply(ctx, map[string]string{
		"MOSS_TRANSCODE_MAX_STREAMS": "3",
		"MOSS_LOG_LEVEL":             "debug",
	}, nil); err != nil {
		t.Fatal(err)
	}
	all, err = store.All(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if all["MOSS_TRANSCODE_MAX_STREAMS"] != "3" || all["MOSS_LOG_LEVEL"] != "debug" {
		t.Fatalf("after apply = %v", all)
	}

	// Upsert overwrites, and a removal in the same call lands too.
	if err := store.Apply(ctx, map[string]string{"MOSS_TRANSCODE_MAX_STREAMS": "5"}, []string{"MOSS_LOG_LEVEL"}); err != nil {
		t.Fatal(err)
	}
	all, err = store.All(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if all["MOSS_TRANSCODE_MAX_STREAMS"] != "5" {
		t.Errorf("concurrency = %q, want 5", all["MOSS_TRANSCODE_MAX_STREAMS"])
	}
	if _, ok := all["MOSS_LOG_LEVEL"]; ok {
		t.Errorf("log level still stored: %v", all)
	}
}
