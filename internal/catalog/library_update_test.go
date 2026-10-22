package catalog

import (
	"context"
	"errors"
	"testing"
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
