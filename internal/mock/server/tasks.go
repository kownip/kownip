package server

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"sort"
	"sync"
	"sync/atomic"
	"time"

	"github.com/kownip/moss/internal/admin/jobsapi"
	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/catalog/metadata"
	"github.com/kownip/moss/internal/catalog/metadata/tmdb/tmdbstub"
	"github.com/kownip/moss/internal/catalog/scan"
	"github.com/kownip/moss/internal/catalog/search"
	"github.com/kownip/moss/internal/mock/fixtures"
	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/db"
	"github.com/kownip/moss/internal/platform/identity"
	"github.com/kownip/moss/internal/platform/tasks"
)

// The mock runs fake task handlers on the real scheduler (internal/platform/
// tasks) over an in-memory SQLite database, and serves the job, task and queue
// routes with the real handlers (internal/admin/jobsapi). Priority, promotion,
// preemption, retries, lanes, the stored job log and the live log stream
// therefore behave as they do in moss. Only the work is fake: it sleeps, writes
// a few log lines and reports progress. See docs/task-scheduler.md (Q27).

const (
	// walkSteps is how many directories a fake walk visits.
	walkSteps = 5
	// maxFakeFiles bounds the fake files of one library, and so the probe tasks
	// of one scan.
	maxFakeFiles = 24
	// maxFakeTitles bounds the tasks of one library metadata job.
	maxFakeTitles = 60
	// handOffTitles is how many titles a first scan hands to metadata.
	handOffTitles = 12
	// touchedEvery marks every nth file of a library as changed on disk at each
	// rescan, so a rescan always has some probing to do.
	touchedEvery = 8
	// retryDelay is the fake kinds' backoff. A real kind waits minutes.
	retryDelay = 300 * time.Millisecond
	// lanePause is how long the lanes of a kind pause when its provider is
	// down (the scheduler's default is three minutes).
	lanePause = 20 * time.Second
	// fastDelay is the step time of the seeded history, which runs at once.
	fastDelay = 5 * time.Millisecond
)

// pace is how long the fake work takes. A scenario sets the defaults and
// POST /__mock/pace changes them for work that starts afterwards.
type pace struct {
	walk, task, reindex time.Duration
}

var defaultPace = pace{walk: 1500 * time.Millisecond, task: 400 * time.Millisecond, reindex: 3 * time.Second}

// failRule makes matching tasks fail. Empty fields match anything; Remaining is
// how many more times it fires, -1 for always.
type failRule struct {
	Kind      string `json:"kind,omitempty"`
	Key       string `json:"key,omitempty"`
	TaskID    string `json:"task_id,omitempty"`
	Remaining int    `json:"remaining"`
	Permanent bool   `json:"permanent"`
	Message   string `json:"message"`
}

func (r failRule) matches(t tasks.Task) bool {
	return (r.Kind == "" || r.Kind == t.Kind) && (r.Key == "" || r.Key == t.Key) && (r.TaskID == "" || r.TaskID == t.ID)
}

// mockFile is a fake file of a library: what the fake walk "finds" and the fake
// probe "probes".
type mockFile struct {
	ID, LibraryID, Path string
	Size                int64
	Version             int
	ProbedAt            time.Time
	seen                bool
}

func (f *mockFile) catalog() catalog.VideoFile {
	return catalog.VideoFile{ID: f.ID, LibraryID: f.LibraryID, RelPath: f.Path, Size: f.Size,
		Version: fmt.Sprint(f.Version), ProbedAt: f.ProbedAt}
}

// backend is one scenario's scheduler, database and job routes. A scenario
// switch builds a new one and closes the old one.
type backend struct {
	srv   *Server
	state *fixtures.State
	db    *sql.DB
	sched *tasks.Scheduler
	jobs  *jobsapi.Handler
	mux   *api.Mux
	stop  func()

	// behaviour the scenario fixes
	probesFail   bool // every probe fails, permanently
	providerDown bool // metadata tasks find the provider unavailable
	diskLimit    int  // disk lane capacity the governor allows; 0 means the configured size

	sizes atomic.Pointer[tasks.LaneSizes]

	mu    sync.Mutex // guards the fields below
	pace  pace
	rules []failRule
	files map[string]*mockFile
}

type tasksGovernor struct{ b *backend }

// Capacity is the one rule the mock governor knows: while many streams play,
// the disk lane drops to the scenario's limit (Q29, option b).
func (g tasksGovernor) Capacity(lane string, configured int) int {
	if lane == tasks.LaneDisk && g.b.diskLimit > 0 {
		return min(configured, g.b.diskLimit)
	}
	return configured
}

func newBackend(srv *Server, state *fixtures.State, sc scenario) (*backend, error) {
	database, err := db.Open(config.Config{DBDriver: "sqlite", DBDSN: ":memory:"})
	if err != nil {
		return nil, fmt.Errorf("mock: open task database: %w", err)
	}
	if err := db.Migrate(context.Background(), database); err != nil {
		_ = database.Close()
		return nil, fmt.Errorf("mock: migrate task database: %w", err)
	}
	b := &backend{
		srv: srv, state: state, db: database,
		probesFail: sc.probesFail, providerDown: sc.providerDown, diskLimit: sc.diskLimit,
		pace:  defaultPace,
		files: map[string]*mockFile{},
	}
	if sc.pace != nil {
		b.pace = *sc.pace
	}
	log := srv.log
	if log == nil {
		log = slog.New(slog.DiscardHandler)
	}
	b.sched = tasks.New(tasks.Options{
		Store:     tasks.NewStore(database),
		Governor:  tasksGovernor{b},
		Sizes:     func() tasks.LaneSizes { return *b.sizes.Load() },
		Logger:    log,
		LanePause: lanePause,
	})
	b.sizes.Store(&tasks.LaneSizes{})
	b.register()

	b.jobs = jobsapi.New(b.sched, log).
		WithScans(scanStarter{b}).
		WithMetadata(metadataStarter{b}).
		WithReindex(reindexStarter{b}).
		WithTitles(mockTitles{b}).
		WithLibraries(mockLibraries{b})
	b.mux = api.NewMux()
	b.jobs.Routes(b.mux)

	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() {
		defer close(done)
		if err := b.sched.Run(ctx); err != nil {
			log.Error("mock: task scheduler stopped", "error", err)
		}
	}()
	var once sync.Once
	b.stop = func() {
		once.Do(func() {
			cancel()
			b.sched.Close()
			<-done
			_ = database.Close()
		})
	}
	if sc.seedHistory {
		b.seedHistory(sc.backlog)
	}
	return b, nil
}

// setSizes applies the lane sizes in a settings snapshot (MOSS_TASK_*_SLOTS).
func (b *backend) setSizes(resolved []config.Resolved) {
	var z tasks.LaneSizes
	for _, r := range resolved {
		switch r.Key {
		case "MOSS_TASK_WORKERS":
			z.Workers = r.Value.Integer
		case "MOSS_TASK_DISK_SLOTS":
			z.Disk = r.Value.Integer
		case "MOSS_TASK_CPU_SLOTS":
			z.CPU = r.Value.Integer
		case "MOSS_TASK_TMDB_SLOTS":
			z.TMDB = r.Value.Integer
		}
	}
	b.sizes.Store(&z)
	b.sched.Wake()
}

// seedHistory runs quick scans of every other library so the job list is not
// empty, as the old fixtures' completed jobs did. With backlog it also queues a
// scan of every library at mixed priorities and an index rebuild, so the queue
// has something to show while streams hold the disk.
func (b *backend) seedHistory(backlog bool) {
	ctx := context.Background()
	for i, lib := range b.state.Libraries {
		if i%2 == 0 {
			_, _, _ = b.startScan(ctx, lib.ID, tasks.PriorityNormal, "", true)
		}
	}
	if b.providerDown && len(b.state.Libraries) > 0 {
		// The refresh the provider outage is holding up.
		_, _, _ = b.startMetadata(ctx, b.state.Libraries[0].ID, tasks.PriorityNormal, "")
	}
	if !backlog {
		return
	}
	levels := []tasks.Priority{tasks.PriorityBackground, tasks.PriorityNormal, tasks.PriorityRequested, tasks.PriorityIdle}
	for i, lib := range b.state.Libraries {
		if i%2 == 1 {
			_, _, _ = b.startScan(ctx, lib.ID, levels[i%len(levels)], "", false)
		}
	}
	_, _, _ = b.sched.StartJob(ctx, tasks.NewJob{Kind: search.JobKind, Key: search.JobKey, Priority: tasks.PriorityBackground},
		tasks.NewTask{Kind: search.KindReindex, Key: search.JobKey})
}

// --- fake handlers ---------------------------------------------------------------

func (b *backend) register() {
	b.sched.Register(tasks.Kind{
		Name: scan.KindWalk, Handle: b.walk, Lanes: []string{tasks.LaneDisk}, Preemptible: true,
	})
	b.sched.Register(tasks.Kind{
		Name: scan.KindProbe, Handle: b.probe, Lanes: []string{tasks.LaneDisk}, SkipIfFailed: true,
		MaxAttempts: 2, Backoff: tasks.Steps(retryDelay),
	})
	for _, name := range []string{metadata.KindMovie, metadata.KindSeries} {
		b.sched.Register(tasks.Kind{
			Name: name, Handle: b.metadata, Lanes: []string{tasks.LaneTMDB},
			MaxAttempts: 2, Backoff: tasks.Steps(retryDelay),
		})
	}
	b.sched.Register(tasks.Kind{Name: search.KindReindex, Handle: b.reindex, Preemptible: true})
}

// sleep waits d, or returns the context's error.
func sleep(ctx context.Context, d time.Duration) error {
	if d <= 0 {
		return ctx.Err()
	}
	t := time.NewTimer(d)
	defer t.Stop()
	select {
	case <-ctx.Done():
		return ctx.Err()
	case <-t.C:
		return nil
	}
}

func (b *backend) currentPace() pace {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.pace
}

// injected returns the error a failure rule gives t, or nil. A rule fires
// Remaining more times and is dropped when spent.
func (b *backend) injected(t tasks.Task) error {
	b.mu.Lock()
	defer b.mu.Unlock()
	for i := range b.rules {
		r := &b.rules[i]
		if !r.matches(t) {
			continue
		}
		err := errors.New(r.Message)
		perm := r.Permanent
		if r.Remaining > 0 {
			r.Remaining--
			if r.Remaining == 0 {
				b.rules = append(b.rules[:i], b.rules[i+1:]...)
			}
		}
		if perm {
			return tasks.Permanent(err)
		}
		return err
	}
	return nil
}

type walkPayload struct {
	LibraryID string `json:"library_id"`
	Fast      bool   `json:"fast,omitempty"`
}

type walkCheckpoint struct {
	Step                             int
	Found, Added, Updated, Unchanged int
	// Fresh is set once the walk found files it had not seen, so a resumed
	// walk still hands them to metadata.
	Fresh bool
}

// probePayload has the fields of the real probe payload, which the library file
// lists read, plus Fast.
type probePayload struct {
	FileID  string `json:"file_id"`
	Version string `json:"version"`
	Path    string `json:"path"`
	Fast    bool   `json:"fast,omitempty"`
}

func probeTask(f *mockFile, fast bool) tasks.NewTask {
	version := fmt.Sprint(f.Version)
	payload, _ := json.Marshal(probePayload{FileID: f.ID, Version: version, Path: f.Path, Fast: fast})
	return tasks.NewTask{Kind: scan.KindProbe, Key: f.ID + "@" + version, Payload: payload}
}

// libraryFiles returns the fake files of a library, creating them on first use.
func (b *backend) libraryFiles(lib fixtures.Library, n int) []*mockFile {
	b.mu.Lock()
	defer b.mu.Unlock()
	out := make([]*mockFile, 0, n)
	for i := 0; i < n; i++ {
		id := fmt.Sprintf("%s-file-%02d", lib.ID, i+1)
		f := b.files[id]
		if f == nil {
			f = &mockFile{ID: id, LibraryID: lib.ID, Version: 1, Size: int64(700+i*37) << 20,
				Path: fmt.Sprintf("Directory %d/Mock file %02d.mkv", i%walkSteps+1, i+1)}
			b.files[id] = f
		}
		out = append(out, f)
	}
	return out
}

func (b *backend) library(id string) (fixtures.Library, bool) {
	b.srv.mu.RLock()
	defer b.srv.mu.RUnlock()
	lib := b.state.LibraryByID[id]
	if lib == nil {
		return fixtures.Library{}, false
	}
	return *lib, true
}

func (b *backend) walk(ctx context.Context, t tasks.Task, rt tasks.Runtime) error {
	var p walkPayload
	_ = json.Unmarshal(t.Payload, &p)
	lib, ok := b.library(p.LibraryID)
	if !ok {
		return tasks.FatalToJob(errors.New("the library no longer exists"))
	}
	b.srv.mu.RLock()
	n := min(b.state.CountsFor(lib.ID).Files, maxFakeFiles)
	titles := b.titlesOf(lib, handOffTitles)
	b.srv.mu.RUnlock()
	files := b.libraryFiles(lib, n)

	var cp walkCheckpoint
	if raw := rt.Checkpoint(); len(raw) > 0 {
		_ = json.Unmarshal(raw, &cp)
	}
	job, err := b.sched.Store().GetJob(ctx, t.JobID)
	if err != nil {
		return err
	}
	delay := b.currentPace().walk / walkSteps
	if p.Fast {
		delay = fastDelay
	}
	log := rt.Logger()
	if cp.Step == 0 {
		log.Info("scan: walk started", "root", lib.RootPath)
	}
	for ; cp.Step < walkSteps; cp.Step++ {
		if err := sleep(ctx, delay); err != nil {
			return err
		}
		if cp.Step == 0 {
			if err := b.injected(t); err != nil {
				return err
			}
		}
		dir := fmt.Sprintf("Directory %d", cp.Step+1)
		var probes []tasks.NewTask
		b.mu.Lock()
		for i, f := range files {
			if i%walkSteps != cp.Step {
				continue
			}
			cp.Found++
			switch {
			case !f.seen:
				f.seen = true
				cp.Added++
				cp.Fresh = true
				probes = append(probes, probeTask(f, p.Fast))
			case f.ProbedAt.IsZero():
				cp.Updated++
				probes = append(probes, probeTask(f, p.Fast))
			case i%touchedEvery == 0:
				f.Version++
				f.ProbedAt = time.Time{}
				cp.Updated++
				probes = append(probes, probeTask(f, p.Fast))
			default:
				cp.Unchanged++
			}
		}
		b.mu.Unlock()
		if err := rt.Enqueue(ctx, probes...); err != nil {
			return err
		}
		log.Debug("scan: directory walked", "dir", dir, "probes", len(probes))
		rt.Report(scan.Progress{Phase: "walking", Found: cp.Found, Dir: dir})
		rt.SaveCheckpoint(cp)
	}
	if cp.Fresh && !p.Fast {
		if _, err := metadata.HandOff(ctx, rt, catalog.Library{ID: lib.ID, Kind: lib.Kind, AutoMetadata: lib.AutoMetadata},
			job.Priority, titles...); err != nil {
			log.Warn("scan: could not hand titles to the metadata job", "error", err.Error())
		}
	}
	res := scan.Result{Found: cp.Found, Added: cp.Added, Updated: cp.Updated, Unchanged: cp.Unchanged, Failed: []scan.FileError{}}
	rt.SetResult(func(json.RawMessage) any { return res })
	rt.Report(scan.Progress{Phase: "walked", Found: cp.Found})
	log.Info("scan: walk finished", "found", cp.Found, "added", cp.Added, "updated", cp.Updated, "unchanged", cp.Unchanged)

	b.srv.mu.Lock()
	if l := b.state.LibraryByID[lib.ID]; l != nil {
		now := time.Now().UTC()
		l.LastScanAt = &now
	}
	b.srv.mu.Unlock()
	return nil
}

func (b *backend) probe(ctx context.Context, t tasks.Task, rt tasks.Runtime) error {
	var p probePayload
	_ = json.Unmarshal(t.Payload, &p)
	d := b.currentPace().task
	if p.Fast {
		d = fastDelay
	}
	log := rt.Logger()
	log.Debug("probe: started", "path", p.Path)
	if err := sleep(ctx, d); err != nil {
		return err
	}
	if err := b.injected(t); err != nil {
		return err
	}
	if b.probesFail {
		return tasks.Permanent(errors.New("ffprobe: invalid data found when processing input"))
	}
	b.mu.Lock()
	if f := b.files[p.FileID]; f != nil && fmt.Sprint(f.Version) == p.Version {
		f.ProbedAt = time.Now().UTC()
	}
	b.mu.Unlock()
	log.Info("probe: file probed", "path", p.Path)
	return nil
}

func (b *backend) metadata(ctx context.Context, t tasks.Task, rt tasks.Runtime) error {
	log := rt.Logger()
	log.Debug("metadata: refresh started", "title", t.Key)
	if err := sleep(ctx, b.currentPace().task); err != nil {
		return err
	}
	if err := b.injected(t); err != nil {
		return err
	}
	if b.providerDown {
		return tasks.Unavailable(errors.New("tmdb: upstream returned 503"))
	}
	// A title the mock does not hold is done, as a deleted one is in moss.
	if !b.hasTitle(t.Key) {
		return nil
	}
	sum := 0
	for _, c := range []byte(t.Key) {
		sum += int(c)
	}
	rt.SetResult(func(prev json.RawMessage) any {
		var c metadata.Counts
		if len(prev) > 0 {
			_ = json.Unmarshal(prev, &c)
		}
		if sum%6 == 0 {
			c.Unmatched++
		} else {
			c.Matched++
		}
		return c
	})
	log.Info("metadata: title refreshed", "title", t.Key)
	return nil
}

func (b *backend) hasTitle(id string) bool {
	b.srv.mu.RLock()
	defer b.srv.mu.RUnlock()
	return b.state.MovieByID[id] != nil || b.state.SeriesByID[id] != nil
}

func (b *backend) reindex(ctx context.Context, t tasks.Task, rt tasks.Runtime) error {
	b.srv.mu.RLock()
	total := len(b.state.Libraries) + len(b.state.Movies) + len(b.state.Series) + len(b.state.EpisodeByID)
	b.srv.mu.RUnlock()
	const steps = 10
	delay := b.currentPace().reindex / steps
	last := search.Progress{Total: total}
	for i := 1; i <= steps; i++ {
		if err := sleep(ctx, delay); err != nil {
			return err
		}
		if i == 1 {
			if err := b.injected(t); err != nil {
				return err
			}
		}
		last.Done = total * i / steps
		rt.Report(last)
	}
	rt.SetResult(func(json.RawMessage) any { return last })
	rt.Logger().Info("search: index rebuilt", "entries", total)
	return nil
}

// --- starters --------------------------------------------------------------------

func notFound(what, id string) error {
	return fmt.Errorf("mock: %s %s: %w", what, id, catalog.ErrNotFound)
}

func (b *backend) startScan(ctx context.Context, libraryID string, p tasks.Priority, by string, fast bool) (tasks.Job, bool, error) {
	if _, ok := b.library(libraryID); !ok {
		return tasks.Job{}, false, notFound("library", libraryID)
	}
	payload, _ := json.Marshal(walkPayload{LibraryID: libraryID, Fast: fast})
	return b.sched.StartJob(ctx, tasks.NewJob{Kind: scan.JobKind, Key: libraryID, Priority: p, CreatedBy: by},
		tasks.NewTask{Kind: scan.KindWalk, Key: libraryID, Payload: payload})
}

func (b *backend) startMetadata(ctx context.Context, libraryID string, p tasks.Priority, by string) (tasks.Job, bool, error) {
	lib, ok := b.library(libraryID)
	if !ok {
		return tasks.Job{}, false, notFound("library", libraryID)
	}
	b.srv.mu.RLock()
	refs := b.titlesOf(lib, maxFakeTitles)
	b.srv.mu.RUnlock()
	var seed []tasks.NewTask
	for _, ref := range refs {
		nt, _ := mockTitleTask(ref)
		seed = append(seed, nt)
	}
	if len(seed) == 0 {
		// A job with no task would stay queued for good. One for a title that
		// does not exist is done at once, as in moss.
		seed = append(seed, tasks.NewTask{Kind: metadata.KindMovie, Key: "no-titles"})
	}
	return b.sched.StartJob(ctx, tasks.NewJob{Kind: metadata.JobKind, Key: libraryID, Priority: p, CreatedBy: by}, seed...)
}

func (b *backend) startReindex(ctx context.Context, p tasks.Priority, by string) (tasks.Job, bool, error) {
	return b.sched.StartJob(ctx, tasks.NewJob{Kind: search.JobKind, Key: search.JobKey, Priority: p, CreatedBy: by},
		tasks.NewTask{Kind: search.KindReindex, Key: search.JobKey})
}

// titlesOf lists up to n movies or series of a library. Callers hold srv.mu.
func (b *backend) titlesOf(lib fixtures.Library, n int) []metadata.TitleRef {
	var out []metadata.TitleRef
	if lib.Kind == "shows" {
		for _, s := range b.state.Series {
			if s.LibraryID == lib.ID && len(out) < n {
				out = append(out, metadata.TitleRef{Kind: catalog.OwnerSeries, ID: s.ID})
			}
		}
		return out
	}
	for _, m := range b.state.Movies {
		if m.LibraryID == lib.ID && len(out) < n {
			out = append(out, metadata.TitleRef{Kind: catalog.OwnerMovie, ID: m.ID})
		}
	}
	return out
}

func mockTitleTask(ref metadata.TitleRef) (tasks.NewTask, error) {
	switch ref.Kind {
	case catalog.OwnerMovie:
		return tasks.NewTask{Kind: metadata.KindMovie, Key: ref.ID}, nil
	case catalog.OwnerSeries:
		return tasks.NewTask{Kind: metadata.KindSeries, Key: ref.ID}, nil
	}
	return tasks.NewTask{}, fmt.Errorf("mock: unknown owner kind %q", ref.Kind)
}

type scanStarter struct{ b *backend }

func (s scanStarter) Start(ctx context.Context, libraryID, createdBy string) (tasks.Job, bool, error) {
	return s.b.startScan(ctx, libraryID, tasks.PriorityRequested, createdBy, false)
}

type metadataStarter struct{ b *backend }

func (m metadataStarter) StartLibrary(ctx context.Context, libraryID string, p tasks.Priority, createdBy string) (tasks.Job, bool, error) {
	return m.b.startMetadata(ctx, libraryID, p, createdBy)
}

func (m metadataStarter) RefreshTitle(ctx context.Context, ref metadata.TitleRef) error {
	nt, err := mockTitleTask(ref)
	if err != nil {
		return err
	}
	return m.b.sched.Enqueue(ctx, tasks.PriorityRequested, nt)
}

type reindexStarter struct{ b *backend }

func (r reindexStarter) Start(ctx context.Context, createdBy string) (tasks.Job, bool, error) {
	return r.b.startReindex(ctx, tasks.PriorityRequested, createdBy)
}

// mockTitles answers the per-title refresh over the discovery titles the mock
// serves: each is held by the first movie of the fixtures, when there is one.
type mockTitles struct{ b *backend }

// Local metadata IDs are distinct from provider and discovery IDs.
func mockMetadataID(kind, ownerID string) string { return "mock-" + kind + "-" + ownerID }

func (m mockTitles) GetTitleMetadata(_ context.Context, id string) (catalog.TitleMetadata, error) {
	links, err := m.TitleLinks(context.Background(), id)
	if err != nil {
		return catalog.TitleMetadata{}, err
	}
	if len(links) > 0 {
		return catalog.TitleMetadata{ID: id}, nil
	}
	for _, raw := range tmdbstub.Default() {
		if discoveryID(raw) == id {
			return catalog.TitleMetadata{ID: id}, nil
		}
	}
	return catalog.TitleMetadata{}, catalog.ErrNotFound
}

func (m mockTitles) TitleLinks(_ context.Context, id string) ([]catalog.TitleLink, error) {
	m.b.srv.mu.RLock()
	defer m.b.srv.mu.RUnlock()
	var links []catalog.TitleLink
	for _, mv := range m.b.state.Movies {
		if mockMetadataID("movie", mv.ID) == id {
			links = append(links, catalog.TitleLink{OwnerKind: catalog.OwnerMovie, OwnerID: mv.ID, LibraryID: mv.LibraryID})
		}
	}
	for _, ser := range m.b.state.Series {
		if mockMetadataID("series", ser.ID) == id {
			links = append(links, catalog.TitleLink{OwnerKind: catalog.OwnerSeries, OwnerID: ser.ID, LibraryID: ser.LibraryID})
		}
	}
	return links, nil
}

// mockLibraries serves the library file lists from the fake files the walks
// made.
type mockLibraries struct{ b *backend }

func (m mockLibraries) GetLibrary(_ context.Context, id string) (catalog.Library, error) {
	lib, ok := m.b.library(id)
	if !ok {
		return catalog.Library{}, catalog.ErrNotFound
	}
	return catalog.Library{ID: lib.ID, Name: lib.Name, Kind: lib.Kind, RootPath: lib.RootPath, AutoMetadata: lib.AutoMetadata}, nil
}

func (m mockLibraries) GetVideoFile(_ context.Context, id string) (catalog.VideoFile, error) {
	m.b.mu.Lock()
	defer m.b.mu.Unlock()
	f := m.b.files[id]
	if f == nil {
		return catalog.VideoFile{}, catalog.ErrNotFound
	}
	return f.catalog(), nil
}

func (m mockLibraries) UnprobedFiles(_ context.Context, libraryID, after string, limit int) ([]catalog.VideoFile, int, error) {
	m.b.mu.Lock()
	defer m.b.mu.Unlock()
	var all []catalog.VideoFile
	for _, f := range m.b.files {
		if f.LibraryID == libraryID && f.seen && f.ProbedAt.IsZero() {
			all = append(all, f.catalog())
		}
	}
	sort.Slice(all, func(i, j int) bool { return all[i].RelPath < all[j].RelPath })
	var out []catalog.VideoFile
	for _, f := range all {
		if f.RelPath > after && len(out) < limit {
			out = append(out, f)
		}
	}
	return out, len(all), nil
}

// --- server glue -----------------------------------------------------------------

// backendNow returns the current scenario's backend.
func (s *Server) backendNow() *backend {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return s.be
}

// registerJobRoutes registers the patterns jobsapi serves, each forwarding to
// the current backend's handler, so a scenario switch swaps the scheduler
// without touching the router.
func (s *Server) registerJobRoutes(r api.Router) {
	for _, pattern := range s.backendNow().mux.Routes() {
		r.Handle(pattern, http.HandlerFunc(s.serveJobs))
	}
}

func (s *Server) serveJobs(w http.ResponseWriter, r *http.Request) {
	u, ok := s.viewer(r)
	if !ok {
		api.WriteError(w, nil, api.Errorf(http.StatusUnauthorized, "unauthenticated", "sign in required"))
		return
	}
	if !u.IsAdmin {
		api.WriteError(w, nil, api.Errorf(http.StatusForbidden, "forbidden", "administrator access required"))
		return
	}
	r = r.WithContext(identity.WithUser(r.Context(),
		identity.User{ID: u.ID, Username: u.Username, DisplayName: u.DisplayName, IsAdmin: u.IsAdmin}))
	s.backendNow().mux.ServeHTTP(w, r)
}

// Close stops the task scheduler and every running fake task. It is safe to
// call more than once.
func (s *Server) Close() {
	if be := s.backendNow(); be != nil {
		be.stop()
	}
}

// busyLocked reports whether a scan or metadata job is active for the library.
// Callers hold s.mu.
func (s *Server) busyLocked(libraryID string) bool {
	for _, kind := range []string{scan.JobKind, metadata.JobKind} {
		if _, active, err := s.be.sched.Store().ActiveJob(context.Background(), kind, libraryID); err != nil || active {
			return true
		}
	}
	return false
}
