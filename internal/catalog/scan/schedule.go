package scan

import (
	"context"
	"errors"
	"log/slog"
	"sync"
	"time"

	"github.com/kownip/moss/internal/catalog"
)

// DefaultTick is how often the scheduler checks for libraries that are due.
const DefaultTick = 30 * time.Second

// LibraryLister lists the libraries the scheduler considers.
type LibraryLister interface {
	ListLibraries(ctx context.Context) ([]catalog.Library, error)
}

// ScanStarter starts a scan for one library. Manager satisfies it.
type ScanStarter interface {
	Start(ctx context.Context, libraryID string) (Job, error)
}

// Scheduler starts scans of libraries whose scan interval has elapsed.
// Metadata refreshes are not scheduled; those stay manual.
type Scheduler struct {
	store   LibraryLister
	starter ScanStarter
	log     *slog.Logger

	Tick time.Duration    // how often due libraries are checked
	Now  func() time.Time // clock; time.Now when nil
}

func NewScheduler(store LibraryLister, starter ScanStarter, log *slog.Logger) *Scheduler {
	if log == nil {
		log = slog.Default()
	}
	return &Scheduler{store: store, starter: starter, log: log, Tick: DefaultTick, Now: time.Now}
}

// Run checks for due libraries every Tick and blocks until ctx is cancelled.
func (s *Scheduler) Run(ctx context.Context) {
	tick := s.Tick
	if tick <= 0 {
		tick = DefaultTick
	}
	ticker := time.NewTicker(tick)
	defer ticker.Stop()

	for {
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
			s.scanDue(ctx)
		}
	}
}

// Start runs the scheduler in a goroutine. The returned func stops it and
// waits for the goroutine to exit.
func (s *Scheduler) Start(ctx context.Context) (stop func()) {
	ctx, cancel := context.WithCancel(ctx)
	done := make(chan struct{})
	go func() {
		defer close(done)
		s.Run(ctx)
	}()

	var once sync.Once
	return func() {
		once.Do(func() {
			cancel()
			<-done
		})
	}
}

func (s *Scheduler) scanDue(ctx context.Context) {
	libraries, err := s.store.ListLibraries(ctx)
	if err != nil {
		if ctx.Err() == nil {
			s.log.Warn("scan: list libraries for schedule", "error", err)
		}
		return
	}

	now := s.Now()
	for _, lib := range libraries {
		if ctx.Err() != nil {
			return
		}
		if !due(lib, now) {
			continue
		}
		if _, err := s.starter.Start(ctx, lib.ID); err != nil {
			if errors.Is(err, ErrAlreadyRunning) {
				continue
			}
			s.log.Warn("scan: scheduled scan", "library_id", lib.ID, "error", err)
		}
	}
}

// due reports whether the library's interval has elapsed since its last scan.
// The running-job refusal keeps a scan that started but has not recorded its
// LastScanAt yet from being started twice.
func due(lib catalog.Library, now time.Time) bool {
	if lib.ScanIntervalS <= 0 {
		return false
	}
	if lib.LastScanAt.IsZero() {
		return true
	}
	return !now.Before(lib.LastScanAt.Add(time.Duration(lib.ScanIntervalS) * time.Second))
}
