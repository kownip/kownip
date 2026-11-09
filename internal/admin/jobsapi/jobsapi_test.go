package jobsapi_test

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/kownip/moss/internal/admin/jobsapi"
	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/catalog/scan"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/db/dbtest"
	"github.com/kownip/moss/internal/platform/identity"
	"github.com/kownip/moss/internal/platform/tasks"
)

type obj = map[string]any

const (
	kindBlock = "t.block" // runs until released, interruptible
	kindFail  = "t.fail"  // fails for good
	kindChat  = "t.chat"  // logs, then finishes
)

type env struct {
	t       *testing.T
	ctx     context.Context
	sched   *tasks.Scheduler
	store   *catalog.Store
	h       *jobsapi.Handler
	mux     http.Handler
	release chan struct{}
	user    string

	mu       sync.Mutex
	scans    int
	titles   map[string][]catalog.TitleLink
	refreshd []metadata.TitleRef
}

// fakeStarters stand in for the scan, metadata and reindex starters: they start
// a job of the real kind over a task that blocks, through the real scheduler.
type fakeStarters struct{ e *env }

func (f fakeStarters) start(kind, key string, p tasks.Priority, by string) (tasks.Job, bool, error) {
	return f.e.sched.StartJob(f.e.ctx, tasks.JobSpec{Kind: kind, Key: key, Priority: p, CreatedBy: by},
		tasks.NewTask{Kind: kindBlock, Key: kind + ":" + key})
}

func (f fakeStarters) Start(ctx context.Context, libraryID, by string) (tasks.Job, bool, error) {
	if _, err := f.e.store.GetLibrary(ctx, libraryID); err != nil {
		return tasks.Job{}, false, err
	}
	return f.start(scan.JobKind, libraryID, tasks.PriorityRequested, by)
}

func (f fakeStarters) StartLibrary(ctx context.Context, libraryID string, p tasks.Priority, by string) (tasks.Job, bool, error) {
	if _, err := f.e.store.GetLibrary(ctx, libraryID); err != nil {
		return tasks.Job{}, false, fmt.Errorf("metadata: get library: %w", err)
	}
	return f.start(metadata.JobKind, libraryID, p, by)
}

func (f fakeStarters) RefreshTitle(_ context.Context, ref metadata.TitleRef) error {
	f.e.mu.Lock()
	defer f.e.mu.Unlock()
	f.e.refreshd = append(f.e.refreshd, ref)
	return nil
}

type reindexer struct{ f fakeStarters }

func (r reindexer) Start(_ context.Context, by string) (tasks.Job, bool, error) {
	return r.f.start("reindex", "search", tasks.PriorityRequested, by)
}

type titles struct{ e *env }

func (t titles) GetTitleMetadata(_ context.Context, id string) (catalog.TitleMetadata, error) {
	t.e.mu.Lock()
	defer t.e.mu.Unlock()
	if _, ok := t.e.titles[id]; !ok {
		return catalog.TitleMetadata{}, catalog.ErrNotFound
	}
	return catalog.TitleMetadata{ID: id}, nil
}

func (t titles) TitleLinks(_ context.Context, id string) ([]catalog.TitleLink, error) {
	t.e.mu.Lock()
	defer t.e.mu.Unlock()
	return t.e.titles[id], nil
}

func newEnv(t *testing.T) *env {
	t.Helper()
	database := dbtest.Open(t)
	e := &env{t: t, ctx: context.Background(), release: make(chan struct{}), user: "admin-1", titles: map[string][]catalog.TitleLink{}}
	e.store = catalog.NewStore(database)
	e.sched = tasks.New(tasks.Options{Store: tasks.NewStore(database), FlushInterval: 10 * time.Millisecond})
	e.sched.Register(tasks.Kind{Name: kindBlock, Preemptible: true, Handle: func(ctx context.Context, _ tasks.Task, _ tasks.Runtime) error {
		select {
		case <-e.release:
			return nil
		case <-ctx.Done():
			return ctx.Err()
		}
	}})
	e.sched.Register(tasks.Kind{Name: kindFail, MaxAttempts: 1, Handle: func(context.Context, tasks.Task, tasks.Runtime) error {
		return tasks.Permanent(errors.New("boom"))
	}})
	e.sched.Register(tasks.Kind{Name: kindChat, Handle: func(_ context.Context, _ tasks.Task, rt tasks.Runtime) error {
		rt.Logger().Info("hello from the task")
		rt.Logger().Debug("only live")
		return nil
	}})
	e.sched.Register(tasks.Kind{Name: scan.KindProbe, MaxAttempts: 1, Handle: func(context.Context, tasks.Task, tasks.Runtime) error {
		return tasks.Permanent(errors.New("cannot read the header"))
	}})

	f := fakeStarters{e}
	e.h = jobsapi.New(e.sched, nil).WithScans(f).WithMetadata(f).WithReindex(reindexer{f}).
		WithTitles(titles{e}).WithLibraries(e.store)
	mux := api.NewMux()
	e.h.Routes(mux)
	e.mux = http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mux.ServeHTTP(w, r.WithContext(identity.WithUser(r.Context(), identity.User{ID: e.user})))
	})

	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() { defer close(done); _ = e.sched.Run(ctx) }()
	t.Cleanup(func() { close(e.release); e.sched.Close(); cancel(); <-done })
	return e
}

func (e *env) call(method, path string, body any) (int, obj, http.Header) {
	e.t.Helper()
	var rd io.Reader
	if body != nil {
		b, _ := json.Marshal(body)
		rd = strings.NewReader(string(b))
	}
	req := httptest.NewRequest(method, path, rd)
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	rec := httptest.NewRecorder()
	e.mux.ServeHTTP(rec, req)
	var out obj
	if rec.Body.Len() > 0 {
		if err := json.Unmarshal(rec.Body.Bytes(), &out); err != nil {
			e.t.Fatalf("%s %s: body %q: %v", method, path, rec.Body.String(), err)
		}
	}
	return rec.Code, out, rec.Header()
}

func (e *env) expect(method, path string, body any, status int) obj {
	e.t.Helper()
	got, out, _ := e.call(method, path, body)
	if got != status {
		e.t.Fatalf("%s %s = %d %v, want %d", method, path, got, out, status)
	}
	return out
}

func code(o obj) string {
	if err, ok := o["error"].(obj); ok {
		s, _ := err["code"].(string)
		return s
	}
	return ""
}

func (e *env) library(name string) catalog.Library {
	e.t.Helper()
	l := catalog.Library{Name: name, Kind: catalog.KindMovies, RootPath: "/media/" + name}
	if err := e.store.CreateLibrary(e.ctx, &l); err != nil {
		e.t.Fatal(err)
	}
	return l
}

func (e *env) waitState(id string, want ...tasks.JobState) tasks.Job {
	e.t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for {
		j, err := e.sched.Store().GetJob(e.ctx, id)
		if err != nil {
			e.t.Fatal(err)
		}
		for _, w := range want {
			if j.State == w {
				return j
			}
		}
		if time.Now().After(deadline) {
			e.t.Fatalf("job %s is %s, want %v", id, j.State, want)
		}
		time.Sleep(5 * time.Millisecond)
	}
}

// startBlocked starts a job whose task blocks and waits until it runs.
func (e *env) startBlocked(kind, key string, p tasks.Priority) tasks.Job {
	e.t.Helper()
	j, _, err := e.sched.StartJob(e.ctx, tasks.JobSpec{Kind: kind, Key: key, Priority: p},
		tasks.NewTask{Kind: kindBlock, Key: kind + ":" + key})
	if err != nil {
		e.t.Fatal(err)
	}
	return j
}

func (e *env) failedJob() tasks.Job {
	e.t.Helper()
	j, _, err := e.sched.StartJob(e.ctx, tasks.JobSpec{Kind: "reindex", Key: "failing", Priority: tasks.PriorityNormal},
		tasks.NewTask{Kind: kindFail, Key: "f1", Payload: json.RawMessage(`{"path":"a/b.mkv"}`)})
	if err != nil {
		e.t.Fatal(err)
	}
	return e.waitState(j.ID, tasks.JobCompleted, tasks.JobFailed)
}

// --- jobs --------------------------------------------------------------------

func TestListJobsReturnsStoredJobsNewestFirstAndFiltersByState(t *testing.T) {
	e := newEnv(t)
	first := e.failedJob()
	second := e.startBlocked("reindex", "second", tasks.PriorityNormal)

	out := e.expect("GET", "/api/v1/jobs", nil, 200)
	items := out["items"].([]any)
	if len(items) != 2 || items[0].(obj)["id"] != second.ID || items[1].(obj)["id"] != first.ID {
		t.Fatalf("items = %v, want second then first", items)
	}
	j := items[0].(obj)
	if j["kind"] != "reindex" || j["priority"] != "normal" || j["tasks"].(obj)["total"] != float64(1) {
		t.Errorf("job = %v", j)
	}

	out = e.expect("GET", "/api/v1/jobs?state=running,queued", nil, 200)
	if items := out["items"].([]any); len(items) != 1 || items[0].(obj)["id"] != second.ID {
		t.Errorf("active jobs = %v", items)
	}
	if out = e.expect("GET", "/api/v1/jobs?state=nope", nil, 400); code(out) != "invalid_state" {
		t.Errorf("bad state error = %v", out)
	}
	out = e.expect("GET", "/api/v1/jobs?state=canceled", nil, 200)
	if items := out["items"].([]any); len(items) != 0 || out["items"] == nil {
		t.Errorf("no canceled jobs = %v, want []", out["items"])
	}
}

func TestGetJobShowsCountersAndFailureAndAnUnknownJobIs404(t *testing.T) {
	e := newEnv(t)
	j := e.failedJob()
	out := e.expect("GET", "/api/v1/jobs/"+j.ID, nil, 200)
	counts := out["tasks"].(obj)
	if out["id"] != j.ID || counts["total"] != float64(1) || counts["failed"] != float64(1) || counts["done"] != float64(0) {
		t.Errorf("job = %v", out)
	}
	if out["created_at"] == nil || out["finished_at"] == nil {
		t.Errorf("times missing: %v", out)
	}
	if got := e.expect("GET", "/api/v1/jobs/nope", nil, 404); code(got) != "not_found" {
		t.Errorf("unknown job error = %v", got)
	}
}

func TestCancelPauseResumeFollowTheJobState(t *testing.T) {
	e := newEnv(t)
	j := e.startBlocked("reindex", "x", tasks.PriorityNormal)
	e.waitState(j.ID, tasks.JobRunning)
	path := "/api/v1/jobs/" + j.ID

	if got := e.expect("POST", path+"/resume", nil, 409); code(got) != "not_paused" {
		t.Errorf("resume of a running job = %v", got)
	}
	out := e.expect("POST", path+"/pause", nil, 202)
	if out["state"] != "running" {
		t.Errorf("pause answers with the job as it was, got state %v", out["state"])
	}
	e.waitState(j.ID, tasks.JobPaused)
	got := e.expect("POST", path+"/pause", nil, 409)
	if code(got) != "not_running" || got["error"].(obj)["details"].(obj)["state"] != "paused" {
		t.Errorf("second pause = %v, want not_running with the job in details", got)
	}
	e.expect("POST", path+"/resume", nil, 202)
	e.waitState(j.ID, tasks.JobRunning)

	e.expect("POST", path+"/cancel", nil, 202)
	e.waitState(j.ID, tasks.JobCanceled)
	if got := e.expect("POST", path+"/cancel", nil, 409); code(got) != "not_running" {
		t.Errorf("cancel of a canceled job = %v", got)
	}
	if got := e.expect("POST", path+"/pause", nil, 409); code(got) != "not_running" {
		t.Errorf("pause of a canceled job = %v", got)
	}
	for _, action := range []string{"cancel", "pause", "resume", "promote"} {
		if got := e.expect("POST", "/api/v1/jobs/nope/"+action, nil, 404); code(got) != "not_found" {
			t.Errorf("%s of an unknown job = %v", action, got)
		}
	}
}

func TestPromoteRaisesAJobAndNeverLowersIt(t *testing.T) {
	e := newEnv(t)
	j := e.startBlocked("reindex", "p", tasks.PriorityBackground)
	path := "/api/v1/jobs/" + j.ID + "/promote"

	out := e.expect("POST", path, nil, 200)
	if out["priority"] != "requested" {
		t.Errorf("default promote = %v, want requested", out["priority"])
	}
	out = e.expect("POST", path, obj{"priority": "idle"}, 200)
	if out["priority"] != "requested" {
		t.Errorf("promote to idle lowered the job to %v", out["priority"])
	}
	k := e.startBlocked("reindex", "q", tasks.PriorityIdle)
	out = e.expect("POST", "/api/v1/jobs/"+k.ID+"/promote", obj{"priority": "normal"}, 200)
	if out["priority"] != "normal" {
		t.Errorf("promote to normal = %v", out["priority"])
	}

	if got := e.expect("POST", path, obj{"priority": "urgent"}, 400); code(got) != "invalid_priority" {
		t.Errorf("bad priority = %v", got)
	}
	e.expect("POST", "/api/v1/jobs/"+j.ID+"/cancel", nil, 202)
	e.waitState(j.ID, tasks.JobCanceled)
	if got := e.expect("POST", path, nil, 409); code(got) != "not_running" {
		t.Errorf("promote of a finished job = %v", got)
	}
}

// --- tasks -------------------------------------------------------------------

func TestJobTasksListsFailedTasksWithLabelAndErrorAndRejectsBadInput(t *testing.T) {
	e := newEnv(t)
	j := e.failedJob()
	out := e.expect("GET", "/api/v1/jobs/"+j.ID+"/tasks", nil, 200)
	items := out["items"].([]any)
	if len(items) != 1 {
		t.Fatalf("failed tasks = %v", items)
	}
	task := items[0].(obj)
	if task["kind"] != kindFail || task["key"] != "f1" || task["label"] != "a/b.mkv" || task["state"] != "failed" ||
		task["last_error"] != "boom" || task["job_id"] != j.ID || task["max_attempts"] != float64(1) {
		t.Errorf("task = %v", task)
	}
	if _, leaked := task["payload"]; leaked {
		t.Errorf("task exposes its payload: %v", task)
	}
	if out = e.expect("GET", "/api/v1/jobs/"+j.ID+"/tasks?state=pending", nil, 200); len(out["items"].([]any)) != 0 {
		t.Errorf("pending tasks = %v", out["items"])
	}
	if got := e.expect("GET", "/api/v1/jobs/"+j.ID+"/tasks?state=weird", nil, 400); code(got) != "invalid_state" {
		t.Errorf("bad state = %v", got)
	}
	if got := e.expect("GET", "/api/v1/jobs/"+j.ID+"/tasks?limit=0", nil, 400); code(got) != "invalid_limit" {
		t.Errorf("bad limit = %v", got)
	}
	e.expect("GET", "/api/v1/jobs/nope/tasks", nil, 404)
}

func TestGetTaskAndRetryTask(t *testing.T) {
	e := newEnv(t)
	j := e.failedJob()
	failed, err := e.sched.Store().JobTasks(e.ctx, j.ID, tasks.TaskFailed, 0)
	if err != nil || len(failed) != 1 {
		t.Fatalf("failed tasks = %v, %v", failed, err)
	}
	id := failed[0].ID

	out := e.expect("GET", "/api/v1/tasks/"+id, nil, 200)
	if out["id"] != id || out["state"] != "failed" || out["priority"] != "normal" || out["aged"] != false {
		t.Errorf("task = %v", out)
	}
	e.expect("GET", "/api/v1/tasks/nope", nil, 404)

	out = e.expect("POST", "/api/v1/tasks/"+id+"/retry", nil, 202)
	if out["id"] != id || out["priority"] != "requested" {
		t.Errorf("retried task = %v, want queued again at requested", out)
	}
	// It fails again, so the retry route works twice; a pending task cannot be retried.
	deadline := time.Now().Add(10 * time.Second)
	for {
		if got, _, _ := e.call("GET", "/api/v1/tasks/"+id, nil); got == 200 {
			if _, o, _ := e.call("GET", "/api/v1/tasks/"+id, nil); o["state"] == "failed" && o["attempts"] == float64(1) {
				break
			}
		}
		if time.Now().After(deadline) {
			t.Fatal("the retried task did not fail again")
		}
		time.Sleep(5 * time.Millisecond)
	}
	e.expect("POST", "/api/v1/tasks/nope/retry", nil, 404)
}

func TestRetryOfATaskThatIsNotFailedIs409(t *testing.T) {
	e := newEnv(t)
	j := e.startBlocked("reindex", "r", tasks.PriorityNormal)
	e.waitState(j.ID, tasks.JobRunning)
	running, _ := e.sched.Store().JobTasks(e.ctx, j.ID, tasks.TaskRunning, 0)
	if len(running) != 1 {
		t.Fatalf("running tasks = %v", running)
	}
	if got := e.expect("POST", "/api/v1/tasks/"+running[0].ID+"/retry", nil, 409); code(got) != "not_failed" {
		t.Errorf("retry of a running task = %v", got)
	}
}

// --- queue -------------------------------------------------------------------

func TestQueueReportsLanesPendingAndRunningTasks(t *testing.T) {
	e := newEnv(t)
	j := e.startBlocked("reindex", "queue", tasks.PriorityRequested)
	e.waitState(j.ID, tasks.JobRunning)

	out := e.expect("GET", "/api/v1/admin/queue", nil, 200)
	lanes := out["lanes"].([]any)
	if len(lanes) == 0 {
		t.Fatalf("no lanes: %v", out)
	}
	var workers obj
	for _, l := range lanes {
		if l.(obj)["name"] == "workers" {
			workers = l.(obj)
		}
	}
	if workers == nil || workers["used"] != float64(1) || workers["capacity"].(float64) < 1 {
		t.Errorf("workers lane = %v", workers)
	}
	pending := out["pending"].(obj)
	for _, k := range []string{"idle", "background", "normal", "requested"} {
		if _, ok := pending[k]; !ok {
			t.Errorf("pending lacks %q: %v", k, pending)
		}
	}
	running := out["running_tasks"].([]any)
	if out["running"] != float64(1) || len(running) != 1 || running[0].(obj)["kind"] != kindBlock {
		t.Errorf("running = %v %v", out["running"], running)
	}
}

// sse is a streaming response read line by line.
type sse struct {
	t    *testing.T
	resp *http.Response
	rd   *bufio.Reader
}

type event struct{ id, name, data string }

func (e *env) stream(path string, header map[string]string) (*sse, func()) {
	e.t.Helper()
	srv := httptest.NewServer(e.mux)
	req, _ := http.NewRequest("GET", srv.URL+path, nil)
	req.Header.Set("Accept", "text/event-stream")
	for k, v := range header {
		req.Header.Set(k, v)
	}
	resp, err := srv.Client().Do(req)
	if err != nil {
		srv.Close()
		e.t.Fatal(err)
	}
	return &sse{t: e.t, resp: resp, rd: bufio.NewReader(resp.Body)}, func() { resp.Body.Close(); srv.Close() }
}

// next reads one event; comments come back with name ":".
func (s *sse) next() (event, bool) {
	s.t.Helper()
	var ev event
	for {
		line, err := s.rd.ReadString('\n')
		if err != nil {
			return ev, false
		}
		line = strings.TrimRight(line, "\n")
		switch {
		case line == "":
			if ev.name != "" {
				return ev, true
			}
		case strings.HasPrefix(line, ": "):
			return event{name: ":", data: line[2:]}, true
		case strings.HasPrefix(line, "id: "):
			ev.id = line[4:]
		case strings.HasPrefix(line, "event: "):
			ev.name = line[7:]
		case strings.HasPrefix(line, "data: "):
			ev.data = line[6:]
		}
	}
}

func (s *sse) all() []event {
	var out []event
	for {
		ev, ok := s.next()
		if !ok {
			return out
		}
		out = append(out, ev)
	}
}

func TestQueueLogStreamReplaysAndFollowsLiveLinesAtEveryLevel(t *testing.T) {
	e := newEnv(t)
	j := e.startBlocked("reindex", "live", tasks.PriorityNormal)
	e.waitState(j.ID, tasks.JobRunning)

	s, closeStream := e.stream("/api/v1/admin/queue/logs/stream?kind="+kindChat+"&level=debug", nil)
	defer closeStream()
	if ct := s.resp.Header.Get("Content-Type"); ct != "text/event-stream" {
		t.Fatalf("content type = %q", ct)
	}
	chat, _, err := e.sched.StartJob(e.ctx, tasks.JobSpec{Kind: "reindex", Key: "chat", Priority: tasks.PriorityNormal},
		tasks.NewTask{Kind: kindChat, Key: "c1"})
	if err != nil {
		t.Fatal(err)
	}
	seen := map[string]bool{}
	for !seen["hello from the task"] || !seen["only live"] {
		ev, ok := s.next()
		if !ok {
			t.Fatalf("stream ended after %v", seen)
		}
		if ev.name != "log" {
			continue
		}
		var line obj
		if err := json.Unmarshal([]byte(ev.data), &line); err != nil {
			t.Fatal(err)
		}
		if line["kind"] != kindChat || line["job_id"] != chat.ID {
			t.Errorf("line %v leaked past the kind filter or lacks its job", line)
		}
		seen[line["message"].(string)] = true
	}
}

func TestQueueLogStreamFiltersByLevelAndRejectsABadOne(t *testing.T) {
	e := newEnv(t)
	e.expect("GET", "/api/v1/admin/queue/logs/stream?level=loud", nil, 400)

	s, closeStream := e.stream("/api/v1/admin/queue/logs/stream?level=info", nil)
	defer closeStream()
	if _, _, err := e.sched.StartJob(e.ctx, tasks.JobSpec{Kind: "reindex", Key: "chat", Priority: tasks.PriorityNormal},
		tasks.NewTask{Kind: kindChat, Key: "c1"}); err != nil {
		t.Fatal(err)
	}
	for {
		ev, ok := s.next()
		if !ok {
			t.Fatal("stream ended")
		}
		if ev.name != "log" {
			continue
		}
		if strings.Contains(ev.data, "only live") {
			t.Fatalf("debug line passed an info filter: %s", ev.data)
		}
		if strings.Contains(ev.data, "hello from the task") {
			return
		}
	}
}

func TestQueueLogStreamKeepsAliveWhenQuiet(t *testing.T) {
	e := newEnv(t)
	defer jobsapi.SetHeartbeatForTest(20 * time.Millisecond)()
	s, closeStream := e.stream("/api/v1/admin/queue/logs/stream", nil)
	defer closeStream()
	if ev, ok := s.next(); !ok || ev.name != ":" || ev.data != "keepalive" {
		t.Errorf("first event = %+v %v, want a keepalive comment", ev, ok)
	}
}

// --- job logs ----------------------------------------------------------------

// loggedJob runs a job whose task writes one stored line and waits for it.
func (e *env) loggedJob() tasks.Job {
	e.t.Helper()
	j, _, err := e.sched.StartJob(e.ctx, tasks.JobSpec{Kind: "reindex", Key: "logged", Priority: tasks.PriorityNormal},
		tasks.NewTask{Kind: kindChat, Key: "c"})
	if err != nil {
		e.t.Fatal(err)
	}
	return e.waitState(j.ID, tasks.JobCompleted)
}

func TestJobLogsPageAndPollWithAfter(t *testing.T) {
	e := newEnv(t)
	j := e.loggedJob()
	out := e.expect("GET", "/api/v1/jobs/"+j.ID+"/logs", nil, 200)
	items := out["items"].([]any)
	if len(items) == 0 || out["dropped"] != float64(0) || out["next"] != items[len(items)-1].(obj)["seq"] {
		t.Fatalf("page = %v", out)
	}
	line := items[0].(obj)
	if line["message"] == nil || line["level"] == nil || line["time"] == nil {
		t.Errorf("entry = %v", line)
	}
	next := out["next"].(float64)
	after := e.expect("GET", fmt.Sprintf("/api/v1/jobs/%s/logs?after=%d", j.ID, int64(next)), nil, 200)
	if len(after["items"].([]any)) != 0 || after["next"] != next || after["items"] == nil {
		t.Errorf("poll past the end = %v, want an empty page with next unchanged", after)
	}
}

func TestJobLogsReportTrimmedLinesAsDropped(t *testing.T) {
	e := newEnv(t)
	j := e.loggedJob()
	lines, _ := e.sched.Store().JobLogs(e.ctx, j.ID, 0, 0)
	if len(lines) == 0 {
		t.Fatal("job wrote no stored lines")
	}
	// A client that last saw seq 0 while the oldest kept line is higher missed some.
	if err := e.sched.Store().AppendLogs(e.ctx, j.ID, []tasks.LogLine{{At: time.Now(), Level: "info", Message: "x"}}, 1); err != nil {
		t.Fatal(err)
	}
	out := e.expect("GET", "/api/v1/jobs/"+j.ID+"/logs", nil, 200)
	if out["dropped"].(float64) < 1 {
		t.Errorf("dropped = %v, want the lines trimmed by the cap of 1", out["dropped"])
	}
}

func TestJobLogsRejectBadQueryAndUnknownJob(t *testing.T) {
	e := newEnv(t)
	j := e.loggedJob()
	for path, want := range map[string]string{
		"/api/v1/jobs/" + j.ID + "/logs?after=-1":   "invalid_after",
		"/api/v1/jobs/" + j.ID + "/logs?after=x":    "invalid_after",
		"/api/v1/jobs/" + j.ID + "/logs?limit=0":    "invalid_limit",
		"/api/v1/jobs/" + j.ID + "/logs?limit=501":  "invalid_limit",
		"/api/v1/jobs/" + j.ID + "/logs?after=1%zz": "invalid_query_string",
	} {
		if got := e.expect("GET", path, nil, 400); code(got) != want {
			t.Errorf("%s: code %q, want %q", path, code(got), want)
		}
	}
	e.expect("GET", "/api/v1/jobs/nope/logs?after=-1", nil, 404)
}

func TestJobLogStreamSendsStoredLinesThenEndForAFinishedJob(t *testing.T) {
	e := newEnv(t)
	j := e.loggedJob()
	s, closeStream := e.stream("/api/v1/jobs/"+j.ID+"/logs", nil)
	defer closeStream()
	events := s.all()
	if len(events) < 2 || events[len(events)-1].name != "end" || events[0].name != "log" || events[0].id == "" {
		t.Fatalf("events = %+v, want log events with ids, then end", events)
	}
	if events[len(events)-1].data != `{"state":"completed"}` {
		t.Errorf("end = %s", events[len(events)-1].data)
	}
}

func TestJobLogStreamResumesAfterLastEventID(t *testing.T) {
	e := newEnv(t)
	j := e.loggedJob()
	lines, _ := e.sched.Store().JobLogs(e.ctx, j.ID, 0, 0)
	last := fmt.Sprint(lines[len(lines)-1].Seq)
	s, closeStream := e.stream("/api/v1/jobs/"+j.ID+"/logs?after=0", map[string]string{"Last-Event-ID": last})
	defer closeStream()
	events := s.all()
	if len(events) != 1 || events[0].name != "end" {
		t.Errorf("events = %+v, want only end (Last-Event-ID wins over after)", events)
	}
}

func TestJobLogStreamAnnouncesDroppedLinesFirst(t *testing.T) {
	e := newEnv(t)
	j := e.loggedJob()
	if err := e.sched.Store().AppendLogs(e.ctx, j.ID, []tasks.LogLine{{At: time.Now(), Level: "info", Message: "late"}}, 1); err != nil {
		t.Fatal(err)
	}
	s, closeStream := e.stream("/api/v1/jobs/"+j.ID+"/logs", nil)
	defer closeStream()
	events := s.all()
	if len(events) == 0 || events[0].name != "dropped" || !strings.Contains(events[0].data, `"dropped"`) {
		t.Errorf("events = %+v, want dropped first", events)
	}
}

func TestJobLogStreamStaysOpenForARunningJobAndEndsOnCancel(t *testing.T) {
	e := newEnv(t)
	defer jobsapi.SetPollForTest(10 * time.Millisecond)()
	defer jobsapi.SetHeartbeatForTest(20 * time.Millisecond)()
	j := e.startBlocked("reindex", "open", tasks.PriorityNormal)
	e.waitState(j.ID, tasks.JobRunning)
	s, closeStream := e.stream("/api/v1/jobs/"+j.ID+"/logs", nil)
	defer closeStream()
	if ev, ok := s.next(); !ok || ev.name != ":" {
		t.Fatalf("first event = %+v %v, want a keepalive while the job runs", ev, ok)
	}
	e.expect("POST", "/api/v1/jobs/"+j.ID+"/cancel", nil, 202)
	var last event
	for {
		ev, ok := s.next()
		if !ok {
			break
		}
		last = ev
	}
	if last.name != "end" || last.data != `{"state":"canceled"}` {
		t.Errorf("last event = %+v, want end canceled", last)
	}
}

func TestJobLogStreamRejectsABadLastEventIDBeforeAnyEvent(t *testing.T) {
	e := newEnv(t)
	j := e.loggedJob()
	req := httptest.NewRequest("GET", "/api/v1/jobs/"+j.ID+"/logs", nil)
	req.Header.Set("Accept", "text/event-stream")
	req.Header.Set("Last-Event-ID", "abc")
	rec := httptest.NewRecorder()
	e.mux.ServeHTTP(rec, req)
	if rec.Code != 400 || !strings.Contains(rec.Body.String(), "invalid_last_event_id") {
		t.Errorf("= %d %s", rec.Code, rec.Body.String())
	}
}

// --- start routes ------------------------------------------------------------

func TestStartScanReturns202WithJobCreatorAndLocation(t *testing.T) {
	e := newEnv(t)
	lib := e.library("Films")
	status, out, hdr := e.call("POST", "/api/v1/libraries/"+lib.ID+"/scan", nil)
	if status != 202 {
		t.Fatalf("status %d %v", status, out)
	}
	if out["kind"] != "scan" || out["key"] != lib.ID || out["promoted"] != false || out["priority"] != "requested" ||
		out["created_by"] != "admin-1" {
		t.Errorf("job = %v", out)
	}
	if hdr.Get("Location") != "/api/v1/libraries/"+lib.ID+"/scan" {
		t.Errorf("Location = %q", hdr.Get("Location"))
	}
}

func TestStartingAnActiveJobAgainPromotesItInsteadOfRefusing(t *testing.T) {
	e := newEnv(t)
	lib := e.library("Films")
	first := e.expect("POST", "/api/v1/libraries/"+lib.ID+"/scan", nil, 202)
	second := e.expect("POST", "/api/v1/libraries/"+lib.ID+"/scan", nil, 202)
	if second["id"] != first["id"] || second["promoted"] != true {
		t.Errorf("second start = %v, want the same job with promoted true", second)
	}
	m1 := e.expect("POST", "/api/v1/libraries/"+lib.ID+"/metadata/refresh", nil, 202)
	m2 := e.expect("POST", "/api/v1/libraries/"+lib.ID+"/metadata/refresh", nil, 202)
	if m1["kind"] != "metadata" || m2["id"] != m1["id"] || m2["promoted"] != true {
		t.Errorf("metadata starts = %v then %v", m1, m2)
	}
	r1 := e.expect("POST", "/api/v1/admin/search/reindex", nil, 202)
	r2 := e.expect("POST", "/api/v1/admin/search/reindex", nil, 202)
	if r1["kind"] != "reindex" || r2["id"] != r1["id"] || r2["promoted"] != true {
		t.Errorf("reindex starts = %v then %v", r1, r2)
	}
}

func TestStartRoutesAnswer404ForAnUnknownLibrary(t *testing.T) {
	e := newEnv(t)
	for _, path := range []string{"/api/v1/libraries/nope/scan", "/api/v1/libraries/nope/metadata/refresh"} {
		if got := e.expect("POST", path, nil, 404); code(got) != "not_found" {
			t.Errorf("%s = %v", path, got)
		}
	}
}

func TestReindexReturnsLocationOfTheJob(t *testing.T) {
	e := newEnv(t)
	status, out, hdr := e.call("POST", "/api/v1/admin/search/reindex", nil)
	if status != 202 || hdr.Get("Location") != "/api/v1/jobs/"+out["id"].(string) {
		t.Errorf("= %d %v Location %q", status, out, hdr.Get("Location"))
	}
}

func TestLatestScanAndMetadataRefreshReturnTheNewestJobOr404(t *testing.T) {
	e := newEnv(t)
	lib := e.library("Films")
	e.expect("GET", "/api/v1/libraries/"+lib.ID+"/scan", nil, 404)
	e.expect("GET", "/api/v1/libraries/"+lib.ID+"/metadata/refresh", nil, 404)
	started := e.expect("POST", "/api/v1/libraries/"+lib.ID+"/scan", nil, 202)
	got := e.expect("GET", "/api/v1/libraries/"+lib.ID+"/scan", nil, 200)
	if got["id"] != started["id"] {
		t.Errorf("latest scan = %v, want %v", got["id"], started["id"])
	}
	if _, has := got["promoted"]; has {
		t.Errorf("latest scan carries promoted: %v", got)
	}
	started = e.expect("POST", "/api/v1/libraries/"+lib.ID+"/metadata/refresh", nil, 202)
	e.waitState(started["id"].(string), tasks.JobRunning)
	got = e.expect("GET", "/api/v1/libraries/"+lib.ID+"/metadata/refresh", nil, 200)
	if got["id"] != started["id"] || got["kind"] != "metadata" {
		t.Errorf("latest metadata refresh = %v", got)
	}
	// The result of a metadata job is the counts plus the failed tasks' errors.
	res := got["result"].(obj)
	if res["errors"] == nil || res["failed"] != float64(0) || res["errors_total"] != float64(0) {
		t.Errorf("metadata result = %v", res)
	}
}

// --- per-title refresh -------------------------------------------------------

func TestRefreshTitleQueuesOneTaskPerLinkedMovieAndSeries(t *testing.T) {
	e := newEnv(t)
	e.titles["tm1"] = []catalog.TitleLink{
		{OwnerKind: catalog.OwnerMovie, OwnerID: "m1", LibraryID: "l1"},
		{OwnerKind: catalog.OwnerSeries, OwnerID: "s1", LibraryID: "l2"},
		{OwnerKind: catalog.OwnerEpisode, OwnerID: "e1", LibraryID: "l2"},
	}
	out := e.expect("POST", "/api/v1/metadata/tm1/refresh", nil, 202)
	if out["queued"] != float64(2) {
		t.Errorf("queued = %v, want 2 (the episode link is not refreshed on its own)", out["queued"])
	}
	want := []metadata.TitleRef{{Kind: catalog.OwnerMovie, ID: "m1"}, {Kind: catalog.OwnerSeries, ID: "s1"}}
	if fmt.Sprint(e.refreshd) != fmt.Sprint(want) {
		t.Errorf("refreshed = %v, want %v", e.refreshd, want)
	}
}

func TestRefreshTitleUnknownIs404AndUnlinkedIs409(t *testing.T) {
	e := newEnv(t)
	if got := e.expect("POST", "/api/v1/metadata/none/refresh", nil, 404); code(got) != "not_found" {
		t.Errorf("unknown = %v", got)
	}
	e.titles["orphan"] = nil
	if got := e.expect("POST", "/api/v1/metadata/orphan/refresh", nil, 409); code(got) != "not_in_library" {
		t.Errorf("unlinked = %v", got)
	}
}

// --- library files -----------------------------------------------------------

// files adds unprobed files a, b, c to a library and fails the probe of b.
func (e *env) files(lib catalog.Library) map[string]catalog.VideoFile {
	e.t.Helper()
	m := catalog.Movie{LibraryID: lib.ID, Title: "Dune", SortTitle: "Dune", Year: 2021}
	if err := e.store.CreateMovie(e.ctx, &m); err != nil {
		e.t.Fatal(err)
	}
	out := map[string]catalog.VideoFile{}
	for _, rel := range []string{"c.mkv", "a.mkv", "b.mkv"} {
		f := catalog.VideoFile{OwnerKind: catalog.OwnerMovie, OwnerID: m.ID, LibraryID: lib.ID, RelPath: rel,
			Size: 100, MTime: time.UnixMilli(1000), Version: "v1"}
		if err := e.store.SaveVideoFile(e.ctx, &f, nil); err != nil {
			e.t.Fatal(err)
		}
		out[rel] = f
	}
	payload, _ := json.Marshal(map[string]string{"file_id": out["b.mkv"].ID, "version": "v1", "path": "b.mkv"})
	j, _, err := e.sched.StartJob(e.ctx, tasks.JobSpec{Kind: scan.JobKind, Key: lib.ID, Priority: tasks.PriorityNormal},
		tasks.NewTask{Kind: scan.KindProbe, Key: out["b.mkv"].ID + "@v1", Payload: payload})
	if err != nil {
		e.t.Fatal(err)
	}
	e.waitState(j.ID, tasks.JobCompleted, tasks.JobFailed)
	return out
}

func TestLibraryFilesListsUnprobedFilesMarkingFailedProbes(t *testing.T) {
	e := newEnv(t)
	lib := e.library("Films")
	files := e.files(lib)
	out := e.expect("GET", "/api/v1/libraries/"+lib.ID+"/files", nil, 200)
	items := out["items"].([]any)
	var paths []string
	for _, it := range items {
		paths = append(paths, it.(obj)["path"].(string))
	}
	if out["total"] != float64(3) || strings.Join(paths, ",") != "a.mkv,b.mkv,c.mkv" {
		t.Fatalf("files = %v total %v", paths, out["total"])
	}
	if items[0].(obj)["state"] != "unprobed" || items[0].(obj)["size_bytes"] != float64(100) || items[0].(obj)["id"] != files["a.mkv"].ID {
		t.Errorf("a = %v", items[0])
	}
	b := items[1].(obj)
	if b["state"] != "failed" || b["error"] != "cannot read the header" || b["task_id"] == nil || b["attempts"] != float64(1) || b["failed_at"] == nil {
		t.Errorf("b = %v", b)
	}
	if _, ok := out["next_after"]; ok {
		t.Errorf("single page has next_after %v", out["next_after"])
	}
}

func TestLibraryFilesPagesWithNextAfter(t *testing.T) {
	e := newEnv(t)
	lib := e.library("Films")
	e.files(lib)
	base := "/api/v1/libraries/" + lib.ID + "/files"
	page := e.expect("GET", base+"?limit=2", nil, 200)
	if len(page["items"].([]any)) != 2 || page["next_after"] != "b.mkv" || page["total"] != float64(3) {
		t.Fatalf("page 1 = %v", page)
	}
	page = e.expect("GET", base+"?limit=2&after=b.mkv", nil, 200)
	if items := page["items"].([]any); len(items) != 1 || items[0].(obj)["path"] != "c.mkv" || page["next_after"] != nil {
		t.Errorf("page 2 = %v", page)
	}
}

func TestLibraryFilesFailedStateListsOnlyFailures(t *testing.T) {
	e := newEnv(t)
	lib := e.library("Films")
	e.files(lib)
	out := e.expect("GET", "/api/v1/libraries/"+lib.ID+"/files?state=failed", nil, 200)
	items := out["items"].([]any)
	if len(items) != 1 || out["total"] != float64(1) || items[0].(obj)["path"] != "b.mkv" || items[0].(obj)["state"] != "failed" {
		t.Errorf("failed files = %v", out)
	}
	if out = e.expect("GET", "/api/v1/libraries/"+lib.ID+"/files?state=failed&after=b.mkv", nil, 200); len(out["items"].([]any)) != 0 || out["items"] == nil {
		t.Errorf("after the last failure = %v", out)
	}
}

func TestLibraryFilesIgnoreAFailureOfAChangedFile(t *testing.T) {
	e := newEnv(t)
	lib := e.library("Films")
	files := e.files(lib)
	// The file changed since the failed probe: the new version has not failed.
	f := files["b.mkv"]
	f.Version = "v2"
	if err := e.store.SaveVideoFile(e.ctx, &f, nil); err != nil {
		t.Fatal(err)
	}
	out := e.expect("GET", "/api/v1/libraries/"+lib.ID+"/files?state=failed", nil, 200)
	if len(out["items"].([]any)) != 0 || out["total"] != float64(0) {
		t.Errorf("failed = %v, want none for the changed file", out)
	}
	out = e.expect("GET", "/api/v1/libraries/"+lib.ID+"/files", nil, 200)
	if out["items"].([]any)[1].(obj)["state"] != "unprobed" {
		t.Errorf("changed file = %v, want unprobed", out["items"].([]any)[1])
	}
}

func TestLibraryFilesRejectBadInputAndUnknownLibrary(t *testing.T) {
	e := newEnv(t)
	lib := e.library("Films")
	base := "/api/v1/libraries/" + lib.ID + "/files"
	if got := e.expect("GET", base+"?state=probed", nil, 400); code(got) != "invalid_state" {
		t.Errorf("bad state = %v", got)
	}
	if got := e.expect("GET", base+"?limit=501", nil, 400); code(got) != "invalid_limit" {
		t.Errorf("bad limit = %v", got)
	}
	e.expect("GET", "/api/v1/libraries/nope/files", nil, 404)
}

// --- dashboard summary -------------------------------------------------------

func TestSummaryCountsJobsByStateAndListsTheNewest(t *testing.T) {
	e := newEnv(t)
	e.failedJob()
	running := e.startBlocked("reindex", "s1", tasks.PriorityNormal)
	e.waitState(running.ID, tasks.JobRunning)
	paused := e.startBlocked("reindex", "s2", tasks.PriorityNormal)
	e.waitState(paused.ID, tasks.JobRunning)
	e.expect("POST", "/api/v1/jobs/"+paused.ID+"/pause", nil, 202)
	e.waitState(paused.ID, tasks.JobPaused)

	r, p, q, items, err := e.h.Summary(e.ctx, 2)
	if err != nil {
		t.Fatal(err)
	}
	if r != 1 || p != 1 || q != 0 || len(items) != 2 {
		t.Errorf("running %d paused %d queued %d recent %d, want 1 1 0 2", r, p, q, len(items))
	}
	if first := items[0].(jobsapi.JobJSON); first.ID != paused.ID {
		t.Errorf("newest = %s, want the paused job %s", first.ID, paused.ID)
	}
	if _, _, _, items, _ = e.h.Summary(e.ctx, 0); items == nil || len(items) != 0 {
		t.Errorf("recent 0 = %v, want an empty list", items)
	}
}

func TestMetadataResultListsFailedTaskErrors(t *testing.T) {
	e := newEnv(t)
	j, _, err := e.sched.StartJob(e.ctx, tasks.JobSpec{Kind: metadata.JobKind, Key: "lib", Priority: tasks.PriorityNormal},
		tasks.NewTask{Kind: kindFail, Key: "t1"}, tasks.NewTask{Kind: kindFail, Key: "t2"})
	if err != nil {
		t.Fatal(err)
	}
	e.waitState(j.ID, tasks.JobCompleted, tasks.JobFailed)
	out := e.expect("GET", "/api/v1/jobs/"+j.ID, nil, 200)
	res := out["result"].(obj)
	errs := res["errors"].([]any)
	if res["failed"] != float64(2) || res["errors_total"] != float64(2) || len(errs) != 2 || errs[0] != "boom" {
		t.Errorf("result = %v", res)
	}
}

func TestOptionalRoutesAreRegisteredOnlyForTheirCollaborators(t *testing.T) {
	database := dbtest.Open(t)
	sched := tasks.New(tasks.Options{Store: tasks.NewStore(database)})
	mux := api.NewMux()
	jobsapi.New(sched, nil).Routes(mux)
	for _, r := range mux.Routes() {
		for _, banned := range []string{"/scan", "/metadata/", "/reindex", "/files"} {
			if strings.Contains(r, banned) {
				t.Errorf("route %q registered without its collaborator", r)
			}
		}
	}
	if len(mux.Routes()) != 12 {
		t.Errorf("%d routes, want the 12 scheduler routes: %v", len(mux.Routes()), mux.Routes())
	}
}
