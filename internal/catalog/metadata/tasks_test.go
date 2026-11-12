package metadata

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/db/dbtest"
	"github.com/kownip/moss/internal/platform/tasks"
)

// These tests run the metadata kinds on a real scheduler and a real catalog
// store, with a fake provider and a fake clock: time moves only on Advance.

type fakeClock struct {
	mu     sync.Mutex
	now    time.Time
	timers map[int]*fakeTimer
	next   int
}

type fakeTimer struct {
	when time.Time
	f    func()
}

func newFakeClock(start time.Time) *fakeClock {
	return &fakeClock{now: start, timers: map[int]*fakeTimer{}}
}

func (c *fakeClock) Now() time.Time {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.now
}

func (c *fakeClock) At(t time.Time, f func()) func() bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	if !t.After(c.now) {
		go f()
		return func() bool { return false }
	}
	id := c.next
	c.next++
	c.timers[id] = &fakeTimer{when: t, f: f}
	return func() bool {
		c.mu.Lock()
		defer c.mu.Unlock()
		_, ok := c.timers[id]
		delete(c.timers, id)
		return ok
	}
}

func (c *fakeClock) Advance(d time.Duration) {
	c.mu.Lock()
	target := c.now.Add(d)
	c.mu.Unlock()
	for {
		c.mu.Lock()
		var due []int
		for id, t := range c.timers {
			if !t.when.After(target) {
				due = append(due, id)
			}
		}
		if len(due) == 0 {
			c.now = target
			c.mu.Unlock()
			return
		}
		best := due[0]
		for _, id := range due {
			if c.timers[id].when.Before(c.timers[best].when) {
				best = id
			}
		}
		t := c.timers[best]
		delete(c.timers, best)
		if t.when.After(c.now) {
			c.now = t.when
		}
		c.mu.Unlock()
		t.f()
	}
}

// lockedProvider is a thread-safe fakeProvider.
type lockedProvider struct {
	mu    sync.Mutex
	p     *fakeProvider
	fail  error // returned by every call while set
	calls int
}

func (l *lockedProvider) Name() string { return l.p.name }

func (l *lockedProvider) enter() error {
	l.calls++
	return l.fail
}

func (l *lockedProvider) setFail(err error) {
	l.mu.Lock()
	l.fail = err
	l.mu.Unlock()
}

func (l *lockedProvider) callCount() int {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.calls
}

func (l *lockedProvider) fetched() []string {
	l.mu.Lock()
	defer l.mu.Unlock()
	return append(append([]string(nil), l.p.fetches...), l.p.seriesFetches...)
}

func (l *lockedProvider) SearchMovie(ctx context.Context, q Query) ([]Candidate, error) {
	l.mu.Lock()
	defer l.mu.Unlock()
	if err := l.enter(); err != nil {
		return nil, err
	}
	return l.p.SearchMovie(ctx, q)
}

func (l *lockedProvider) Movie(ctx context.Context, id string) (*MovieInfo, error) {
	l.mu.Lock()
	defer l.mu.Unlock()
	if err := l.enter(); err != nil {
		return nil, err
	}
	return l.p.Movie(ctx, id)
}

func (l *lockedProvider) SearchSeries(ctx context.Context, q Query) ([]Candidate, error) {
	l.mu.Lock()
	defer l.mu.Unlock()
	if err := l.enter(); err != nil {
		return nil, err
	}
	return l.p.SearchSeries(ctx, q)
}

func (l *lockedProvider) Series(ctx context.Context, id string) (*SeriesInfo, error) {
	l.mu.Lock()
	defer l.mu.Unlock()
	if err := l.enter(); err != nil {
		return nil, err
	}
	return l.p.Series(ctx, id)
}

func (l *lockedProvider) Season(ctx context.Context, id string, n int) (*SeasonInfo, error) {
	l.mu.Lock()
	defer l.mu.Unlock()
	if err := l.enter(); err != nil {
		return nil, err
	}
	return l.p.Season(ctx, id, n)
}

// fakeFeed is a scripted changes feed.
type fakeFeed struct {
	mu      sync.Mutex
	movies  []string
	series  []string
	err     error
	window  time.Duration
	ranges  [][2]time.Time // since, until of each movie call
	traffic []bool         // whether each call carried task traffic
}

func (f *fakeFeed) Name() string                 { return "tmdb" }
func (f *fakeFeed) ChangesWindow() time.Duration { return f.window }

func (f *fakeFeed) setErr(err error) {
	f.mu.Lock()
	f.err = err
	f.mu.Unlock()
}

func (f *fakeFeed) MovieChanges(ctx context.Context, since, until time.Time) ([]string, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.ranges = append(f.ranges, [2]time.Time{since, until})
	f.traffic = append(f.traffic, IsTaskTraffic(ctx))
	return f.movies, f.err
}

func (f *fakeFeed) SeriesChanges(context.Context, time.Time, time.Time) ([]string, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.series, f.err
}

func (f *fakeFeed) lastRange() ([2]time.Time, int) {
	f.mu.Lock()
	defer f.mu.Unlock()
	if len(f.ranges) == 0 {
		return [2]time.Time{}, 0
	}
	return f.ranges[len(f.ranges)-1], len(f.ranges)
}

type tfx struct {
	db    *sql.DB
	t     *testing.T
	ctx   context.Context
	fc    *fakeClock
	cat   *catalog.Store
	sched *tasks.Scheduler
	prov  *lockedProvider
	feed  *fakeFeed
	m     *Tasks
	lib   catalog.Library
}

var t0 = time.UnixMilli(1_700_000_000_000)

// newTfx builds the world and starts the scheduler.
func newTfx(t *testing.T) *tfx {
	t.Helper()
	f := &tfx{t: t, ctx: context.Background(), fc: newFakeClock(t0)}
	database := dbtest.Open(t)
	f.db = database
	f.cat = catalog.NewStore(database)
	f.lib = catalog.Library{Name: "Films", Kind: catalog.KindMovies, RootPath: t.TempDir()}
	if err := f.cat.CreateLibrary(f.ctx, &f.lib); err != nil {
		t.Fatal(err)
	}
	f.prov = &lockedProvider{p: &fakeProvider{
		name:         "tmdb",
		search:       []Candidate{{ExternalID: "603", Title: "The Matrix", Year: 1999, Popularity: 1}},
		infos:        map[string]*MovieInfo{"603": {Provider: "tmdb", ExternalID: "603", Title: "The Matrix", Year: 1999}},
		seriesSearch: []Candidate{{ExternalID: "1399", Title: "Game of Thrones", Year: 2011, Popularity: 1}},
		series:       map[string]*SeriesInfo{"1399": {Provider: "tmdb", ExternalID: "1399", Title: "Game of Thrones", Year: 2011}},
		seasons:      map[string]map[int]*SeasonInfo{"1399": {}},
	}}
	f.feed = &fakeFeed{window: 14 * 24 * time.Hour}
	svc := NewService(f.cat, []Provider{f.prov}, Config{
		DataDir: t.TempDir(), Logger: slog.New(slog.NewTextHandler(io.Discard, nil)), Now: f.fc.Now,
	})
	f.sched = tasks.New(tasks.Options{
		Store: tasks.NewStore(database), Clock: f.fc,
		Logger: slog.New(slog.NewTextHandler(io.Discard, nil)),
	})
	f.m = Register(f.sched, svc, Deps{Feeds: []ChangesProvider{f.feed}, Clock: f.fc})
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	var closing atomic.Bool
	go func() {
		defer close(done)
		if err := f.sched.Run(ctx); err != nil && !closing.Load() {
			t.Errorf("Run: %v", err)
		}
	}()
	t.Cleanup(func() {
		closing.Store(true)
		f.sched.Close()
		cancel()
		<-done
	})
	return f
}

func (f *tfx) movie(title string, status string) catalog.Movie {
	f.t.Helper()
	m := catalog.Movie{LibraryID: f.lib.ID, Title: title, SortTitle: strings.ToLower(title), Year: 1999, MatchStatus: status}
	if err := f.cat.CreateMovie(f.ctx, &m); err != nil {
		f.t.Fatal(err)
	}
	return m
}

func (f *tfx) getMovie(id string) catalog.Movie {
	f.t.Helper()
	m, err := f.cat.GetMovie(f.ctx, id)
	if err != nil {
		f.t.Fatal(err)
	}
	return m
}

func (f *tfx) waitFor(what string, cond func() bool) {
	f.t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for !cond() {
		if time.Now().After(deadline) {
			f.t.Fatalf("timed out waiting for %s", what)
		}
		time.Sleep(time.Millisecond)
	}
}

func (f *tfx) waitJob(what, id string, cond func(tasks.Job) bool) tasks.Job {
	f.t.Helper()
	var j tasks.Job
	f.waitFor(what, func() bool {
		var err error
		j, err = f.sched.Store().GetJob(f.ctx, id)
		return err == nil && cond(j)
	})
	return j
}

func (f *tfx) done(id string) tasks.Job {
	f.t.Helper()
	return f.waitJob("job "+id+" to finish", id, func(j tasks.Job) bool { return !j.State.Active() })
}

// waitAttempts waits until the job's pending task shows n attempts used: the
// retry after attempt n is scheduled (as run_after) once the row says so.
func (f *tfx) waitAttempts(id string, n int) {
	f.t.Helper()
	f.waitFor(fmt.Sprintf("attempt %d of job %s to be scheduled", n, id), func() bool {
		ts, err := f.sched.Store().JobTasks(f.ctx, id, tasks.TaskPending, 10)
		return err == nil && len(ts) == 1 && ts[0].Attempts == n
	})
}

// q20Timeline walks one failing metadata task through its three attempts
// (Q20): the second attempt runs only after 5 minutes and the third only
// after 1 hour. count is how the test observes attempts.
func (f *tfx) q20Timeline(jobID string, count func() int) {
	f.t.Helper()
	f.waitFor("the first attempt", func() bool { return count() >= 1 })
	f.waitAttempts(jobID, 1)
	f.fc.Advance(4 * time.Minute) // 1 minute short of the first retry
	time.Sleep(40 * time.Millisecond)
	if n := count(); n != 1 {
		f.t.Fatalf("attempt %d ran before the 5 minute backoff was up", n)
	}
	f.fc.Advance(time.Minute)
	f.waitFor("the second attempt", func() bool { return count() >= 2 })
	f.waitAttempts(jobID, 2)
	f.fc.Advance(59 * time.Minute) // 1 minute short of the second retry
	time.Sleep(40 * time.Millisecond)
	if n := count(); n != 2 {
		f.t.Fatalf("attempt %d ran before the 1 hour backoff was up", n)
	}
	f.fc.Advance(time.Hour)
	f.waitFor("the third attempt", func() bool { return count() >= 3 })
}

// waitTaskFailedQ20 resolves a task whose three attempts are used: the job has
// one failed task and the task row shows all 3 attempts (Q20).
func (f *tfx) waitTaskFailedQ20(jobID string) {
	f.t.Helper()
	f.waitJob("job "+jobID+" to fail its task", jobID, func(j tasks.Job) bool { return j.TasksFailed == 1 })
	failed, err := f.sched.Store().JobTasks(f.ctx, jobID, tasks.TaskFailed, 10)
	if err != nil {
		f.t.Fatal(err)
	}
	if len(failed) != 1 || failed[0].Attempts != 3 {
		f.t.Fatalf("failed tasks = %+v, %v; want one task with all 3 attempts used", failed, err)
	}
}

// waitArmed waits for a timer due d from now (RunTimed's).
func (f *tfx) waitArmed(d time.Duration) {
	f.t.Helper()
	f.waitFor("the timer to be armed", func() bool {
		f.fc.mu.Lock()
		defer f.fc.mu.Unlock()
		for _, tm := range f.fc.timers {
			if tm.when.Equal(f.fc.now.Add(d)) {
				return true
			}
		}
		return false
	})
}

func counts(t *testing.T, j tasks.Job) Counts {
	t.Helper()
	var c Counts
	if len(j.Result) > 0 {
		if err := json.Unmarshal(j.Result, &c); err != nil {
			t.Fatal(err)
		}
	}
	return c
}

func warnings(t *testing.T, j tasks.Job) []string {
	t.Helper()
	var w []string
	if len(j.Warnings) > 0 {
		if err := json.Unmarshal(j.Warnings, &w); err != nil {
			t.Fatal(err)
		}
	}
	return w
}

func TestKindsAreRegistered(t *testing.T) {
	f := newTfx(t)
	// Enqueueing an unregistered kind is an error; a registered one is not.
	for _, k := range []string{KindMovie, KindSeries, KindChanges} {
		if err := f.sched.Enqueue(f.ctx, tasks.PriorityIdle, tasks.NewTask{Kind: k, Key: "nope-" + k}); err != nil {
			t.Errorf("kind %s not registered: %v", k, err)
		}
	}
	if err := f.sched.Enqueue(f.ctx, tasks.PriorityIdle, tasks.NewTask{Kind: "metadata.other", Key: "x"}); err == nil {
		t.Error("an unknown kind was accepted")
	}
}

func TestMovieTaskRefreshesTitle(t *testing.T) {
	f := newTfx(t)
	m := f.movie("the matrix", catalog.MatchUnmatched)
	job, _, err := f.sched.StartJob(f.ctx, tasks.JobSpec{Kind: JobKind, Key: "lib-x", Priority: tasks.PriorityNormal},
		tasks.NewTask{Kind: KindMovie, Key: m.ID})
	if err != nil {
		t.Fatal(err)
	}
	j := f.done(job.ID)
	if j.State != tasks.JobCompleted {
		t.Fatalf("job state = %s (%s)", j.State, j.Error)
	}
	if got := f.getMovie(m.ID); got.Title != "The Matrix" || got.MatchStatus != catalog.MatchMatched {
		t.Errorf("movie = %q, %q; want matched The Matrix", got.Title, got.MatchStatus)
	}
	if c := counts(t, j); c.Matched != 1 {
		t.Errorf("counts = %+v, want one matched", c)
	}
}

func TestSeriesTaskRefreshesSeries(t *testing.T) {
	f := newTfx(t)
	ser := catalog.Series{LibraryID: f.lib.ID, Title: "game of thrones", SortTitle: "game of thrones", Year: 2011}
	if err := f.cat.CreateSeries(f.ctx, &ser); err != nil {
		t.Fatal(err)
	}
	job, _, err := f.sched.StartJob(f.ctx, tasks.JobSpec{Kind: JobKind, Key: "lib-y", Priority: tasks.PriorityNormal},
		tasks.NewTask{Kind: KindSeries, Key: ser.ID})
	if err != nil {
		t.Fatal(err)
	}
	j := f.done(job.ID)
	if c := counts(t, j); c.Matched != 1 {
		t.Errorf("counts = %+v (state %s, %s), want one matched", c, j.State, j.Error)
	}
	got, err := f.cat.GetSeries(f.ctx, ser.ID)
	if err != nil || got.Title != "Game of Thrones" {
		t.Errorf("series = %q, %v", got.Title, err)
	}
}

func TestTitleTaskForVanishedTitleIsDone(t *testing.T) {
	f := newTfx(t)
	job, _, err := f.sched.StartJob(f.ctx, tasks.JobSpec{Kind: JobKind, Key: "lib-z", Priority: tasks.PriorityNormal},
		tasks.NewTask{Kind: KindMovie, Key: "deleted-movie"})
	if err != nil {
		t.Fatal(err)
	}
	if j := f.done(job.ID); j.State != tasks.JobCompleted || j.TasksFailed != 0 {
		t.Errorf("job = %s, failed %d; want completed with none failed", j.State, j.TasksFailed)
	}
}

func TestFullRefreshSeedsOneTaskPerNonManualTitle(t *testing.T) {
	f := newTfx(t)
	matched := f.movie("the matrix", catalog.MatchMatched)
	f.cat.SetExternalID(f.ctx, catalog.OwnerMovie, matched.ID, "tmdb", "603")
	f.movie("the matrix", catalog.MatchUnmatched)
	manual := f.movie("hand picked", catalog.MatchManual)

	job, promoted, err := f.m.StartLibrary(f.ctx, f.lib.ID, tasks.PriorityRequested, "user-1")
	if err != nil || promoted {
		t.Fatalf("StartLibrary = %v, promoted %v", err, promoted)
	}
	if job.Kind != JobKind || job.Key != f.lib.ID || job.Priority != tasks.PriorityRequested || job.CreatedBy != "user-1" {
		t.Errorf("job = %+v", job)
	}
	if job.TasksTotal != 2 {
		t.Errorf("tasks_total = %d, want 2 (the manual title is not seeded)", job.TasksTotal)
	}
	j := f.done(job.ID)
	if c := counts(t, j); c.Matched != 2 {
		t.Errorf("counts = %+v, want both refreshed (a matched title is fetched again)", c)
	}
	if got := f.getMovie(manual.ID); got.Title != "hand picked" {
		t.Errorf("manual title changed to %q", got.Title)
	}
	for _, id := range f.prov.fetched() {
		if id != "603" {
			t.Errorf("unexpected fetch %q", id)
		}
	}
}

func TestCreditsBackfillQueuesOnce(t *testing.T) {
	f := newTfx(t)
	f.movie("the matrix", catalog.MatchUnmatched)
	f.movie("manual", catalog.MatchManual)
	if _, err := f.db.ExecContext(f.ctx, `INSERT INTO credits_backfill_pending (library_id) VALUES (?)`, f.lib.ID); err != nil {
		t.Fatal(err)
	}
	if err := f.m.EnqueueCreditsBackfill(f.ctx); err != nil {
		t.Fatal(err)
	}
	if err := f.m.EnqueueCreditsBackfill(f.ctx); err != nil {
		t.Fatal(err)
	}
	jobs, err := tasks.NewStore(f.db).ListJobs(f.ctx)
	if err != nil {
		t.Fatal(err)
	}
	if len(jobs) != 1 || jobs[0].Key != "credits-backfill:"+f.lib.ID || jobs[0].TasksTotal != 1 {
		t.Fatalf("jobs = %+v", jobs)
	}
	if job := f.done(jobs[0].ID); job.State != tasks.JobCompleted {
		t.Fatalf("job = %+v", job)
	}
	ids, err := f.cat.CreditsBackfillLibraries(f.ctx)
	if err != nil || len(ids) != 0 {
		t.Fatalf("pending = %v, %v", ids, err)
	}
}

func TestFullRefreshOfShowsLibrary(t *testing.T) {
	f := newTfx(t)
	lib := catalog.Library{Name: "Shows", Kind: catalog.KindShows, RootPath: t.TempDir()}
	if err := f.cat.CreateLibrary(f.ctx, &lib); err != nil {
		t.Fatal(err)
	}
	for _, st := range []string{catalog.MatchUnmatched, catalog.MatchManual} {
		s := catalog.Series{LibraryID: lib.ID, Title: "game of thrones", SortTitle: "got-" + st, Year: 2011, MatchStatus: st}
		if err := f.cat.CreateSeries(f.ctx, &s); err != nil {
			t.Fatal(err)
		}
	}
	job, _, err := f.m.StartLibrary(f.ctx, lib.ID, tasks.PriorityRequested, "")
	if err != nil {
		t.Fatal(err)
	}
	if job.TasksTotal != 1 {
		t.Errorf("tasks_total = %d, want 1", job.TasksTotal)
	}
	f.done(job.ID)
}

func TestFullRefreshWhileJobActivePromotesIt(t *testing.T) {
	f := newTfx(t)
	f.prov.setFail(fmt.Errorf("down: %w", ErrUnavailable)) // keeps the first job active
	f.movie("the matrix", catalog.MatchUnmatched)
	first, _, err := f.m.StartLibrary(f.ctx, f.lib.ID, tasks.PriorityBackground, "")
	if err != nil {
		t.Fatal(err)
	}
	second, promoted, err := f.m.StartLibrary(f.ctx, f.lib.ID, tasks.PriorityRequested, "admin")
	if err != nil {
		t.Fatal(err)
	}
	if !promoted || second.ID != first.ID {
		t.Fatalf("second start: promoted %v, job %s vs %s; want the same job promoted", promoted, second.ID, first.ID)
	}
	if second.Priority != tasks.PriorityRequested {
		t.Errorf("priority = %s, want requested", second.Priority)
	}
}

func TestStartLibraryUnknownLibrary(t *testing.T) {
	f := newTfx(t)
	_, _, err := f.m.StartLibrary(f.ctx, "nope", tasks.PriorityRequested, "")
	if !errors.Is(err, catalog.ErrNotFound) {
		t.Errorf("err = %v, want ErrNotFound", err)
	}
}

func TestManualMatchTitlesAreSkipped(t *testing.T) {
	f := newTfx(t)
	manual := f.movie("hand picked", catalog.MatchManual)
	job, _, err := f.sched.StartJob(f.ctx, tasks.JobSpec{Kind: JobKind, Key: "k", Priority: tasks.PriorityNormal},
		tasks.NewTask{Kind: KindMovie, Key: manual.ID})
	if err != nil {
		t.Fatal(err)
	}
	j := f.done(job.ID)
	if c := counts(t, j); c.Skipped != 1 || c.Matched != 0 {
		t.Errorf("counts = %+v, want one skipped", c)
	}
	if n := f.prov.callCount(); n != 0 {
		t.Errorf("provider called %d times for a manual title", n)
	}
}

// fakeRuntime records what a handler would enqueue.
type fakeRuntime struct {
	tasks.Runtime
	specs []tasks.JobSpec
	nts   [][]tasks.NewTask
}

func (r *fakeRuntime) EnqueueInto(_ context.Context, spec tasks.JobSpec, nts ...tasks.NewTask) error {
	r.specs = append(r.specs, spec)
	r.nts = append(r.nts, nts)
	return nil
}

func TestHandOffSwitchOffSkipsLookup(t *testing.T) {
	f := newTfx(t)
	off := false
	lib, err := f.cat.UpdateLibrary(f.ctx, f.lib.ID, catalog.LibraryPatch{AutoMetadata: &off})
	if err != nil {
		t.Fatal(err)
	}
	rt := &fakeRuntime{}
	n, err := HandOff(f.ctx, rt, lib, tasks.PriorityNormal, TitleRef{catalog.OwnerMovie, "m1"})
	if err != nil || n != 0 || len(rt.specs) != 0 {
		t.Errorf("HandOff with the switch off = %d, %v, %d jobs; want nothing", n, err, len(rt.specs))
	}
}

func TestHandOffSwitchOnEnqueuesIntoLibraryJob(t *testing.T) {
	f := newTfx(t)
	rt := &fakeRuntime{}
	n, err := HandOff(f.ctx, rt, f.lib, tasks.PriorityBackground,
		TitleRef{catalog.OwnerMovie, "m1"}, TitleRef{catalog.OwnerSeries, "s1"})
	if err != nil || n != 2 {
		t.Fatalf("HandOff = %d, %v", n, err)
	}
	spec := rt.specs[0]
	if spec.Kind != JobKind || spec.Key != f.lib.ID || spec.Priority != tasks.PriorityBackground {
		t.Errorf("spec = %+v", spec)
	}
	got := rt.nts[0]
	if len(got) != 2 || got[0].Kind != KindMovie || got[0].Key != "m1" || got[1].Kind != KindSeries || got[1].Key != "s1" {
		t.Errorf("tasks = %+v", got)
	}
	if _, err := HandOff(f.ctx, rt, f.lib, tasks.PriorityNormal, TitleRef{"music", "x"}); err == nil {
		t.Error("an unknown owner kind was accepted")
	}
}

func TestNewLibrariesStartWithAutomaticLookupOn(t *testing.T) {
	f := newTfx(t)
	lib, err := f.cat.GetLibrary(f.ctx, f.lib.ID)
	if err != nil || !lib.AutoMetadata {
		t.Errorf("AutoMetadata = %v, %v; want on", lib.AutoMetadata, err)
	}
}

func TestPerTitleRefreshIsStandaloneAtRequested(t *testing.T) {
	f := newTfx(t)
	m := f.movie("the matrix", catalog.MatchUnmatched)
	f.prov.setFail(fmt.Errorf("down: %w", ErrUnavailable)) // hold it pending to inspect it
	if err := f.m.RefreshTitle(f.ctx, TitleRef{catalog.OwnerMovie, m.ID}); err != nil {
		t.Fatal(err)
	}
	f.waitFor("the lane to pause", func() bool { return f.prov.callCount() >= 1 })
	var found tasks.Task
	f.waitFor("the pending task", func() bool {
		ps, err := f.sched.Store().ListPending(f.ctx)
		if err != nil || len(ps) == 0 {
			return false
		}
		found = tasks.Task{Kind: ps[0].Kind, Key: ps[0].Key, JobID: ps[0].JobID, Priority: ps[0].Priority}
		return true
	})
	if found.Kind != KindMovie || found.Key != m.ID || found.JobID != "" || found.Priority != tasks.PriorityRequested {
		t.Errorf("task = %+v; want standalone metadata.movie at requested", found)
	}
	// Asking again does not double it.
	if err := f.m.RefreshTitle(f.ctx, TitleRef{catalog.OwnerMovie, m.ID}); err != nil {
		t.Fatal(err)
	}
	if err := f.m.RefreshTitle(f.ctx, TitleRef{"music", "x"}); err == nil {
		t.Error("an unknown owner kind was accepted")
	}
	f.prov.setFail(nil)
	f.fc.Advance(2 * tasks.DefaultLanePause)
	f.waitFor("the title to be refreshed", func() bool { return f.getMovie(m.ID).MatchStatus == catalog.MatchMatched })
}

// The Q20 retry steps of the metadata kinds, for tests to wait past.
const (
	firstMetadataRetry  = 5 * time.Minute
	secondMetadataRetry = time.Hour
)

func TestRetriesOnProviderFailure(t *testing.T) {
	f := newTfx(t)
	m := f.movie("the matrix", catalog.MatchUnmatched)
	f.prov.setFail(errors.New("boom"))
	job, _, err := f.sched.StartJob(f.ctx, tasks.JobSpec{Kind: JobKind, Key: "k", Priority: tasks.PriorityNormal},
		tasks.NewTask{Kind: KindMovie, Key: m.ID})
	if err != nil {
		t.Fatal(err)
	}
	f.waitFor("the first attempt to fail", func() bool {
		ts, _ := f.sched.Store().JobTasks(f.ctx, job.ID, tasks.TaskPending, 10)
		return len(ts) == 1 && ts[0].Attempts == 1
	})
	f.prov.setFail(nil)
	f.fc.Advance(firstMetadataRetry)
	j := f.done(job.ID)
	if j.State != tasks.JobCompleted || j.TasksFailed != 0 {
		t.Errorf("job = %s, failed %d; want completed after the retry", j.State, j.TasksFailed)
	}
	if f.getMovie(m.ID).MatchStatus != catalog.MatchMatched {
		t.Error("the retry did not match the title")
	}
}

// DefaultBackoffForTest is past the first backoff step of the default kind.
const DefaultBackoffForTest = 2 * time.Minute

func TestTaskFailsAfterAttemptsAreUsed(t *testing.T) {
	f := newTfx(t)
	m := f.movie("the matrix", catalog.MatchUnmatched)
	f.prov.setFail(errors.New("boom"))
	job, _, err := f.sched.StartJob(f.ctx, tasks.JobSpec{Kind: JobKind, Key: "k", Priority: tasks.PriorityNormal},
		tasks.NewTask{Kind: KindMovie, Key: m.ID})
	if err != nil {
		t.Fatal(err)
	}
	for i := 1; i <= 3; i++ {
		i := i
		f.waitFor(fmt.Sprintf("attempt %d", i), func() bool { return f.prov.callCount() >= i*1 })
		f.fc.Advance(2 * time.Hour)
	}
	j := f.waitJob("the task to fail", job.ID, func(j tasks.Job) bool { return j.TasksFailed == 1 })
	if j.TasksFailed != 1 {
		t.Errorf("failed = %d, want 1", j.TasksFailed)
	}
}

func TestMovieTaskRetriesPerQ20(t *testing.T) {
	f := newTfx(t)
	m := f.movie("the matrix", catalog.MatchUnmatched)
	f.prov.setFail(errors.New("boom"))
	job, _, err := f.sched.StartJob(f.ctx, tasks.JobSpec{Kind: JobKind, Key: "k", Priority: tasks.PriorityNormal},
		tasks.NewTask{Kind: KindMovie, Key: m.ID})
	if err != nil {
		t.Fatal(err)
	}
	f.q20Timeline(job.ID, func() int { return f.prov.callCount() })
	f.waitTaskFailedQ20(job.ID)
}

func TestSeriesTaskRetriesPerQ20(t *testing.T) {
	f := newTfx(t)
	ser := catalog.Series{LibraryID: f.lib.ID, Title: "game of thrones", SortTitle: "game of thrones", Year: 2011}
	if err := f.cat.CreateSeries(f.ctx, &ser); err != nil {
		t.Fatal(err)
	}
	f.prov.setFail(errors.New("boom"))
	job, _, err := f.sched.StartJob(f.ctx, tasks.JobSpec{Kind: JobKind, Key: "k", Priority: tasks.PriorityNormal},
		tasks.NewTask{Kind: KindSeries, Key: ser.ID})
	if err != nil {
		t.Fatal(err)
	}
	f.q20Timeline(job.ID, func() int { return f.prov.callCount() })
	f.waitTaskFailedQ20(job.ID)
	if c := counts(t, f.done(job.ID)); c.Matched+c.Unmatched+c.Skipped != 0 {
		t.Errorf("counts = %+v, want nothing counted by the failed task", c)
	}
}

func TestChangesTaskRetriesPerQ20(t *testing.T) {
	f := newTfx(t)
	f.cat.SetProviderSyncAt(f.ctx, "tmdb", syncScope, t0)
	f.feed.setErr(errors.New("boom")) // not an outage: it must burn attempts
	job, _, err := f.m.StartChanges(f.ctx, "tmdb", tasks.PriorityNormal)
	if err != nil {
		t.Fatal(err)
	}
	f.q20Timeline(job.ID, func() int { _, n := f.feed.lastRange(); return n })
	f.waitTaskFailedQ20(job.ID)
	// The failed runs never move the last-run time (Q23).
	at, _, err := f.cat.ProviderSyncAt(f.ctx, "tmdb", syncScope)
	if err != nil || !at.Equal(t0) {
		t.Errorf("last run = %v, %v; want still %v", at, err, t0)
	}
}

func TestProviderOutageIsUnavailable(t *testing.T) {
	f := newTfx(t)
	m := f.movie("the matrix", catalog.MatchUnmatched)
	f.prov.setFail(fmt.Errorf("tmdb: GET /search/movie: %w", ErrUnavailable))
	job, _, err := f.sched.StartJob(f.ctx, tasks.JobSpec{Kind: JobKind, Key: "k", Priority: tasks.PriorityNormal},
		tasks.NewTask{Kind: KindMovie, Key: m.ID})
	if err != nil {
		t.Fatal(err)
	}
	f.waitFor("the first call", func() bool { return f.prov.callCount() == 1 })
	// The lane is paused: no second call, no attempt used.
	time.Sleep(40 * time.Millisecond)
	if n := f.prov.callCount(); n != 1 {
		t.Errorf("provider called %d times during the pause, want 1", n)
	}
	ts, err := f.sched.Store().JobTasks(f.ctx, job.ID, tasks.TaskPending, 10)
	if err != nil || len(ts) != 1 || ts[0].Attempts != 0 {
		t.Fatalf("pending tasks = %+v, %v; want one with no attempt used", ts, err)
	}
	f.prov.setFail(nil)
	f.fc.Advance(2 * tasks.DefaultLanePause)
	if j := f.done(job.ID); j.State != tasks.JobCompleted || j.TasksFailed != 0 {
		t.Errorf("job = %s, failed %d; want completed once the provider is back", j.State, j.TasksFailed)
	}
}

func TestTimedRefreshFirstRunOnlyRecordsNow(t *testing.T) {
	f := newTfx(t)
	f.feed.movies = []string{"603"}
	job, _, err := f.m.StartChanges(f.ctx, "tmdb", tasks.PriorityNormal)
	if err != nil {
		t.Fatal(err)
	}
	j := f.done(job.ID)
	if j.State != tasks.JobCompleted || j.TasksTotal != 1 {
		t.Errorf("job = %s, %d tasks; want completed with only the feed task", j.State, j.TasksTotal)
	}
	if _, n := f.feed.lastRange(); n != 0 {
		t.Errorf("the feed was asked %d times on the first run", n)
	}
	at, ok, err := f.cat.ProviderSyncAt(f.ctx, "tmdb", syncScope)
	if err != nil || !ok || !at.Equal(t0.Truncate(time.Millisecond)) {
		t.Errorf("last run = %v, %v, %v; want %v", at, ok, err, t0)
	}
}

func TestTimedRefreshRefreshesOnlyChangedHeldTitles(t *testing.T) {
	f := newTfx(t)
	held := f.movie("the matrix", catalog.MatchMatched)
	f.cat.SetExternalID(f.ctx, catalog.OwnerMovie, held.ID, "tmdb", "603")
	other := f.movie("something else", catalog.MatchMatched)
	f.cat.SetExternalID(f.ctx, catalog.OwnerMovie, other.ID, "tmdb", "999")
	f.cat.SetProviderSyncAt(f.ctx, "tmdb", syncScope, t0)
	f.feed.movies = []string{"603", "424242"} // 424242 is not in the library

	f.fc.Advance(24 * time.Hour)
	job, _, err := f.m.StartChanges(f.ctx, "tmdb", tasks.PriorityNormal)
	if err != nil {
		t.Fatal(err)
	}
	j := f.done(job.ID)
	if j.TasksTotal != 2 {
		t.Errorf("tasks_total = %d, want the feed task plus one title", j.TasksTotal)
	}
	if c := counts(t, j); c.Changed != 1 || c.Matched != 1 {
		t.Errorf("counts = %+v, want one changed title refreshed", c)
	}
	if got := f.prov.fetched(); len(got) != 1 || got[0] != "603" {
		t.Errorf("fetched %v, want only 603 (never a full pass)", got)
	}
	r, _ := f.feed.lastRange()
	if !r[0].Equal(t0) || !r[1].Equal(t0.Add(24*time.Hour)) {
		t.Errorf("range = %v, want since the last run until now", r)
	}
	if len(warnings(t, j)) != 0 {
		t.Errorf("warnings = %v, want none inside the window", warnings(t, j))
	}
	if !f.feed.traffic[0] {
		t.Error("the feed call was not marked as task traffic")
	}
	at, _, _ := f.cat.ProviderSyncAt(f.ctx, "tmdb", syncScope)
	if !at.Equal(t0.Add(24 * time.Hour)) {
		t.Errorf("last run = %v, want moved to now", at)
	}
}

func TestTimedRefreshRefreshesChangedSeries(t *testing.T) {
	f := newTfx(t)
	ser := catalog.Series{LibraryID: f.lib.ID, Title: "game of thrones", SortTitle: "got", Year: 2011}
	if err := f.cat.CreateSeries(f.ctx, &ser); err != nil {
		t.Fatal(err)
	}
	f.cat.SetExternalID(f.ctx, catalog.OwnerSeries, ser.ID, "tmdb", "1399")
	f.cat.SetProviderSyncAt(f.ctx, "tmdb", syncScope, t0)
	f.feed.series = []string{"1399"}
	f.fc.Advance(time.Hour)
	job, _, _ := f.m.StartChanges(f.ctx, "tmdb", tasks.PriorityNormal)
	if c := counts(t, f.done(job.ID)); c.Changed != 1 || c.Matched != 1 {
		t.Errorf("counts = %+v, want one series refreshed", c)
	}
}

func TestTimedRefreshGapWarning(t *testing.T) {
	f := newTfx(t)
	held := f.movie("the matrix", catalog.MatchMatched)
	f.cat.SetExternalID(f.ctx, catalog.OwnerMovie, held.ID, "tmdb", "603")
	f.cat.SetProviderSyncAt(f.ctx, "tmdb", syncScope, t0)
	f.feed.movies = []string{"603"}

	f.fc.Advance(20 * 24 * time.Hour) // beyond the 14 day window
	now := f.fc.Now()
	job, _, _ := f.m.StartChanges(f.ctx, "tmdb", tasks.PriorityNormal)
	j := f.done(job.ID)

	w := warnings(t, j)
	if len(w) != 1 || !strings.Contains(w[0], "changes may have been missed") {
		t.Fatalf("warnings = %v, want the gap warning", w)
	}
	r, _ := f.feed.lastRange()
	if want := now.Add(-14 * 24 * time.Hour); !r[0].Equal(want) {
		t.Errorf("since = %v, want clamped to the window start %v", r[0], want)
	}
	if c := counts(t, j); c.Matched != 1 {
		t.Errorf("counts = %+v, want what the feed still covers refreshed", c)
	}
	at, _, _ := f.cat.ProviderSyncAt(f.ctx, "tmdb", syncScope)
	if !at.Equal(now) {
		t.Errorf("last run = %v, want moved to now %v", at, now)
	}
}

func TestTimedRefreshFeedUnreachableRetriesAndKeepsTime(t *testing.T) {
	f := newTfx(t)
	f.cat.SetProviderSyncAt(f.ctx, "tmdb", syncScope, t0)
	f.feed.setErr(fmt.Errorf("feed: %w", ErrUnavailable))
	f.fc.Advance(time.Hour)
	job, _, _ := f.m.StartChanges(f.ctx, "tmdb", tasks.PriorityNormal)
	f.waitFor("the feed to be asked", func() bool { _, n := f.feed.lastRange(); return n >= 1 })
	time.Sleep(40 * time.Millisecond)
	at, _, _ := f.cat.ProviderSyncAt(f.ctx, "tmdb", syncScope)
	if !at.Equal(t0) {
		t.Errorf("last run moved to %v while the feed was down", at)
	}
	if j, _ := f.sched.Store().GetJob(f.ctx, job.ID); j.TasksFailed != 0 || !j.State.Active() {
		t.Errorf("job = %s, failed %d; want still active (lane pause, no attempt used)", j.State, j.TasksFailed)
	}
	f.feed.setErr(nil)
	f.fc.Advance(2 * tasks.DefaultLanePause)
	if j := f.done(job.ID); j.State != tasks.JobCompleted {
		t.Errorf("job = %s, want completed once the feed is back", j.State)
	}
}

func TestTimedRefreshWithoutKeyLeavesTimeAlone(t *testing.T) {
	f := newTfx(t)
	f.cat.SetProviderSyncAt(f.ctx, "tmdb", syncScope, t0)
	f.feed.setErr(ErrNotConfigured)
	f.fc.Advance(time.Hour)
	job, _, _ := f.m.StartChanges(f.ctx, "tmdb", tasks.PriorityNormal)
	if j := f.done(job.ID); j.State != tasks.JobCompleted {
		t.Errorf("job = %s, want completed", j.State)
	}
	at, _, _ := f.cat.ProviderSyncAt(f.ctx, "tmdb", syncScope)
	if !at.Equal(t0) {
		t.Errorf("last run = %v, want unchanged", at)
	}
}

func TestChangesTaskForUnknownProviderIsPermanentFailure(t *testing.T) {
	f := newTfx(t)
	job, _, err := f.sched.StartJob(f.ctx, tasks.JobSpec{Kind: JobKind, Key: "changes:nope", Priority: tasks.PriorityNormal},
		tasks.NewTask{Kind: KindChanges, Key: "nope"})
	if err != nil {
		t.Fatal(err)
	}
	f.waitJob("the task to fail", job.ID, func(j tasks.Job) bool { return j.TasksFailed == 1 })
}

func TestRunTimedStartsRefreshNowAndEveryTick(t *testing.T) {
	f := newTfx(t)
	ctx, cancel := context.WithCancel(f.ctx)
	done := make(chan struct{})
	go func() { f.m.RunTimed(ctx, 24*time.Hour); close(done) }()
	defer func() { cancel(); <-done }()

	jobs := func() int {
		js, err := f.sched.Store().ListJobs(f.ctx)
		if err != nil {
			return 0
		}
		n := 0
		for _, j := range js {
			if j.Key == changesKey+"tmdb" {
				n++
			}
		}
		return n
	}
	f.waitFor("the boot run", func() bool { return jobs() == 1 })
	f.waitFor("the boot run to finish", func() bool {
		active, _ := f.sched.Store().ListJobs(f.ctx, tasks.JobQueued, tasks.JobRunning)
		return len(active) == 0
	})
	f.waitArmed(24 * time.Hour)
	f.fc.Advance(24 * time.Hour)
	f.waitFor("the second run", func() bool { return jobs() == 2 })
}

func TestRunTimedStopsWithContext(t *testing.T) {
	f := newTfx(t)
	ctx, cancel := context.WithCancel(f.ctx)
	done := make(chan struct{})
	go func() { f.m.RunTimed(ctx, 0); close(done) }()
	f.waitArmed(defaultTick)
	cancel()
	select {
	case <-done:
	case <-time.After(5 * time.Second):
		t.Fatal("RunTimed did not stop")
	}
}
