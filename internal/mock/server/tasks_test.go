package server_test

import (
	"bufio"
	"context"
	"net/http"
	"net/http/httptest"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog/metadata/tmdb/tmdbstub"
	"github.com/kownip/moss/internal/mock/server"
)

// quiet waits for the seeded scans of the healthy scenario to finish, so that
// a test's own scans do not join them.
func quiet(t *testing.T, srv http.Handler) {
	t.Helper()
	waitFor(t, "the seeded jobs to finish", func() bool {
		for _, j := range jobItems(t, srv, "?state=queued,running,paused") {
			if j["kind"] == "scan" {
				return false
			}
		}
		return true
	})
}

// fastPace makes the fake work take a few milliseconds.
func fastPace(t *testing.T, srv http.Handler) {
	t.Helper()
	quiet(t, srv)
	rec, _ := do(t, srv, "POST", "/__mock/pace", `{"walk_ms":10,"task_ms":1,"reindex_ms":10}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("pace = %d %s", rec.Code, rec.Body.String())
	}
}

// slowPace makes the fake work last long enough to observe it running.
func slowPace(t *testing.T, srv http.Handler) {
	t.Helper()
	quiet(t, srv)
	rec, _ := do(t, srv, "POST", "/__mock/pace", `{"walk_ms":60000,"task_ms":60000,"reindex_ms":60000}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("pace = %d %s", rec.Code, rec.Body.String())
	}
}

func libAt(t *testing.T, srv http.Handler, i int) string {
	t.Helper()
	_, libs := do(t, srv, "GET", "/api/v1/libraries", "")
	return libs["items"].([]any)[i].(map[string]any)["id"].(string)
}

func jobItems(t *testing.T, srv http.Handler, query string) []map[string]any {
	t.Helper()
	rec, body := do(t, srv, "GET", "/api/v1/jobs"+query, "")
	if rec.Code != http.StatusOK {
		t.Fatalf("list jobs = %d %s", rec.Code, rec.Body.String())
	}
	var out []map[string]any
	for _, raw := range body["items"].([]any) {
		out = append(out, raw.(map[string]any))
	}
	return out
}

func failedTasks(t *testing.T, srv http.Handler, jobID string) []map[string]any {
	t.Helper()
	_, body := do(t, srv, "GET", "/api/v1/jobs/"+jobID+"/tasks?state=failed", "")
	var out []map[string]any
	for _, raw := range body["items"].([]any) {
		out = append(out, raw.(map[string]any))
	}
	return out
}

func jobTasksOf(job map[string]any) map[string]any { return job["tasks"].(map[string]any) }

func lane(t *testing.T, srv http.Handler, name string) map[string]any {
	t.Helper()
	_, q := do(t, srv, "GET", "/api/v1/admin/queue", "")
	for _, raw := range q["lanes"].([]any) {
		if l := raw.(map[string]any); l["name"] == name {
			return l
		}
	}
	t.Fatalf("no lane %q in %v", name, q)
	return nil
}

func TestScanRunsOnTheScheduler(t *testing.T) {
	srv, _ := newServer(t)
	fastPace(t, srv)
	lib := libAt(t, srv, 1)

	rec, job := do(t, srv, "POST", "/api/v1/libraries/"+lib+"/scan", "")
	if rec.Code != http.StatusAccepted || job["promoted"] != false || job["priority"] != "requested" || job["kind"] != "scan" {
		t.Fatalf("start scan = %d %v", rec.Code, job)
	}
	if rec.Header().Get("Location") != "/api/v1/libraries/"+lib+"/scan" {
		t.Errorf("Location = %q", rec.Header().Get("Location"))
	}
	id := job["id"].(string)
	waitJobState(t, srv, id, "completed")

	_, done := do(t, srv, "GET", "/api/v1/jobs/"+id, "")
	result := done["result"].(map[string]any)
	if number(result, "found") != 24 || number(result, "added") != 24 || result["outcome"] != "ok" {
		t.Errorf("scan result = %v", result)
	}
	counts := jobTasksOf(done)
	if number(counts, "total") != 25 || number(counts, "done") != 25 || number(counts, "failed") != 0 {
		t.Errorf("tasks = %v, want the walk and 24 probes done", counts)
	}
	_, latest := do(t, srv, "GET", "/api/v1/libraries/"+lib+"/scan", "")
	if latest["id"] != id {
		t.Errorf("latest scan = %v, want %s", latest["id"], id)
	}
	_, library := do(t, srv, "GET", "/api/v1/libraries/"+lib, "")
	if library["last_scan_at"] == nil {
		t.Error("a finished scan left last_scan_at unset")
	}
	// A rescan finds the files again and probes the ones that changed.
	_, again := do(t, srv, "POST", "/api/v1/libraries/"+lib+"/scan", "")
	waitJobState(t, srv, again["id"].(string), "completed")
	_, redone := do(t, srv, "GET", "/api/v1/jobs/"+again["id"].(string), "")
	if res := redone["result"].(map[string]any); number(res, "added") != 0 || number(res, "updated") == 0 || number(res, "unchanged") == 0 {
		t.Errorf("rescan result = %v", res)
	}
}

func TestStartWhileActiveJoinsAndRaises(t *testing.T) {
	srv, _ := newServer(t)
	slowPace(t, srv)
	lib := libAt(t, srv, 1)

	rec, started := do(t, srv, "POST", "/__mock/jobs", `{"kind":"scan","library_id":"`+lib+`","priority":"background"}`)
	if rec.Code != http.StatusAccepted || started["priority"] != "background" || started["promoted"] != false {
		t.Fatalf("start at background = %d %v", rec.Code, started)
	}
	rec, joined := do(t, srv, "POST", "/api/v1/libraries/"+lib+"/scan", "")
	if rec.Code != http.StatusAccepted || joined["id"] != started["id"] || joined["promoted"] != true || joined["priority"] != "requested" {
		t.Fatalf("start while active = %d %v", rec.Code, joined)
	}
	// A control start at a lower level joins and never lowers the job.
	rec, again := do(t, srv, "POST", "/__mock/jobs", `{"kind":"scan","library_id":"`+lib+`","priority":"idle"}`)
	if rec.Code != http.StatusAccepted || again["id"] != started["id"] || again["priority"] != "requested" {
		t.Fatalf("start lower = %d %v", rec.Code, again)
	}
}

func TestControlJobAtChosenPriority(t *testing.T) {
	srv, _ := newServer(t)
	slowPace(t, srv)
	lib := libAt(t, srv, 1)

	for _, priority := range []string{"idle", "background", "normal", "requested"} {
		kind := map[string]string{"idle": "reindex", "background": "scan", "normal": "metadata", "requested": "scan"}[priority]
		body := `{"kind":"` + kind + `","priority":"` + priority + `"`
		if kind != "reindex" {
			l := lib
			if priority == "requested" {
				l = libAt(t, srv, 2)
			}
			body += `,"library_id":"` + l + `"`
		}
		rec, job := do(t, srv, "POST", "/__mock/jobs", body+"}")
		if rec.Code != http.StatusAccepted || job["priority"] != priority || job["kind"] != map[string]string{"reindex": "reindex", "scan": "scan", "metadata": "metadata"}[kind] {
			t.Fatalf("%s start = %d %v", priority, rec.Code, job)
		}
		if loc := rec.Header().Get("Location"); loc != "/api/v1/jobs/"+job["id"].(string) {
			t.Errorf("Location = %q", loc)
		}
	}
	// The default is normal, and the library defaults to the first one.
	_, def := do(t, srv, "POST", "/__mock/jobs", `{"kind":"scan"}`)
	if def["priority"] != "normal" && def["priority"] != "background" {
		t.Errorf("default priority = %v", def["priority"])
	}
	if len(jobItems(t, srv, "?state=queued,running")) < 4 {
		t.Error("the started jobs are not in the job list")
	}
	// Promote works on them like on real jobs.
	_, idle := do(t, srv, "POST", "/__mock/jobs", `{"kind":"reindex","priority":"idle"}`)
	rec, promoted := do(t, srv, "POST", "/api/v1/jobs/"+idle["id"].(string)+"/promote", `{"priority":"normal"}`)
	if rec.Code != http.StatusOK || promoted["priority"] == "idle" {
		t.Errorf("promote = %d %v", rec.Code, promoted)
	}
}

func TestControlJobRejectsBadRequests(t *testing.T) {
	srv, _ := newServer(t)
	slowPace(t, srv)
	for name, c := range map[string]struct {
		body string
		code int
		err  string
	}{
		"bad priority": {`{"kind":"scan","priority":"urgent"}`, http.StatusBadRequest, "invalid_priority"},
		"bad kind":     {`{"kind":"purge"}`, http.StatusBadRequest, "invalid_kind"},
		"no kind":      {`{}`, http.StatusBadRequest, "invalid_kind"},
		"no library":   {`{"kind":"scan","library_id":"nope"}`, http.StatusNotFound, "not_found"},
	} {
		rec, body := do(t, srv, "POST", "/__mock/jobs", c.body)
		if rec.Code != c.code {
			t.Errorf("%s = %d %s, want %d", name, rec.Code, rec.Body.String(), c.code)
			continue
		}
		if code := body["error"].(map[string]any)["code"]; code != c.err {
			t.Errorf("%s code = %v, want %s", name, code, c.err)
		}
	}
	// A reindex needs no library, so it works on an empty server.
	do(t, srv, "POST", "/__mock/scenario", `{"name":"empty-server"}`)
	if rec, _ := do(t, srv, "POST", "/__mock/jobs", `{"kind":"reindex"}`); rec.Code != http.StatusAccepted {
		t.Errorf("reindex on an empty server = %d", rec.Code)
	}
	if rec, _ := do(t, srv, "POST", "/__mock/jobs", `{"kind":"scan"}`); rec.Code != http.StatusNotFound {
		t.Errorf("scan with no library = %d, want 404", rec.Code)
	}
}

func TestFailControlFailsATaskAndRetryRunsIt(t *testing.T) {
	srv, _ := newServer(t)
	fastPace(t, srv)
	lib := libAt(t, srv, 1)

	rec, body := do(t, srv, "POST", "/__mock/fail", `{"kind":"probe","message":"disk on fire"}`)
	if rec.Code != http.StatusOK || len(body["rules"].([]any)) != 1 {
		t.Fatalf("fail = %d %v", rec.Code, body)
	}
	_, job := do(t, srv, "POST", "/api/v1/libraries/"+lib+"/scan", "")
	id := job["id"].(string)
	waitJobState(t, srv, id, "completed")

	failed := failedTasks(t, srv, id)
	if len(failed) != 1 || failed[0]["last_error"] != "disk on fire" || failed[0]["state"] != "failed" || failed[0]["kind"] != "probe" {
		t.Fatalf("failed tasks = %v", failed)
	}
	_, done := do(t, srv, "GET", "/api/v1/jobs/"+id, "")
	result := done["result"].(map[string]any)
	if number(jobTasksOf(done), "failed") != 1 || number(result, "failed_total") != 1 || result["outcome"] != "partial" {
		t.Errorf("job = %v", done)
	}
	// The rule was spent: the failed file is listed, and a retry succeeds.
	_, files := do(t, srv, "GET", "/api/v1/libraries/"+lib+"/files?state=failed", "")
	if number(files, "total") != 1 {
		t.Fatalf("failed files = %v", files)
	}
	taskID := failed[0]["id"].(string)
	rec, retried := do(t, srv, "POST", "/api/v1/tasks/"+taskID+"/retry", "")
	if rec.Code != http.StatusAccepted {
		t.Fatalf("retry = %d %s", rec.Code, rec.Body.String())
	}
	if retried["priority"] != "requested" {
		t.Errorf("retried task = %v", retried)
	}
	waitFor(t, "the retried file to be probed", func() bool {
		_, f := do(t, srv, "GET", "/api/v1/libraries/"+lib+"/files?state=failed", "")
		return number(f, "total") == 0
	})
}

func TestFailControlByTaskIDAndAttempt(t *testing.T) {
	srv, _ := newServer(t)
	slowPace(t, srv)
	lib := libAt(t, srv, 1)
	_, job := do(t, srv, "POST", "/api/v1/libraries/"+lib+"/scan", "")
	id := job["id"].(string)
	// The walk is the job's only task so far; fail it by id, once, as an
	// attempt that the kind retries.
	var walk map[string]any
	waitFor(t, "the walk to run", func() bool {
		_, q := do(t, srv, "GET", "/api/v1/admin/queue", "")
		running, _ := q["running_tasks"].([]any)
		if len(running) == 0 {
			return false
		}
		walk = running[0].(map[string]any)
		return true
	})
	rec, _ := do(t, srv, "POST", "/__mock/fail", `{"task_id":"`+walk["id"].(string)+`","permanent":false}`)
	if rec.Code != http.StatusOK {
		t.Fatalf("fail = %d", rec.Code)
	}
	// Speed up the already-sleeping walk by canceling the job, then check the
	// rule list and its validation.
	do(t, srv, "POST", "/api/v1/jobs/"+id+"/cancel", "")
	waitJobState(t, srv, id, "canceled")

	for name, body := range map[string]string{
		"bad kind":  `{"kind":"transcode"}`,
		"bad count": `{"kind":"probe","count":-5}`,
	} {
		if rec, _ := do(t, srv, "POST", "/__mock/fail", body); rec.Code != http.StatusBadRequest {
			t.Errorf("%s = %d, want 400", name, rec.Code)
		}
	}
	rec, cleared := do(t, srv, "POST", "/__mock/fail", `{"clear":true}`)
	if rec.Code != http.StatusOK || len(cleared["rules"].([]any)) != 0 {
		t.Errorf("clear = %d %v", rec.Code, cleared)
	}
}

func TestFailedAttemptIsRetriedByTheKind(t *testing.T) {
	srv, _ := newServer(t)
	fastPace(t, srv)
	lib := libAt(t, srv, 1)
	do(t, srv, "POST", "/__mock/fail", `{"kind":"probe","count":2,"permanent":false}`)
	_, job := do(t, srv, "POST", "/api/v1/libraries/"+lib+"/scan", "")
	id := job["id"].(string)
	waitJobState(t, srv, id, "completed")
	_, done := do(t, srv, "GET", "/api/v1/jobs/"+id, "")
	// Two different probes failed one attempt each, then succeeded on the
	// retry after the backoff, so nothing stays failed.
	if c := jobTasksOf(done); number(c, "failed") != 0 || number(c, "done") != number(c, "total") {
		t.Errorf("tasks = %v", c)
	}
}

func TestPaceControl(t *testing.T) {
	srv, _ := newServer(t)
	rec, body := do(t, srv, "POST", "/__mock/pace", `{"task_ms":250}`)
	if rec.Code != http.StatusOK || number(body, "task_ms") != 250 || number(body, "walk_ms") != 1500 {
		t.Fatalf("pace = %d %v", rec.Code, body)
	}
	for name, c := range map[string]string{"empty": `{}`, "negative": `{"walk_ms":-1}`} {
		if rec, _ := do(t, srv, "POST", "/__mock/pace", c); rec.Code != http.StatusBadRequest {
			t.Errorf("%s pace = %d, want 400", name, rec.Code)
		}
	}
}

func TestMetadataRefreshAndTitleRefresh(t *testing.T) {
	srv, _ := newServer(t)
	fastPace(t, srv)
	lib := libAt(t, srv, 1)

	rec, job := do(t, srv, "POST", "/api/v1/libraries/"+lib+"/metadata/refresh", "")
	if rec.Code != http.StatusAccepted || job["kind"] != "metadata" {
		t.Fatalf("metadata refresh = %d %v", rec.Code, job)
	}
	id := job["id"].(string)
	waitJobState(t, srv, id, "completed")
	_, done := do(t, srv, "GET", "/api/v1/jobs/"+id, "")
	res := done["result"].(map[string]any)
	if number(jobTasksOf(done), "total") == 0 || number(res, "matched")+number(res, "unmatched") != number(jobTasksOf(done), "total") {
		t.Errorf("metadata result = %v", done)
	}
	_, latest := do(t, srv, "GET", "/api/v1/libraries/"+lib+"/metadata/refresh", "")
	if latest["id"] != id {
		t.Errorf("latest refresh = %v", latest)
	}

	// A discovery-only record must never refresh an unrelated fixture movie.
	rec, queued := do(t, srv, "POST", "/api/v1/metadata/disc-"+tmdbstub.Default()[0].Kind+"-"+strconv.Itoa(tmdbstub.Default()[0].ID)+"/refresh", "")
	if rec.Code != http.StatusConflict || queued["error"].(map[string]any)["code"] != "not_in_library" {
		t.Fatalf("unlinked discovery refresh = %d %v, want 409 not_in_library", rec.Code, queued)
	}
	if rec, _ := do(t, srv, "POST", "/api/v1/metadata/nope/refresh", ""); rec.Code != http.StatusNotFound {
		t.Errorf("unknown title = %d, want 404", rec.Code)
	}
}

func TestReindexRunsAndReportsProgress(t *testing.T) {
	srv, _ := newServer(t)
	fastPace(t, srv)
	rec, job := do(t, srv, "POST", "/api/v1/admin/search/reindex", "")
	if rec.Code != http.StatusAccepted || job["kind"] != "reindex" || job["key"] != "search" {
		t.Fatalf("reindex = %d %v", rec.Code, job)
	}
	id := job["id"].(string)
	waitJobState(t, srv, id, "completed")
	_, done := do(t, srv, "GET", "/api/v1/jobs/"+id, "")
	progress := done["progress"].(map[string]any)
	if number(progress, "done") == 0 || number(progress, "done") != number(progress, "total") {
		t.Errorf("progress = %v", progress)
	}
}

func TestPauseCancelAndLogsOnTheMock(t *testing.T) {
	srv, _ := newServer(t)
	slowPace(t, srv)
	lib := libAt(t, srv, 1)
	_, job := do(t, srv, "POST", "/api/v1/libraries/"+lib+"/scan", "")
	id := job["id"].(string)
	waitJobState(t, srv, id, "running")

	if rec, _ := do(t, srv, "POST", "/api/v1/jobs/"+id+"/pause", ""); rec.Code != http.StatusAccepted {
		t.Fatalf("pause = %d", rec.Code)
	}
	waitJobState(t, srv, id, "paused")
	if rec, _ := do(t, srv, "POST", "/api/v1/jobs/"+id+"/resume", ""); rec.Code != http.StatusAccepted {
		t.Fatalf("resume = %d", rec.Code)
	}
	if rec, _ := do(t, srv, "POST", "/api/v1/jobs/"+id+"/cancel", ""); rec.Code != http.StatusAccepted {
		t.Fatalf("cancel = %d", rec.Code)
	}
	waitJobState(t, srv, id, "canceled")
	if rec, body := do(t, srv, "POST", "/api/v1/jobs/"+id+"/cancel", ""); rec.Code != http.StatusConflict ||
		body["error"].(map[string]any)["code"] != "not_running" {
		t.Errorf("cancel again = %d %v", rec.Code, body)
	}
	// The stored job log has the walk's first line.
	waitFor(t, "the job log", func() bool {
		_, logs := do(t, srv, "GET", "/api/v1/jobs/"+id+"/logs", "")
		items, _ := logs["items"].([]any)
		return len(items) > 0
	})
}

func TestLiveLogStreamOnTheMock(t *testing.T) {
	srv, _ := newServer(t)
	fastPace(t, srv)
	lib := libAt(t, srv, 1)
	ts := httptest.NewServer(srv)
	defer ts.Close()

	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	req, _ := http.NewRequestWithContext(ctx, http.MethodGet, ts.URL+"/api/v1/admin/queue/logs/stream", nil)
	req.Header.Set("Authorization", "Bearer mock-token")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK || !strings.HasPrefix(resp.Header.Get("Content-Type"), "text/event-stream") {
		t.Fatalf("stream = %d %q", resp.StatusCode, resp.Header.Get("Content-Type"))
	}
	lines := make(chan string, 64)
	go func() {
		sc := bufio.NewScanner(resp.Body)
		for sc.Scan() {
			lines <- sc.Text()
		}
		close(lines)
	}()
	if rec, _ := do(t, srv, "POST", "/api/v1/libraries/"+lib+"/scan", ""); rec.Code != http.StatusAccepted {
		t.Fatalf("start scan = %d", rec.Code)
	}
	want := map[string]bool{"scan: walk started": false, "probe: file probed": false, "scan: directory walked": false}
	events := 0
	for {
		select {
		case line, ok := <-lines:
			if !ok {
				t.Fatalf("stream ended; saw %v", want)
			}
			if line == "event: log" {
				events++
			}
			for msg := range want {
				if strings.Contains(line, msg) {
					want[msg] = true
				}
			}
		case <-ctx.Done():
			t.Fatalf("timed out; saw %v after %d events", want, events)
		}
		all := true
		for _, seen := range want {
			all = all && seen
		}
		if all {
			return // including a debug line, which only the live stream carries
		}
	}
}

func TestScenarioHealthySeedsJobHistory(t *testing.T) {
	srv, _ := newServer(t)
	waitFor(t, "the seeded scans", func() bool {
		return len(jobItems(t, srv, "?state=completed")) == 2 // libraries 1 and 3 of 3
	})
	_, dash := do(t, srv, "GET", "/api/v1/admin/dashboard?jobs=5", "")
	jobs := dash["jobs"].(map[string]any)
	if recent := jobs["recent"].([]any); len(recent) != 2 {
		t.Errorf("dashboard recent jobs = %d, want 2", len(recent))
	}
	if number(jobs, "running") != 0 || number(jobs, "queued") != 0 || number(jobs, "paused") != 0 {
		t.Errorf("dashboard job counts = %v", jobs)
	}
}

func TestScenarioSlowScanKeepsJobsRunning(t *testing.T) {
	srv, _ := newServer(t)
	do(t, srv, "POST", "/__mock/scenario", `{"name":"slow-scan"}`)
	lib := libAt(t, srv, 1)
	_, job := do(t, srv, "POST", "/api/v1/libraries/"+lib+"/scan", "")
	id := job["id"].(string)
	waitJobState(t, srv, id, "running")
	time.Sleep(150 * time.Millisecond)
	_, now := do(t, srv, "GET", "/api/v1/jobs/"+id, "")
	if now["state"] != "running" || number(jobTasksOf(now), "done") != 0 {
		t.Errorf("slow scan = %v, want still on its walk", now)
	}
	_, dash := do(t, srv, "GET", "/api/v1/admin/dashboard", "")
	if number(dash["jobs"].(map[string]any), "running") != 1 {
		t.Errorf("dashboard jobs = %v, want one running", dash["jobs"])
	}
	// POST /__mock/pace overrides the scenario's pace for new work.
	other := libAt(t, srv, 2)
	do(t, srv, "POST", "/api/v1/jobs/"+id+"/cancel", "")
	waitJobState(t, srv, id, "canceled")
	fastPace(t, srv)
	_, quick := do(t, srv, "POST", "/api/v1/libraries/"+other+"/scan", "")
	waitJobState(t, srv, quick["id"].(string), "completed")
}

func TestScenarioScanFailsFailsEveryProbe(t *testing.T) {
	srv, _ := newServer(t)
	do(t, srv, "POST", "/__mock/scenario", `{"name":"scan-fails"}`)
	fastPace(t, srv)
	lib := libAt(t, srv, 1)
	_, job := do(t, srv, "POST", "/api/v1/libraries/"+lib+"/scan", "")
	id := job["id"].(string)
	waitJobState(t, srv, id, "completed")

	_, done := do(t, srv, "GET", "/api/v1/jobs/"+id, "")
	result := done["result"].(map[string]any)
	if result["outcome"] != "all_failed" || number(result, "failed_total") != 24 || len(result["failed"].([]any)) != 24 {
		t.Errorf("result = %v", result)
	}
	if c := jobTasksOf(done); number(c, "failed") != 24 || number(c, "done") != 1 {
		t.Errorf("tasks = %v", c)
	}
	_, files := do(t, srv, "GET", "/api/v1/libraries/"+lib+"/files?state=failed", "")
	if number(files, "total") != 24 {
		t.Errorf("failed files = %v", files)
	}
	// The seeded history of the scenario failed too.
	for _, j := range jobItems(t, srv, "?state=completed") {
		if j["kind"] == "scan" && j["id"] != id && jobTasksOf(j)["failed"] == float64(0) {
			t.Errorf("seeded scan did not fail: %v", j)
		}
	}
}

func TestScenarioProviderDownHoldsMetadataBack(t *testing.T) {
	srv, _ := newServer(t)
	do(t, srv, "POST", "/__mock/scenario", `{"name":"metadata-provider-down"}`)
	fastPace(t, srv)
	lib := libAt(t, srv, 1)
	_, job := do(t, srv, "POST", "/api/v1/libraries/"+lib+"/metadata/refresh", "")
	id := job["id"].(string)

	waitFor(t, "the tmdb lane to pause", func() bool { return lane(t, srv, "tmdb")["paused_until"] != nil })
	_, now := do(t, srv, "GET", "/api/v1/jobs/"+id, "")
	if now["state"] == "completed" || number(jobTasksOf(now), "done") != 0 || number(jobTasksOf(now), "failed") != 0 {
		t.Errorf("metadata job = %v, want waiting for the provider", now)
	}
	_, dash := do(t, srv, "GET", "/api/v1/admin/dashboard", "")
	failing := 0
	for _, raw := range dash["metadata_providers"].([]any) {
		if raw.(map[string]any)["last_error"] != nil {
			failing++
		}
	}
	if failing == 0 {
		t.Error("the dashboard shows no failing provider")
	}
	// A scan is not held back: only the metadata kinds use the provider.
	scanLib := libAt(t, srv, 2)
	_, scanJob := do(t, srv, "POST", "/api/v1/libraries/"+scanLib+"/scan", "")
	waitJobState(t, srv, scanJob["id"].(string), "completed")
}

func TestScenarioManyStreamsCapsTheDiskAndQueuesWork(t *testing.T) {
	srv, _ := newServer(t)
	do(t, srv, "POST", "/__mock/scenario", `{"name":"many-streams"}`)

	if got := number(lane(t, srv, "disk"), "capacity"); got != 1 {
		t.Errorf("disk capacity = %d, want 1 while streams read it", got)
	}
	// The backlog: scans at mixed priorities and an index rebuild, waiting on
	// a single disk slot.
	priorities := map[string]bool{}
	for _, j := range jobItems(t, srv, "?state=queued,running") {
		priorities[j["priority"].(string)] = true
	}
	for _, want := range []string{"idle", "background"} {
		if !priorities[want] {
			t.Errorf("no active %s job in the backlog: %v", want, priorities)
		}
	}
	_, q := do(t, srv, "GET", "/api/v1/admin/queue", "")
	if pending := q["pending"].(map[string]any); number(pending, "idle")+number(pending, "background")+number(pending, "normal")+number(pending, "requested") == 0 {
		t.Errorf("queue = %v, want pending tasks", q)
	}
	// A settings change reaches the scheduler: more disk slots, but the
	// governor still caps the lane at 1 while streams play.
	do(t, srv, "PATCH", "/api/v1/admin/config", `{"MOSS_TASK_DISK_SLOTS":6}`)
	if got := number(lane(t, srv, "disk"), "capacity"); got != 1 {
		t.Errorf("disk capacity after the setting = %d, want it capped at 1", got)
	}
}

func TestSettingsChangeLaneSizes(t *testing.T) {
	srv, _ := newServer(t)
	if got := number(lane(t, srv, "disk"), "capacity"); got != 4 {
		t.Fatalf("default disk capacity = %d", got)
	}
	if rec, _ := do(t, srv, "PATCH", "/api/v1/admin/config", `{"MOSS_TASK_DISK_SLOTS":2}`); rec.Code != http.StatusOK {
		t.Fatalf("patch = %d", rec.Code)
	}
	if got := number(lane(t, srv, "disk"), "capacity"); got != 2 {
		t.Errorf("disk capacity = %d, want 2", got)
	}
}

func TestScenarioEmptyAndFirstRunHaveIdleQueues(t *testing.T) {
	for _, name := range []string{"empty-server", "first-run"} {
		t.Run(name, func(t *testing.T) {
			srv, _ := newServer(t)
			do(t, srv, "POST", "/__mock/scenario", `{"name":"`+name+`"}`)
			if name == "first-run" {
				rec, _ := do(t, srv, "POST", "/api/v1/auth/setup", `{"setup_code":"mock-setup","username":"root","display_name":"Root","password":"correct horse battery"}`)
				if rec.Code != http.StatusOK {
					t.Fatalf("setup = %d", rec.Code)
				}
			}
			time.Sleep(100 * time.Millisecond) // a seeded job would be done or running by now
			if jobs := jobItems(t, srv, ""); len(jobs) != 0 {
				t.Errorf("%s has jobs: %v", name, jobs)
			}
			_, q := do(t, srv, "GET", "/api/v1/admin/queue", "")
			if number(q, "running") != 0 {
				t.Errorf("queue = %v, want idle", q)
			}
			_, dash := do(t, srv, "GET", "/api/v1/admin/dashboard", "")
			jobs := dash["jobs"].(map[string]any)
			if recent, ok := jobs["recent"].([]any); !ok || len(recent) != 0 {
				t.Errorf("dashboard jobs = %v, want an empty list", jobs)
			}
		})
	}
}

func TestScenarioSwitchDropsTheOldJobs(t *testing.T) {
	srv, _ := newServer(t)
	slowPace(t, srv)
	lib := libAt(t, srv, 1)
	_, job := do(t, srv, "POST", "/api/v1/libraries/"+lib+"/scan", "")
	waitJobState(t, srv, job["id"].(string), "running")

	do(t, srv, "POST", "/__mock/reset", "")
	if rec, _ := do(t, srv, "GET", "/api/v1/jobs/"+job["id"].(string), ""); rec.Code != http.StatusNotFound {
		t.Errorf("old job after reset = %d, want 404", rec.Code)
	}
	// The reset restored the healthy pace and the seeded history.
	waitFor(t, "the history", func() bool { return len(jobItems(t, srv, "?state=completed")) == 2 })
}

func TestDeleteLibraryRefusedWhileBusy(t *testing.T) {
	srv, _ := newServer(t)
	slowPace(t, srv)
	lib := libAt(t, srv, 1)
	_, job := do(t, srv, "POST", "/api/v1/libraries/"+lib+"/scan", "")
	rec, body := do(t, srv, "DELETE", "/api/v1/libraries/"+lib, "")
	if rec.Code != http.StatusConflict || body["error"].(map[string]any)["code"] != "library_busy" {
		t.Fatalf("delete while scanning = %d %v", rec.Code, body)
	}
	do(t, srv, "POST", "/api/v1/jobs/"+job["id"].(string)+"/cancel", "")
	waitJobState(t, srv, job["id"].(string), "canceled")
	if rec, _ := do(t, srv, "DELETE", "/api/v1/libraries/"+lib, ""); rec.Code != http.StatusOK && rec.Code != http.StatusNoContent {
		t.Errorf("delete after cancel = %d", rec.Code)
	}
}

func TestLibraryAutoMetadataSwitch(t *testing.T) {
	srv, _ := newServer(t)
	lib := libAt(t, srv, 1)
	_, got := do(t, srv, "GET", "/api/v1/libraries/"+lib, "")
	if got["auto_metadata"] != true {
		t.Fatalf("auto_metadata = %v, want true by default", got["auto_metadata"])
	}
	rec, patched := do(t, srv, "PATCH", "/api/v1/libraries/"+lib, `{"auto_metadata":false}`)
	if rec.Code != http.StatusOK || patched["auto_metadata"] != false {
		t.Fatalf("patch = %d %v", rec.Code, patched)
	}
}

func TestFirstScanHandsTitlesToMetadata(t *testing.T) {
	srv, _ := newServer(t)
	fastPace(t, srv)
	lib := libAt(t, srv, 1)
	_, job := do(t, srv, "POST", "/api/v1/libraries/"+lib+"/scan", "")
	waitJobState(t, srv, job["id"].(string), "completed")
	waitFor(t, "the metadata job of the hand-off", func() bool {
		rec, meta := do(t, srv, "GET", "/api/v1/libraries/"+lib+"/metadata/refresh", "")
		return rec.Code == http.StatusOK && meta["state"] == "completed"
	})
}

func TestScanWithAutoMetadataOffHandsNothingOver(t *testing.T) {
	srv, _ := newServer(t)
	fastPace(t, srv)
	lib := libAt(t, srv, 1)
	do(t, srv, "PATCH", "/api/v1/libraries/"+lib, `{"auto_metadata":false}`)
	_, job := do(t, srv, "POST", "/api/v1/libraries/"+lib+"/scan", "")
	waitJobState(t, srv, job["id"].(string), "completed")
	time.Sleep(100 * time.Millisecond)
	if rec, _ := do(t, srv, "GET", "/api/v1/libraries/"+lib+"/metadata/refresh", ""); rec.Code != http.StatusNotFound {
		t.Errorf("metadata job after a scan with the switch off = %d, want 404", rec.Code)
	}
}

func TestControlPageListsTheJobControls(t *testing.T) {
	srv, _ := newServer(t)
	rec, _ := do(t, srv, "GET", "/__mock/", "")
	for _, want := range []string{"POST /__mock/jobs", "POST /__mock/fail", "POST /__mock/pace"} {
		if !strings.Contains(rec.Body.String(), want) {
			t.Errorf("control page lacks %q", want)
		}
	}
}

var _ = server.SpecVersion
