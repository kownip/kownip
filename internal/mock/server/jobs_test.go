package server_test

import (
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/mock/server"
)

// newJobServer builds a mock whose fake jobs run fast enough for tests.
func newJobServer(t *testing.T, speed float64, items int) (*server.Server, *fixtures.State) {
	t.Helper()
	state := fixtures.Generate(fixtures.Config{Seed: 11, Libraries: 4, ItemsPerLibrary: items, Speed: 1})
	srv := server.New(state, nil)
	srv.SetSpeed(speed)
	t.Cleanup(srv.Close)
	return srv, state
}

func startJob(t *testing.T, srv http.Handler, path string) map[string]any {
	t.Helper()
	rec, job := do(t, srv, "POST", path, "")
	if rec.Code != http.StatusAccepted {
		t.Fatalf("POST %s = %d: %s", path, rec.Code, rec.Body.String())
	}
	return job
}

func jobSnapshot(t *testing.T, srv http.Handler, id string) map[string]any {
	t.Helper()
	rec, job := do(t, srv, "GET", "/api/v1/jobs/"+id, "")
	if rec.Code != http.StatusOK {
		t.Fatalf("GET job %s = %d: %s", id, rec.Code, rec.Body.String())
	}
	return job
}

// waitJobState polls until the job reaches want or the deadline passes.
func waitJobState(t *testing.T, srv http.Handler, id, want string) map[string]any {
	t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for {
		job := jobSnapshot(t, srv, id)
		if job["state"] == want {
			return job
		}
		if time.Now().After(deadline) {
			t.Fatalf("job %s stayed %v, want %s", id, job["state"], want)
		}
		time.Sleep(2 * time.Millisecond)
	}
}

// waitProgress polls until progress satisfies ok or the deadline passes.
func waitProgress(t *testing.T, srv http.Handler, id string, ok func(progress map[string]any) bool) map[string]any {
	t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for {
		job := jobSnapshot(t, srv, id)
		if progress, _ := job["progress"].(map[string]any); progress != nil && ok(progress) {
			return job
		}
		if time.Now().After(deadline) {
			t.Fatalf("job %s never reached the wanted progress: %v", id, job["progress"])
		}
		time.Sleep(2 * time.Millisecond)
	}
}

func number(m map[string]any, key string) int {
	switch v := m[key].(type) {
	case float64:
		return int(v)
	case int:
		return v
	default:
		return 0
	}
}

// moviesLibrary returns a generated movies library and its id.
func moviesLibrary(t *testing.T, state *fixtures.State) fixtures.Library {
	t.Helper()
	for _, lib := range state.Libraries {
		if lib.Kind == "movies" {
			return lib
		}
	}
	t.Fatal("fixtures generated no movies library")
	return fixtures.Library{}
}

func TestScanPhasesAdvanceMonotonically(t *testing.T) {
	srv, state := newJobServer(t, 200, 6)
	lib := moviesLibrary(t, state)
	job := startJob(t, srv, "/api/v1/libraries/"+lib.ID+"/scan")
	id := job["id"].(string)

	order := map[string]int{"walking": 0, "indexing": 1, "probing": 2, "cleaning": 3}
	lastPhase := -1
	lastDone := map[string]int{}
	seen := map[string]bool{}
	deadline := time.Now().Add(10 * time.Second)
	for time.Now().Before(deadline) {
		cur := jobSnapshot(t, srv, id)
		progress, _ := cur["progress"].(map[string]any)
		if progress == nil {
			continue
		}
		phase := progress["phase"].(string)
		rank, ok := order[phase]
		if !ok {
			t.Fatalf("unknown phase %q", phase)
		}
		if rank < lastPhase {
			t.Fatalf("phase went backwards: %v after rank %d", phase, lastPhase)
		}
		lastPhase = rank
		seen[phase] = true
		done := number(progress, "phase_done")
		if done < lastDone[phase] {
			t.Fatalf("%s phase_done went backwards: %d after %d", phase, done, lastDone[phase])
		}
		lastDone[phase] = done
		if total, has := progress["phase_total"]; has && done > int(total.(float64)) {
			t.Fatalf("%s phase_done %d exceeds phase_total %v", phase, done, total)
		}
		if cur["state"] != "running" && cur["state"] != "queued" {
			break
		}
		time.Sleep(time.Millisecond)
	}

	final := waitJobState(t, srv, id, "completed")
	for phase := range order {
		if !seen[phase] {
			t.Errorf("never observed phase %q", phase)
		}
	}
	result := final["result"].(map[string]any)
	if number(result, "found") != 6 || len(result["failed"].([]any)) != 0 {
		t.Fatalf("result = %v", result)
	}
	if number(result, "failed_total") != 0 || result["outcome"] != "ok" {
		t.Fatalf("result = %v", result)
	}
}

func TestJobCancelTakesEffectMidRun(t *testing.T) {
	srv, state := newJobServer(t, 20, 6)
	lib := moviesLibrary(t, state)
	job := startJob(t, srv, "/api/v1/libraries/"+lib.ID+"/scan")
	id := job["id"].(string)

	waitProgress(t, srv, id, func(p map[string]any) bool { return number(p, "found") > 0 })
	rec, _ := do(t, srv, "POST", "/api/v1/jobs/"+id+"/cancel", "")
	if rec.Code != http.StatusAccepted {
		t.Fatalf("cancel = %d: %s", rec.Code, rec.Body.String())
	}
	final := waitJobState(t, srv, id, "canceled")
	if _, ok := final["finished_at"]; !ok {
		t.Fatalf("canceled job has no finished_at: %v", final)
	}
}

func TestJobPauseAndResume(t *testing.T) {
	srv, state := newJobServer(t, 20, 6)
	lib := moviesLibrary(t, state)
	job := startJob(t, srv, "/api/v1/libraries/"+lib.ID+"/metadata/refresh")
	id := job["id"].(string)

	waitProgress(t, srv, id, func(p map[string]any) bool { return number(p, "done") > 0 })
	rec, _ := do(t, srv, "POST", "/api/v1/jobs/"+id+"/pause", "")
	if rec.Code != http.StatusAccepted {
		t.Fatalf("pause = %d: %s", rec.Code, rec.Body.String())
	}
	paused := waitJobState(t, srv, id, "paused")
	if _, ok := paused["finished_at"]; ok {
		t.Fatalf("paused job has finished_at: %v", paused)
	}
	time.Sleep(30 * time.Millisecond)
	if got := jobSnapshot(t, srv, id)["state"]; got != "paused" {
		t.Fatalf("job left paused on its own: %v", got)
	}

	rec, _ = do(t, srv, "POST", "/api/v1/jobs/"+id+"/resume", "")
	if rec.Code != http.StatusAccepted {
		t.Fatalf("resume = %d: %s", rec.Code, rec.Body.String())
	}
	final := waitJobState(t, srv, id, "completed")
	result := final["result"].(map[string]any)
	if number(result, "matched") != 6 || number(result, "failed") != 0 {
		t.Fatalf("result after resume = %v", result)
	}
}

func TestScriptedFailureShapes(t *testing.T) {
	tests := []struct {
		name        string
		kind        string
		items       int
		script      server.Script
		wantOutcome string
		wantFailed  int // failed_total for scans, failed for metadata
		wantKept    int // entries in the capped failed list; zero means all
		wantErrors  int
	}{
		{
			name: "scan partial", kind: "scan", items: 6,
			script:      server.Script{Outcome: server.OutcomePartial},
			wantOutcome: "partial", wantFailed: 3, wantKept: 3,
		},
		{
			name: "scan all failed capped", kind: "scan", items: 250,
			script:      server.Script{Outcome: server.OutcomeAllFailed},
			wantOutcome: "all_failed", wantFailed: 250, wantKept: 100,
		},
		{
			name: "scan every other item fails", kind: "scan", items: 6,
			script:      server.Script{FailEvery: 2},
			wantOutcome: "ok", wantFailed: 3, wantKept: 3,
		},
		{
			name: "metadata partial", kind: "metadata", items: 6,
			script:      server.Script{Outcome: server.OutcomePartial},
			wantOutcome: "partial", wantFailed: 3, wantErrors: 3,
		},
		{
			name: "metadata all failed capped", kind: "metadata", items: 250,
			script:      server.Script{Outcome: server.OutcomeAllFailed},
			wantOutcome: "all_failed", wantFailed: 250, wantErrors: 100,
		},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			srv, state := newJobServer(t, 20000, tt.items)
			srv.SetJobScript(tt.kind, tt.script)
			lib := moviesLibrary(t, state)
			path := "/api/v1/libraries/" + lib.ID + "/scan"
			if tt.kind == "metadata" {
				path = "/api/v1/libraries/" + lib.ID + "/metadata/refresh"
			}
			job := startJob(t, srv, path)
			final := waitJobState(t, srv, job["id"].(string), "completed")
			result := final["result"].(map[string]any)
			if tt.kind == "metadata" {
				if got := number(result, "failed"); got != tt.wantFailed {
					t.Errorf("failed = %d, want %d (%v)", got, tt.wantFailed, result)
				}
				if got := len(result["errors"].([]any)); got != tt.wantErrors {
					t.Errorf("errors = %d, want %d (%v)", got, tt.wantErrors, result)
				}
				if got := number(result, "errors_total"); got != tt.wantFailed {
					t.Errorf("errors_total = %d, want %d", got, tt.wantFailed)
				}
				return
			}
			if result["outcome"] != tt.wantOutcome {
				t.Errorf("outcome = %v, want %s", result["outcome"], tt.wantOutcome)
			}
			if got := number(result, "failed_total"); got != tt.wantFailed {
				t.Errorf("failed_total = %d, want %d", got, tt.wantFailed)
			}
			if got := len(result["failed"].([]any)); got != tt.wantKept {
				t.Errorf("failed entries = %d, want %d", got, tt.wantKept)
			}
		})
	}
}

func TestJobLogsStreamEndsWithEndEvent(t *testing.T) {
	srv, state := newJobServer(t, 5000, 6)
	lib := moviesLibrary(t, state)
	job := startJob(t, srv, "/api/v1/libraries/"+lib.ID+"/scan")
	id := job["id"].(string)
	waitJobState(t, srv, id, "completed")

	httpSrv := httptest.NewServer(srv)
	defer httpSrv.Close()
	req, err := http.NewRequest(http.MethodGet, httpSrv.URL+"/api/v1/jobs/"+id+"/logs", nil)
	if err != nil {
		t.Fatal(err)
	}
	req.Header.Set("Accept", "text/event-stream")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(resp.Body)
	if err != nil {
		t.Fatal(err)
	}
	stream := string(body)
	if !strings.Contains(stream, "event: log") {
		t.Errorf("stream has no log event:\n%s", stream)
	}
	if !strings.Contains(stream, "event: end") || !strings.Contains(stream, `"state":"completed"`) {
		t.Errorf("stream does not end with a completed end event:\n%s", stream)
	}
}

func TestJobLogsReportDroppedAfterRingWrap(t *testing.T) {
	srv, state := newJobServer(t, 5000, 30)
	srv.SetJobLogEntries(5)
	lib := moviesLibrary(t, state)
	job := startJob(t, srv, "/api/v1/libraries/"+lib.ID+"/scan")
	waitJobState(t, srv, job["id"].(string), "completed")

	rec, logs := do(t, srv, "GET", "/api/v1/jobs/"+job["id"].(string)+"/logs?limit=1", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("logs = %d: %s", rec.Code, rec.Body.String())
	}
	if number(logs, "dropped") == 0 {
		t.Fatalf("dropped = %v, want > 0", logs["dropped"])
	}
}

func TestThirdScanWaitsQueued(t *testing.T) {
	srv, state := newJobServer(t, 100, 6)
	ids := make([]string, 0, 3)
	for i := 0; i < 3; i++ {
		job := startJob(t, srv, "/api/v1/libraries/"+state.Libraries[i].ID+"/scan")
		ids = append(ids, job["id"].(string))
	}
	states := make([]string, 0, 3)
	for _, id := range ids {
		states = append(states, jobSnapshot(t, srv, id)["state"].(string))
	}
	if states[2] != "queued" {
		t.Fatalf("third scan state = %v, want queued (%v)", states[2], states)
	}
	for _, id := range ids[:2] {
		if got := jobSnapshot(t, srv, id)["state"]; got != "running" {
			t.Errorf("scan state = %v, want running", got)
		}
	}
	waitJobState(t, srv, ids[2], "completed")
}

func TestSeededJobHistoryStillListed(t *testing.T) {
	srv, state := newJobServer(t, 1, 6)
	rec, body := do(t, srv, "GET", "/api/v1/jobs", "")
	if rec.Code != http.StatusOK {
		t.Fatalf("jobs = %d: %s", rec.Code, rec.Body.String())
	}
	items := body["items"].([]any)
	if len(items) < len(state.Jobs) {
		t.Fatalf("jobs = %d, want at least the %d seeded history entries", len(items), len(state.Jobs))
	}
	found := map[string]bool{}
	for _, raw := range items {
		job := raw.(map[string]any)
		found[job["id"].(string)] = true
	}
	for _, seeded := range state.Jobs {
		if !found[seeded.ID] {
			t.Errorf("seeded job %s missing from list", seeded.ID)
		}
	}
}

func TestAlreadyRunningConflict(t *testing.T) {
	srv, state := newJobServer(t, 20, 6)
	lib := moviesLibrary(t, state)
	path := "/api/v1/libraries/" + lib.ID + "/scan"
	startJob(t, srv, path)
	rec, body := do(t, srv, "POST", path, "")
	if rec.Code != http.StatusConflict {
		t.Fatalf("second scan = %d: %s", rec.Code, rec.Body.String())
	}
	errBody, _ := body["error"].(map[string]any)
	if errBody["code"] != "already_running" {
		t.Fatalf("error = %v", body)
	}
	if _, ok := errBody["details"].(map[string]any)["id"]; !ok {
		t.Errorf("conflict details carry no job: %v", errBody)
	}
}
