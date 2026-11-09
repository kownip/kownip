package catalog

import (
	"context"
	"errors"
	"testing"
	"time"
)

func TestUpdateLibrary(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	lib.ScanIntervalS = 3600
	if _, err := s.UpdateLibrary(ctx, lib.ID, LibraryPatch{ScanIntervalS: &lib.ScanIntervalS}); err != nil {
		t.Fatal(err)
	}

	name := " Cinema "
	got, err := s.UpdateLibrary(ctx, lib.ID, LibraryPatch{Name: &name})
	if err != nil {
		t.Fatal(err)
	}
	if got.Name != name || got.ScanIntervalS != 3600 || got.RootPath != lib.RootPath || got.Kind != lib.Kind {
		t.Errorf("name update = %+v", got)
	}

	interval := 60
	got, err = s.UpdateLibrary(ctx, lib.ID, LibraryPatch{ScanIntervalS: &interval})
	if err != nil {
		t.Fatal(err)
	}
	if got.Name != name || got.ScanIntervalS != 60 {
		t.Errorf("interval update = %+v", got)
	}

	name = "Films"
	interval = 0
	got, err = s.UpdateLibrary(ctx, lib.ID, LibraryPatch{Name: &name, ScanIntervalS: &interval})
	if err != nil {
		t.Fatal(err)
	}
	if got.Name != "Films" || got.ScanIntervalS != 0 {
		t.Errorf("both update = %+v", got)
	}

	got, err = s.UpdateLibrary(ctx, lib.ID, LibraryPatch{})
	if err != nil || got.Name != "Films" || got.ScanIntervalS != 0 {
		t.Errorf("empty patch = %+v, %v", got, err)
	}

	if _, err := s.UpdateLibrary(ctx, "nope", LibraryPatch{Name: &name}); !errors.Is(err, ErrNotFound) {
		t.Errorf("unknown library err = %v, want ErrNotFound", err)
	}

	stored, err := s.GetLibrary(ctx, lib.ID)
	if err != nil || stored.Name != "Films" || stored.ScanIntervalS != 0 {
		t.Errorf("stored library = %+v, %v", stored, err)
	}
}

func TestAutomaticLookupSwitch(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	lib := mustLibrary(t, s)
	got, err := s.GetLibrary(ctx, lib.ID)
	if err != nil || !got.AutoMetadata {
		t.Fatalf("new library: AutoMetadata = %v, %v; want on", got.AutoMetadata, err)
	}
	off := false
	got, err = s.UpdateLibrary(ctx, lib.ID, LibraryPatch{AutoMetadata: &off})
	if err != nil || got.AutoMetadata {
		t.Fatalf("after switching off: %v, %v", got.AutoMetadata, err)
	}
	name := "Renamed"
	got, err = s.UpdateLibrary(ctx, lib.ID, LibraryPatch{Name: &name})
	if err != nil || got.AutoMetadata {
		t.Fatalf("a rename changed the switch: %v, %v", got.AutoMetadata, err)
	}
	all, err := s.ListLibraries(ctx)
	if err != nil || len(all) != 1 || all[0].AutoMetadata {
		t.Errorf("ListLibraries = %+v, %v", all, err)
	}
	on := true
	if got, err = s.UpdateLibrary(ctx, lib.ID, LibraryPatch{AutoMetadata: &on}); err != nil || !got.AutoMetadata {
		t.Errorf("after switching on: %v, %v", got.AutoMetadata, err)
	}
}

func TestProviderSyncRoundTrip(t *testing.T) {
	ctx := context.Background()
	s := newTestStore(t)
	if _, ok, err := s.ProviderSyncAt(ctx, "tmdb", "changes"); err != nil || ok {
		t.Fatalf("before any run: ok = %v, %v", ok, err)
	}
	at := time.UnixMilli(1_700_000_000_123)
	if err := s.SetProviderSyncAt(ctx, "tmdb", "changes", at); err != nil {
		t.Fatal(err)
	}
	later := at.Add(time.Hour)
	if err := s.SetProviderSyncAt(ctx, "tmdb", "changes", later); err != nil {
		t.Fatal(err)
	}
	got, ok, err := s.ProviderSyncAt(ctx, "tmdb", "changes")
	if err != nil || !ok || !got.Equal(later) {
		t.Errorf("got %v, %v, %v; want %v", got, ok, err, later)
	}
	if _, ok, _ := s.ProviderSyncAt(ctx, "tvdb", "changes"); ok {
		t.Error("another provider shares the row")
	}
}
