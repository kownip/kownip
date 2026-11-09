package app

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/kownip/moss/internal/catalog/libraries"
	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/catalog/scan"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/secrets"
	"github.com/kownip/moss/internal/platform/tasks"
)

// A library with an active scan or metadata job is busy, whatever state the
// job is in, and is free again once the job ends. The check reads the
// scheduler's store.
func TestBusyReadsTheScheduler(t *testing.T) {
	ctx := context.Background()
	e := newEnv(t, secrets.Secret{})
	lib := e.addMovieFile("Dune (2021).mkv")
	store := e.app.Tasks.Store()

	if e.app.Busy(lib.ID) {
		t.Fatal("a library with no jobs is busy")
	}
	// Jobs holding an unregistered task stay queued, so nothing runs behind the test's back.
	for _, kind := range []string{scan.JobKind, metadata.JobKind} {
		job, _, err := store.InsertJob(ctx, tasks.NewJob{Kind: kind, Key: lib.ID, Priority: tasks.PriorityNormal}, holdTask)
		if err != nil {
			t.Fatal(err)
		}
		if !e.app.Busy(lib.ID) {
			t.Errorf("an active %s job does not make the library busy", kind)
		}
		if err := e.app.Tasks.PauseJob(ctx, job.ID); err != nil {
			t.Fatal(err)
		}
		if !e.app.Busy(lib.ID) {
			t.Errorf("a paused %s job does not make the library busy", kind)
		}
		if err := e.app.Tasks.CancelJob(ctx, job.ID); err != nil {
			t.Fatal(err)
		}
		if e.app.Busy(lib.ID) {
			t.Errorf("a canceled %s job still makes the library busy", kind)
		}
	}
	if e.app.Busy("another-library") {
		t.Error("jobs of one library make another busy")
	}
}

// Deleting a library with an active scan is refused with library_busy; once the
// scan is gone the delete goes through. App is the handler's Busy.
func TestLibraryDeleteRefusedWhileScanActive(t *testing.T) {
	ctx := context.Background()
	e := newEnv(t, secrets.Secret{})
	lib := e.addMovieFile("Dune (2021).mkv")
	mux := api.NewMux()
	libraries.New(e.app.Store, e.app.Logger).WithDelete(e.app, e.app.Engine, e.app.Config.DataDir).Routes(mux)
	del := func() *httptest.ResponseRecorder {
		rec := httptest.NewRecorder()
		mux.ServeHTTP(rec, httptest.NewRequest(http.MethodDelete, "/api/v1/libraries/"+lib.ID, nil))
		return rec
	}

	job, _, err := e.app.Tasks.Store().InsertJob(ctx, tasks.NewJob{Kind: scan.JobKind, Key: lib.ID, Priority: tasks.PriorityRequested}, holdTask)
	if err != nil {
		t.Fatal(err)
	}
	rec := del()
	var body struct {
		Error struct{ Code string }
	}
	_ = json.Unmarshal(rec.Body.Bytes(), &body)
	if rec.Code != http.StatusConflict || body.Error.Code != "library_busy" {
		t.Fatalf("delete during a scan: %d %s, want 409 library_busy", rec.Code, rec.Body)
	}
	if _, err := e.app.Store.GetLibrary(ctx, lib.ID); err != nil {
		t.Errorf("library deleted while busy: %v", err)
	}

	if err := e.app.Tasks.CancelJob(ctx, job.ID); err != nil {
		t.Fatal(err)
	}
	if rec := del(); rec.Code != http.StatusNoContent {
		t.Errorf("delete after the scan ended: %d %s, want 204", rec.Code, rec.Body)
	}
}

// holdTask is never indexed (no kind runs it), so a job holding it stays active.
var holdTask = tasks.NewTask{Kind: "test.hold", Key: "x", Payload: json.RawMessage(`{}`)}
