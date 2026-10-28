package metadata

import (
	"context"
	"encoding/json"
	"errors"
	"strings"
	"testing"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/jobs"
)

// gatedProvider finds nothing, but only after gate is closed (or ctx ends).
type gatedProvider struct {
	gate chan struct{}
}

func (gatedProvider) Name() string { return "gated" }

func (p gatedProvider) SearchMovie(ctx context.Context, _ Query) ([]Candidate, error) {
	if p.gate == nil {
		return nil, nil
	}
	select {
	case <-p.gate:
		return nil, nil
	case <-ctx.Done():
		return nil, ctx.Err()
	}
}

func (gatedProvider) Movie(context.Context, string) (*MovieInfo, error) { return nil, ErrNotFound }

type managerFixture struct {
	t      *testing.T
	store  *fakeStore
	runner *jobs.Runner
	m      *Manager
}

func newManagerFixture(t *testing.T, gate chan struct{}, movies int) *managerFixture {
	t.Helper()
	store := newFakeStore()
	store.libraries["lib1"] = catalog.Library{ID: "lib1", Name: "Films", Kind: catalog.KindMovies}
	store.libraries["lib2"] = catalog.Library{ID: "lib2", Name: "Other", Kind: catalog.KindMovies}
	store.libraries["shows"] = catalog.Library{ID: "shows", Name: "Shows", Kind: catalog.KindShows}
	store.libraries["music"] = catalog.Library{ID: "music", Name: "Music", Kind: "music"}
	for i := 0; i < movies; i++ {
		id := string(rune('a' + i))
		store.movies[id] = catalog.Movie{ID: id, LibraryID: "lib1", Title: "Movie " + id, MatchStatus: catalog.MatchUnmatched}
		store.order = append(store.order, id)
	}
	runner := jobs.NewRunner()
	t.Cleanup(runner.Close)
	svc := NewService(store, []Provider{gatedProvider{gate: gate}}, Config{DataDir: t.TempDir()})
	return &managerFixture{t: t, store: store, runner: runner, m: NewManager(svc, runner)}
}

func waitFor(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for !cond() {
		if time.Now().After(deadline) {
			t.Fatalf("timed out waiting for %s", what)
		}
		time.Sleep(2 * time.Millisecond)
	}
}

func (f *managerFixture) waitDone(id string) Job {
	f.t.Helper()
	var job Job
	waitFor(f.t, "job "+id+" to finish", func() bool {
		var ok bool
		job, ok = f.m.Get(id)
		return ok && job.State != jobs.StateRunning
	})
	return job
}

func TestManagerRefreshesInBackground(t *testing.T) {
	f := newManagerFixture(t, nil, 3)

	started, err := f.m.Start(context.Background(), "lib1")
	if err != nil {
		t.Fatal(err)
	}
	if started.State != jobs.StateRunning || started.LibraryID != "lib1" || started.ID == "" {
		t.Errorf("Start = %+v", started)
	}
	job := f.waitDone(started.ID)
	if job.State != jobs.StateSucceeded || job.Error != "" || job.FinishedAt.IsZero() {
		t.Fatalf("job = %+v", job)
	}
	if job.Result.Unmatched != 3 || job.Progress.Done != 3 || job.Progress.Total != 3 {
		t.Errorf("job result = %+v, progress = %+v", job.Result, job.Progress)
	}
	if latest, ok := f.m.Latest("lib1"); !ok || latest.ID != started.ID {
		t.Errorf("Latest = %+v, %v", latest, ok)
	}
}

func TestManagerAllowsOneRefreshPerLibrary(t *testing.T) {
	gate := make(chan struct{})
	f := newManagerFixture(t, gate, 2)

	first, err := f.m.Start(context.Background(), "lib1")
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "progress to be reported", func() bool {
		j, _ := f.m.Get(first.ID)
		return j.Progress.Total == 2
	})
	dup, err := f.m.Start(context.Background(), "lib1")
	if !errors.Is(err, ErrAlreadyRunning) || dup.ID != first.ID {
		t.Errorf("second Start = %+v, %v; want the running job and ErrAlreadyRunning", dup, err)
	}
	other, err := f.m.Start(context.Background(), "lib2")
	if err != nil {
		t.Fatalf("another library was blocked: %v", err)
	}

	close(gate)
	if job := f.waitDone(first.ID); job.State != jobs.StateSucceeded {
		t.Errorf("first job = %+v", job)
	}
	f.waitDone(other.ID)
}

func TestManagerCancel(t *testing.T) {
	f := newManagerFixture(t, make(chan struct{}), 2) // gate never released

	job, err := f.m.Start(context.Background(), "lib1")
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "progress to be reported", func() bool {
		j, _ := f.m.Get(job.ID)
		return j.Progress.Total == 2
	})
	if !f.m.Cancel(job.ID) {
		t.Fatal("Cancel returned false for a running job")
	}
	if got := f.waitDone(job.ID); got.State != jobs.StateCanceled {
		t.Errorf("state = %q, want canceled", got.State)
	}
	if f.m.Cancel(job.ID) || f.m.Cancel("nope") {
		t.Error("Cancel of a finished or unknown job returned true")
	}
}

func TestManagerRejectsBadLibraries(t *testing.T) {
	f := newManagerFixture(t, nil, 0)
	if _, err := f.m.Start(context.Background(), "nope"); !errors.Is(err, catalog.ErrNotFound) {
		t.Errorf("unknown library err = %v, want ErrNotFound", err)
	}
	if _, err := f.m.Start(context.Background(), "shows"); !errors.Is(err, ErrUnsupportedLibrary) {
		t.Error("Start refreshed a shows library")
	}
	if _, err := f.m.StartSeries(context.Background(), "lib1"); !errors.Is(err, ErrUnsupportedLibrary) {
		t.Error("StartSeries refreshed a movies library")
	}
	if _, err := f.m.StartSeries(context.Background(), "music"); !errors.Is(err, ErrUnsupportedLibrary) {
		t.Error("StartSeries refreshed an unsupported library")
	}
	if _, ok := f.m.Latest("nope"); ok {
		t.Error("a job exists for an unknown library")
	}
}

func TestManagerRefreshesSeriesLibrary(t *testing.T) {
	f := newManagerFixture(t, nil, 0)
	f.store.series["s1"] = catalog.Series{ID: "s1", LibraryID: "shows", Title: "Show", Year: 2000, MatchStatus: catalog.MatchUnmatched}
	f.store.seriesOrder = append(f.store.seriesOrder, "s1")
	f.m.svc.providers = []Provider{tmdbSeriesProvider(&SeriesInfo{ExternalID: "1", Title: "Show", Year: 2000}, nil)}

	started, err := f.m.StartSeries(context.Background(), "shows")
	if err != nil {
		t.Fatal(err)
	}
	job := f.waitDone(started.ID)
	if job.State != jobs.StateSucceeded || job.Result.Matched != 1 || job.Progress.Total != 1 {
		t.Errorf("job = %+v", job)
	}
}

func TestManagerStartLibraryDispatchesOnKind(t *testing.T) {
	f := newManagerFixture(t, nil, 2)

	movies, err := f.m.StartLibrary(context.Background(), "lib1")
	if err != nil {
		t.Fatal(err)
	}
	if movies.State != jobs.StateRunning || movies.LibraryID != "lib1" {
		t.Errorf("StartLibrary of a movies library = %+v", movies)
	}
	if job := f.waitDone(movies.ID); job.State != jobs.StateSucceeded || job.Result.Unmatched != 2 {
		t.Errorf("movie refresh job = %+v", job)
	}

	f.store.series["s1"] = catalog.Series{ID: "s1", LibraryID: "shows", Title: "Show", Year: 2000, MatchStatus: catalog.MatchUnmatched}
	f.store.seriesOrder = append(f.store.seriesOrder, "s1")
	f.m.svc.providers = []Provider{tmdbSeriesProvider(&SeriesInfo{ExternalID: "1", Title: "Show", Year: 2000}, nil)}

	shows, err := f.m.StartLibrary(context.Background(), "shows")
	if err != nil {
		t.Fatal(err)
	}
	if job := f.waitDone(shows.ID); job.State != jobs.StateSucceeded || job.Result.Matched != 1 || job.Progress.Total != 1 {
		t.Errorf("series refresh job = %+v", job)
	}
}

func TestManagerStartLibraryRejectsBadLibraries(t *testing.T) {
	f := newManagerFixture(t, nil, 0)
	if _, err := f.m.StartLibrary(context.Background(), "music"); !errors.Is(err, ErrUnsupportedLibrary) {
		t.Errorf("StartLibrary of an unsupported library err = %v, want ErrUnsupportedLibrary", err)
	}
	if _, err := f.m.StartLibrary(context.Background(), "nope"); !errors.Is(err, catalog.ErrNotFound) {
		t.Errorf("StartLibrary of an unknown library err = %v, want ErrNotFound", err)
	}
}

func TestManagerStartLibraryReportsRunningJob(t *testing.T) {
	gate := make(chan struct{})
	f := newManagerFixture(t, gate, 2)

	first, err := f.m.StartLibrary(context.Background(), "lib1")
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "progress to be reported", func() bool {
		j, _ := f.m.Get(first.ID)
		return j.Progress.Total == 2
	})
	dup, err := f.m.StartLibrary(context.Background(), "lib1")
	if !errors.Is(err, ErrAlreadyRunning) || dup.ID != first.ID {
		t.Errorf("second StartLibrary = %+v, %v; want the running job and ErrAlreadyRunning", dup, err)
	}
	close(gate)
	f.waitDone(first.ID)
}

func TestManagerLogsMetadataOutcomes(t *testing.T) {
	f := newManagerFixture(t, nil, 2)
	started, err := f.m.Start(context.Background(), "lib1")
	if err != nil {
		t.Fatal(err)
	}
	if job := f.waitDone(started.ID); job.Result.Unmatched != 2 {
		t.Fatalf("result = %+v, want two unmatched movies", job.Result)
	}

	page, ok := f.runner.Logs(started.ID, 0, 100)
	if !ok {
		t.Fatal("no log for the finished refresh")
	}
	counts := map[string]int{}
	for _, e := range page.Items {
		counts[e.Message]++
	}
	if counts["metadata: no match"] != 2 || counts["metadata: finished"] != 1 {
		t.Errorf("log messages = %v", counts)
	}
	summary := page.Items[len(page.Items)-1]
	if summary.Message != "metadata: finished" || summary.Fields["unmatched"] != int64(2) ||
		summary.Fields["matched"] != int64(0) || summary.Fields["skipped"] != int64(0) {
		t.Errorf("summary = %+v", summary)
	}
}

func TestManagerOnlySeesMetadataJobs(t *testing.T) {
	f := newManagerFixture(t, nil, 0)
	release := make(chan struct{})
	other, err := f.runner.Start("scan", "lib1", func(context.Context, func(any)) (any, error) {
		<-release
		return nil, nil
	})
	if err != nil {
		t.Fatal(err)
	}
	defer close(release)

	if _, ok := f.m.Get(other.ID); ok {
		t.Error("Get returned a job that is not a metadata refresh")
	}
	if f.m.Cancel(other.ID) {
		t.Error("Cancel stopped a job that is not a metadata refresh")
	}
	if _, ok := f.m.Latest("lib1"); ok {
		t.Error("Latest returned a job that is not a metadata refresh")
	}
	if _, err := f.m.Start(context.Background(), "lib1"); err != nil {
		t.Errorf("a running scan blocked a metadata refresh: %v", err)
	}
}

func TestManagerAfterRunnerClosed(t *testing.T) {
	f := newManagerFixture(t, nil, 0)
	f.runner.Close()
	if _, err := f.m.Start(context.Background(), "lib1"); !errors.Is(err, jobs.ErrClosed) {
		t.Errorf("Start on a closed runner err = %v, want jobs.ErrClosed", err)
	}
}

func TestResultJSONListsAreNeverNull(t *testing.T) {
	b, err := json.Marshal(Result{})
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(string(b), `"errors":[]`) {
		t.Errorf("empty Result = %s, want errors as []", b)
	}
}
