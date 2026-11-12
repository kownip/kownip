package metadata

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/tasks"
)

// Job and task kinds (docs/task-scheduler.md, "Kinds in this phase").
const (
	JobKind     = "metadata"         // the library's metadata job; key is the library id
	KindMovie   = "metadata.movie"   // one movie; key is the movie id
	KindSeries  = "metadata.series"  // one series with its seasons and episodes; key is the series id
	KindChanges = "metadata.changes" // reads a provider's changes feed; key is the provider name
	changesKey  = "changes:"         // job key prefix of the timed refresh
	syncScope   = "changes"          // provider_sync scope of the feed
	taskTimeout = 2 * time.Minute    // provisional, measured in task 16.9 (Q16)
	changesPage = 500                // children enqueued per call
	defaultTick = 24 * time.Hour     // how often RunTimed starts a refresh
)

// metadataBackoff is the retry policy of the metadata kinds (Q20): 3 attempts
// (the kinds' default budget), the first retry 5 minutes after the first
// failure and the second 1 hour after the second one, keeping the task's level.
var metadataBackoff = tasks.Steps(5*time.Minute, time.Hour)

// Deps are what Register needs besides the service.
type Deps struct {
	// Feeds are the providers with a changes feed, for the timed refresh.
	Feeds []ChangesProvider
	// Clock is the time source; nil means the real one. Use the scheduler's
	// clock so tests drive both.
	Clock tasks.Clock
}

// Tasks runs metadata on the task scheduler. Register returns it.
type Tasks struct {
	svc   *Service
	sched *tasks.Scheduler
	feeds []ChangesProvider
	clock tasks.Clock
}

// Register adds the metadata kinds to s and returns the handle the app and the
// scan use to start jobs. Call it before s.Run.
func Register(s *tasks.Scheduler, svc *Service, d Deps) *Tasks {
	m := &Tasks{svc: svc, sched: s, feeds: d.Feeds, clock: d.Clock}
	if m.clock == nil {
		m.clock = wallClock{}
	}
	for _, k := range []struct {
		name   string
		handle func(context.Context, string) (Outcome, error)
	}{
		{KindMovie, svc.RefreshMovie},
		{KindSeries, svc.RefreshSeries},
	} {
		handle := k.handle
		s.Register(tasks.Kind{
			Name:    k.name,
			Lanes:   []string{tasks.LaneTMDB},
			Timeout: taskTimeout,
			Backoff: metadataBackoff,
			Handle: func(ctx context.Context, t tasks.Task, rt tasks.Runtime) error {
				return refreshTask(ctx, t, rt, handle)
			},
		})
	}
	s.Register(tasks.Kind{
		Name:    KindChanges,
		Lanes:   []string{tasks.LaneTMDB},
		Timeout: taskTimeout,
		Backoff: metadataBackoff,
		Handle:  m.changes,
	})
	return m
}

// Counts is the metadata job result: how the finished tasks ended. Failed
// tasks are counted by the job itself.
type Counts struct {
	Matched   int `json:"matched"`
	Unmatched int `json:"unmatched"`
	Skipped   int `json:"skipped"`
	// Changed is set by the timed refresh: titles the feed named that moss holds.
	Changed int `json:"changed,omitempty"`
}

func addCounts(rt tasks.Runtime, f func(*Counts)) {
	rt.SetResult(func(prev json.RawMessage) any {
		var c Counts
		if len(prev) > 0 {
			_ = json.Unmarshal(prev, &c)
		}
		f(&c)
		return c
	})
}

// refreshTask is the handler of both title kinds: refresh the title whose id is
// the task key.
func refreshTask(ctx context.Context, t tasks.Task, rt tasks.Runtime, refresh func(context.Context, string) (Outcome, error)) error {
	out, err := refresh(WithTaskTraffic(ctx), t.Key)
	if err != nil {
		if ctx.Err() != nil {
			return err // the worker reads the cancel cause
		}
		return classify(err)
	}
	addCounts(rt, func(c *Counts) {
		switch out {
		case OutcomeMatched:
			c.Matched++
		case OutcomeUnmatched:
			c.Unmatched++
		default:
			c.Skipped++
		}
	})
	return nil
}

// classify maps a service error to the scheduler's outcomes: a title that no
// longer exists is done, a provider outage pauses the lane, an invalid id never
// succeeds, anything else is retried per the kind.
func classify(err error) error {
	switch {
	case errors.Is(err, catalog.ErrNotFound):
		return nil
	case errors.Is(err, ErrUnavailable):
		return tasks.Unavailable(err)
	default:
		return err
	}
}

// TitleRef names a title by owner kind (catalog.OwnerMovie or OwnerSeries) and id.
type TitleRef struct {
	Kind string
	ID   string
}

func (r TitleRef) task() (tasks.NewTask, error) {
	switch r.Kind {
	case catalog.OwnerMovie:
		return tasks.NewTask{Kind: KindMovie, Key: r.ID}, nil
	case catalog.OwnerSeries:
		return tasks.NewTask{Kind: KindSeries, Key: r.ID}, nil
	}
	return tasks.NewTask{}, fmt.Errorf("metadata: unknown owner kind %q", r.Kind)
}

func newTasks(refs []TitleRef) ([]tasks.NewTask, error) {
	out := make([]tasks.NewTask, 0, len(refs))
	for _, r := range refs {
		nt, err := r.task()
		if err != nil {
			return nil, err
		}
		out = append(out, nt)
	}
	return out, nil
}

// HandOff is how a scan passes titles to metadata: it enqueues one task per
// title into the library's metadata job (started, or joined and raised to p when
// active), unless the library's automatic-lookup switch is off (Q17, Q18). It
// returns the number of titles handed over. p is the priority of the scan job.
func HandOff(ctx context.Context, rt tasks.Runtime, lib catalog.Library, p tasks.Priority, titles ...TitleRef) (int, error) {
	if !lib.AutoMetadata || len(titles) == 0 {
		return 0, nil
	}
	nts, err := newTasks(titles)
	if err != nil {
		return 0, err
	}
	if err := rt.EnqueueInto(ctx, tasks.JobSpec{Kind: JobKind, Key: lib.ID, Priority: p}, nts...); err != nil {
		return 0, err
	}
	return len(nts), nil
}

// StartLibrary starts the library's metadata job with one task per title that
// is not a manual match, or joins and raises the active one (Q12). The admin
// "refresh metadata" button calls it at PriorityRequested: matched titles are
// fetched again, so it is the full pass (Q23). It ignores the automatic-lookup
// switch, which only gates the scan's handoff.
func (m *Tasks) StartLibrary(ctx context.Context, libraryID string, p tasks.Priority, createdBy string) (job tasks.Job, promoted bool, err error) {
	lib, err := m.svc.store.GetLibrary(ctx, libraryID)
	if err != nil {
		return tasks.Job{}, false, fmt.Errorf("metadata: get library: %w", err)
	}
	var refs []TitleRef
	switch lib.Kind {
	case catalog.KindShows:
		series, err := m.svc.store.ListSeries(ctx, libraryID)
		if err != nil {
			return tasks.Job{}, false, fmt.Errorf("metadata: list series: %w", err)
		}
		for _, s := range series {
			if s.MatchStatus != catalog.MatchManual {
				refs = append(refs, TitleRef{catalog.OwnerSeries, s.ID})
			}
		}
	default:
		movies, err := m.svc.store.ListMovies(ctx, libraryID)
		if err != nil {
			return tasks.Job{}, false, fmt.Errorf("metadata: list movies: %w", err)
		}
		for _, mv := range movies {
			if mv.MatchStatus != catalog.MatchManual {
				refs = append(refs, TitleRef{catalog.OwnerMovie, mv.ID})
			}
		}
	}
	seed, err := newTasks(refs)
	if err != nil {
		return tasks.Job{}, false, err
	}
	return m.sched.StartJob(ctx, tasks.JobSpec{Kind: JobKind, Key: libraryID, Priority: p, CreatedBy: createdBy}, seed...)
}

// EnqueueCreditsBackfill starts persistent background jobs for libraries that
// existed when credits storage was installed. It is safe to retry after a
// crash: the scheduler joins an existing job with the same key.
func (m *Tasks) EnqueueCreditsBackfill(ctx context.Context) error {
	store, ok := m.svc.store.(interface {
		CreditsBackfillLibraries(context.Context) ([]string, error)
		CompleteCreditsBackfillEnqueue(context.Context, string) error
	})
	if !ok {
		return fmt.Errorf("metadata: credits backfill store unavailable")
	}
	ids, err := store.CreditsBackfillLibraries(ctx)
	if err != nil {
		return err
	}
	for _, id := range ids {
		lib, err := m.svc.store.GetLibrary(ctx, id)
		if errors.Is(err, catalog.ErrNotFound) {
			continue
		}
		if err != nil {
			return err
		}
		var refs []TitleRef
		if lib.Kind == catalog.KindShows {
			series, err := m.svc.store.ListSeries(ctx, id)
			if err != nil {
				return err
			}
			for _, s := range series {
				if s.MatchStatus != catalog.MatchManual {
					refs = append(refs, TitleRef{catalog.OwnerSeries, s.ID})
				}
			}
		} else {
			movies, err := m.svc.store.ListMovies(ctx, id)
			if err != nil {
				return err
			}
			for _, mv := range movies {
				if mv.MatchStatus != catalog.MatchManual {
					refs = append(refs, TitleRef{catalog.OwnerMovie, mv.ID})
				}
			}
		}
		seed, err := newTasks(refs)
		if err != nil {
			return err
		}
		if _, _, err := m.sched.StartJob(ctx, tasks.JobSpec{Kind: JobKind, Key: "credits-backfill:" + id, Priority: tasks.PriorityBackground}, seed...); err != nil {
			return fmt.Errorf("metadata: enqueue credits backfill %s: %w", id, err)
		}
		if err := store.CompleteCreditsBackfillEnqueue(ctx, id); err != nil {
			return fmt.Errorf("metadata: record credits backfill %s: %w", id, err)
		}
	}
	return nil
}

// RefreshTitle is the per-title refresh: one standalone task at PriorityRequested
// (Q23). A task already pending or running for the title is raised, not doubled.
func (m *Tasks) RefreshTitle(ctx context.Context, ref TitleRef) error {
	nt, err := ref.task()
	if err != nil {
		return err
	}
	return m.sched.Enqueue(ctx, tasks.PriorityRequested, nt)
}

// StartChanges starts the timed refresh for one provider's feed: a job of one
// metadata.changes task. The feed task asks what changed since its last run and
// enqueues only the titles moss holds (Q23). Called by RunTimed at
// PriorityNormal; an admin may call it too.
func (m *Tasks) StartChanges(ctx context.Context, provider string, p tasks.Priority) (tasks.Job, bool, error) {
	return m.sched.StartJob(ctx, tasks.JobSpec{Kind: JobKind, Key: changesKey + provider, Priority: p},
		tasks.NewTask{Kind: KindChanges, Key: provider})
}

// RunTimed starts the timed refresh of every feed, now and then every `every`
// (default 24 hours), until ctx ends. The first run of a feed only records
// "now", so starting it at boot is cheap.
func (m *Tasks) RunTimed(ctx context.Context, every time.Duration) {
	if every <= 0 {
		every = defaultTick
	}
	for {
		for _, f := range m.feeds {
			_, _, _ = m.StartChanges(ctx, f.Name(), tasks.PriorityNormal)
		}
		fired := make(chan struct{})
		stop := m.clock.At(m.clock.Now().Add(every), func() { close(fired) })
		select {
		case <-ctx.Done():
			stop()
			return
		case <-fired:
		}
	}
}

func (m *Tasks) feed(name string) ChangesProvider {
	for _, f := range m.feeds {
		if f.Name() == name {
			return f
		}
	}
	return nil
}

// changes is the handler of metadata.changes.
func (m *Tasks) changes(ctx context.Context, t tasks.Task, rt tasks.Runtime) error {
	feed := m.feed(t.Key)
	if feed == nil {
		return tasks.Permanent(fmt.Errorf("metadata: no changes feed for provider %q", t.Key))
	}
	st := m.svc.store
	now := m.clock.Now()
	last, ok, err := st.ProviderSyncAt(ctx, feed.Name(), syncScope)
	if err != nil {
		return err
	}
	if !ok { // first run: nothing to compare with, only note the time
		return st.SetProviderSyncAt(ctx, feed.Name(), syncScope, now)
	}
	since := last
	if window := feed.ChangesWindow(); now.Sub(last) > window {
		rt.Warn(fmt.Sprintf("last %s refresh was %s ago, beyond the provider's %s change window; "+
			"changes may have been missed, run a full refresh of the libraries to catch up",
			feed.Name(), now.Sub(last).Round(time.Hour), window))
		since = now.Add(-window)
	}

	tctx := WithTaskTraffic(ctx)
	var refs []TitleRef
	for _, f := range []struct {
		ownerKind string
		fetch     func(context.Context, time.Time, time.Time) ([]string, error)
	}{
		{catalog.OwnerMovie, feed.MovieChanges},
		{catalog.OwnerSeries, feed.SeriesChanges},
	} {
		ids, err := f.fetch(tctx, since, now)
		switch {
		case errors.Is(err, ErrNotConfigured):
			return nil // no key: nothing to ask, and the time stays put
		case err != nil:
			if ctx.Err() != nil {
				return err
			}
			return classify(err)
		}
		for _, id := range ids {
			owner, err := st.FindByExternalID(ctx, f.ownerKind, feed.Name(), id)
			if errors.Is(err, catalog.ErrNotFound) {
				continue // a title moss does not hold
			}
			if err != nil {
				return err
			}
			refs = append(refs, TitleRef{f.ownerKind, owner})
		}
	}
	total := len(refs)
	for len(refs) > 0 {
		n := min(len(refs), changesPage)
		nts, err := newTasks(refs[:n])
		if err != nil {
			return err
		}
		if err := rt.Enqueue(ctx, nts...); err != nil {
			return err
		}
		refs = refs[n:]
	}
	addCounts(rt, func(c *Counts) { c.Changed += total })
	return st.SetProviderSyncAt(ctx, feed.Name(), syncScope, now)
}

type wallClock struct{}

func (wallClock) Now() time.Time { return time.Now() }
func (wallClock) At(t time.Time, f func()) func() bool {
	return time.AfterFunc(time.Until(t), f).Stop
}
