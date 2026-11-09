package app

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"sort"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/platform/metrics"
	"github.com/kownip/moss/internal/platform/secrets"
	"github.com/kownip/moss/internal/platform/tasks"
)

func scrape(reg *metrics.Registry) string {
	rec := httptest.NewRecorder()
	reg.Handler().ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/metrics", nil))
	return rec.Body.String()
}

func TestRecordTasksCountsOutcomesDurationAndQueueWait(t *testing.T) {
	reg := metrics.New()
	onStart, onFinish := recordTasks(reg)

	onStart("probe", 3*time.Second)
	onFinish("probe", tasks.OutcomeSucceeded, 2*time.Second)
	onFinish("probe", tasks.OutcomeSucceeded, time.Second)
	onFinish("probe", tasks.OutcomeFailed, time.Second)
	onFinish("metadata.movie", tasks.OutcomeRetried, time.Second)

	out := scrape(reg)
	for _, want := range []string{
		`moss_tasks_total{kind="probe",outcome="succeeded"} 2` + "\n",
		`moss_tasks_total{kind="probe",outcome="failed"} 1` + "\n",
		`moss_tasks_total{kind="metadata.movie",outcome="retried"} 1` + "\n",
		`moss_task_duration_seconds_count{kind="probe"} 3` + "\n",
		`moss_task_queue_wait_seconds_count{kind="probe"} 1` + "\n",
		`moss_task_queue_wait_seconds_sum{kind="probe"} 3` + "\n",
	} {
		if !strings.Contains(out, want) {
			t.Errorf("metrics lack %q:\n%s", want, out)
		}
	}
}

func TestAppExportsLaneUsageAndCapacity(t *testing.T) {
	e := newEnv(t, secrets.Secret{})
	out := scrape(e.app.Metrics)
	for _, want := range []string{
		"# TYPE moss_task_lane_used gauge",
		`moss_task_lane_used{lane="workers"} `, // the boot-time changes job may hold a slot
		`moss_task_lane_capacity{lane="disk"} 4` + "\n",
		`moss_task_lane_capacity{lane="tmdb"} 1` + "\n",
		"# TYPE moss_tasks_total counter",
	} {
		if !strings.Contains(out, want) {
			t.Errorf("metrics lack %q:\n%s", want, out)
		}
	}
}

// patch applies settings the way PATCH /api/v1/admin/config does.
func (e *env) patch(settings map[string]any) {
	e.t.Helper()
	raw := map[string]json.RawMessage{}
	for k, v := range settings {
		b, _ := json.Marshal(v)
		raw[k] = b
	}
	if _, err := e.app.Settings.Patch(context.Background(), raw); err != nil {
		e.t.Fatal(err)
	}
}

func laneCapacity(e *env, name string) int {
	for _, l := range e.app.Tasks.Lanes() {
		if l.Name == name {
			return l.Capacity
		}
	}
	return -1
}

func TestTaskSettingsApplyToTheRunningScheduler(t *testing.T) {
	e := newEnv(t, secrets.Secret{})
	e.patch(map[string]any{
		"MOSS_TASK_WORKERS": 7, "MOSS_TASK_DISK_SLOTS": 2, "MOSS_TASK_CPU_SLOTS": 3, "MOSS_TASK_TMDB_SLOTS": 5,
		"MOSS_TASK_AGE_AFTER": "2h",
	})
	live := e.app.taskLive
	if got := live.sizes(); got != (tasks.LaneSizes{Workers: 7, Disk: 2, CPU: 3, TMDB: 5}) {
		t.Errorf("sizes = %+v", got)
	}
	if live.ageAfter() != 2*time.Hour {
		t.Errorf("ageAfter = %v", live.ageAfter())
	}
	deadline := time.Now().Add(5 * time.Second)
	for laneCapacity(e, "workers") != 7 || laneCapacity(e, "disk") != 2 || laneCapacity(e, "tmdb") != 5 {
		if time.Now().After(deadline) {
			t.Fatalf("lanes = %+v, want workers 7, disk 2, tmdb 5 at the next round", e.app.Tasks.Lanes())
		}
		time.Sleep(5 * time.Millisecond)
	}

	// Null resets to the default.
	e.patch(map[string]any{"MOSS_TASK_AGE_AFTER": nil, "MOSS_TASK_WORKERS": nil})
	if live.ageAfter() != 6*time.Hour || live.sizes().Workers != 0 {
		t.Errorf("after reset: age %v workers %d, want 6h and auto", live.ageAfter(), live.sizes().Workers)
	}
}

func TestRetentionSettingsChangeThePrunePolicy(t *testing.T) {
	e := newEnv(t, secrets.Secret{})
	live := e.app.taskLive
	if p := live.prunePolicy(); p.KeepJobs != 200 || p.MaxAge != 720*time.Hour || p.LogMaxAge != 168*time.Hour {
		t.Fatalf("default policy = %+v", p)
	}
	e.patch(map[string]any{"MOSS_JOB_KEEP": 3, "MOSS_JOB_MAX_AGE": "48h", "MOSS_JOB_LOG_MAX_AGE": "96h"})
	if p := live.prunePolicy(); p.KeepJobs != 3 || p.MaxAge != 48*time.Hour || p.LogMaxAge != 48*time.Hour {
		t.Errorf("policy = %+v, want keep 3, max age 48h and the log age capped by it", p)
	}
	e.patch(map[string]any{"MOSS_JOB_MAX_AGE": "240h", "MOSS_JOB_LOG_MAX_AGE": "96h"})
	if p := live.prunePolicy(); p.LogMaxAge != 96*time.Hour {
		t.Errorf("policy = %+v, want log age 96h", p)
	}
}

func TestRetentionSettingDrivesPruneOfFinishedJobs(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	e := newEnv(t, secrets.Secret{})
	store := e.app.Tasks.Store()
	// Jobs holding an unregistered task stay queued until canceled.
	for i := range 5 {
		job, _, err := store.InsertJob(ctx, tasks.NewJob{Kind: "reindex", Key: string(rune('a' + i)), Priority: tasks.PriorityNormal}, holdTask)
		if err != nil {
			t.Fatal(err)
		}
		if err := e.app.Tasks.CancelJob(ctx, job.ID); err != nil {
			t.Fatal(err)
		}
	}
	jobs, err := store.ListJobs(ctx, tasks.JobCanceled)
	if err != nil {
		t.Fatal(err)
	}
	if len(jobs) != 5 {
		t.Fatalf("seeded %d finished jobs, want 5", len(jobs))
	}
	// Timestamps have millisecond precision; retention breaks ties by job ID.
	sort.Slice(jobs, func(i, j int) bool {
		if jobs[i].FinishedAt.Equal(jobs[j].FinishedAt) {
			return jobs[i].ID < jobs[j].ID
		}
		return jobs[i].FinishedAt.Before(jobs[j].FinishedAt)
	})
	finished := func() int {
		jobs, err := store.ListJobs(ctx, tasks.JobCanceled)
		if err != nil {
			t.Fatal(err)
		}
		return len(jobs)
	}
	if n := finished(); n != 5 {
		t.Fatalf("seeded %d finished jobs, want 5", n)
	}

	e.patch(map[string]any{"MOSS_JOB_KEEP": 2})
	// The app's own goroutine prunes hourly; a pass started now reads the new setting.
	go e.app.Tasks.RunPrune(ctx, e.app.taskLive.prunePolicy)
	deadline := time.Now().Add(5 * time.Second)
	for finished() != 2 {
		if time.Now().After(deadline) {
			t.Fatalf("%d finished jobs remain, want the newest 2", finished())
		}
		time.Sleep(5 * time.Millisecond)
	}
	for _, old := range jobs[:3] {
		if _, err := store.GetJob(ctx, old.ID); err == nil {
			t.Errorf("old job %s survived the prune", old.ID)
		}
	}
	for _, kept := range jobs[3:] {
		if _, err := store.GetJob(ctx, kept.ID); err != nil {
			t.Errorf("newest job %s was pruned: %v", kept.ID, err)
		}
	}
}

func TestTMDBSettingsReachTheLimiter(t *testing.T) {
	e := newEnv(t, secrets.Secret{})
	live := e.app.taskLive
	e.patch(map[string]any{"MOSS_TMDB_RATE": 5, "MOSS_TMDB_BURST": 9, "MOSS_TMDB_TASK_SHARE": 50})
	if live.rate.Load() != 5 || live.burst.Load() != 9 || live.sharePercent.Load() != 50 {
		t.Errorf("rate %d burst %d share %d", live.rate.Load(), live.burst.Load(), live.sharePercent.Load())
	}
	// A burst of 9 at 5 per second lets 9 immediate user requests through.
	for i := range 9 {
		ctx, cancel := context.WithTimeout(context.Background(), 20*time.Millisecond)
		err := live.limiter.Wait(ctx, false)
		cancel()
		if err != nil {
			t.Fatalf("request %d of the burst waited: %v", i+1, err)
		}
	}
}

func TestNewStartsMetadataAndReindexOnTheScheduler(t *testing.T) {
	e := newEnv(t, secrets.Secret{})
	if e.app.Metadata == nil || e.app.Reindex == nil {
		t.Fatal("App lacks the metadata and reindex starters")
	}
	job, promoted, err := e.app.Reindex.Start(context.Background(), "")
	if err != nil || promoted {
		t.Fatalf("reindex = %+v %v %v", job, promoted, err)
	}
	deadline := time.Now().Add(5 * time.Second)
	for {
		j, err := e.app.Tasks.Store().GetJob(context.Background(), job.ID)
		if err != nil {
			t.Fatal(err)
		}
		if j.State == tasks.JobCompleted {
			return
		}
		if time.Now().After(deadline) {
			t.Fatalf("reindex job is %s", j.State)
		}
		time.Sleep(5 * time.Millisecond)
	}
}
