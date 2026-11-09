package app

import (
	"context"
	"sync"
	"sync/atomic"
	"time"

	"github.com/kownip/moss/internal/catalog/metadata/tmdb"
	"github.com/kownip/moss/internal/platform/config"
	"github.com/kownip/moss/internal/platform/tasks"
)

// taskSettings holds the task scheduler settings that change while moss runs:
// lane sizes and aging (read at each dispatch round), job and log retention
// (read at each prune) and the TMDB limiter's rate. The settings service calls
// set through settingsApplier.
type taskSettings struct {
	workers, disk, cpu, tmdbSlots atomic.Int64
	ageAfterNS                    atomic.Int64
	keep, maxAgeNS, logMaxAgeNS   atomic.Int64
	rate, burst, sharePercent     atomic.Int64

	limiter *tmdb.Limiter
	sched   *tasks.Scheduler // set once the scheduler exists
}

func newTaskSettings(cfg config.Config) *taskSettings {
	t := &taskSettings{}
	t.workers.Store(int64(cfg.TaskWorkers))
	t.disk.Store(int64(cfg.TaskDiskSlots))
	t.cpu.Store(int64(cfg.TaskCPUSlots))
	t.tmdbSlots.Store(int64(cfg.TaskTMDBSlots))
	t.ageAfterNS.Store(int64(cfg.TaskAgeAfter))
	keep, maxAge, logMaxAge := cfg.JobRetention()
	t.keep.Store(int64(keep))
	t.maxAgeNS.Store(int64(maxAge))
	t.logMaxAgeNS.Store(int64(logMaxAge))
	rate, burst, share := cfg.TMDBLimits()
	t.rate.Store(int64(rate))
	t.burst.Store(int64(burst))
	t.sharePercent.Store(int64(share*100 + 0.5))
	t.limiter = tmdb.NewLimiter(tmdb.LimiterConfig{Rate: rate, Burst: burst, TaskShare: share})
	return t
}

func (t *taskSettings) sizes() tasks.LaneSizes {
	return tasks.LaneSizes{Workers: int(t.workers.Load()), Disk: int(t.disk.Load()), CPU: int(t.cpu.Load()), TMDB: int(t.tmdbSlots.Load())}
}

func (t *taskSettings) ageAfter() time.Duration { return time.Duration(t.ageAfterNS.Load()) }

// prunePolicy is the retention in effect now. The log age never outlives the
// job age, as in Config.JobRetention.
func (t *taskSettings) prunePolicy() tasks.PrunePolicy {
	maxAge := time.Duration(t.maxAgeNS.Load())
	return tasks.PrunePolicy{
		KeepJobs:  int(t.keep.Load()),
		MaxAge:    maxAge,
		LogMaxAge: min(time.Duration(t.logMaxAgeNS.Load()), maxAge),
	}
}

// set applies one changed setting.
func (t *taskSettings) set(key string, v config.SettingValue) {
	dur := func(def time.Duration) int64 {
		d, err := time.ParseDuration(v.String)
		if err != nil || d <= 0 {
			d = def
		}
		return int64(d)
	}
	switch key {
	case "MOSS_TASK_WORKERS":
		t.workers.Store(int64(v.Integer))
	case "MOSS_TASK_DISK_SLOTS":
		t.disk.Store(int64(v.Integer))
	case "MOSS_TASK_CPU_SLOTS":
		t.cpu.Store(int64(v.Integer))
	case "MOSS_TASK_TMDB_SLOTS":
		t.tmdbSlots.Store(int64(v.Integer))
	case "MOSS_TASK_AGE_AFTER":
		t.ageAfterNS.Store(dur(config.DefaultTaskAgeAfter))
	case "MOSS_JOB_KEEP":
		t.keep.Store(int64(max(v.Integer, 1)))
	case "MOSS_JOB_MAX_AGE":
		t.maxAgeNS.Store(dur(config.DefaultJobMaxAge))
	case "MOSS_JOB_LOG_MAX_AGE":
		t.logMaxAgeNS.Store(dur(config.DefaultJobLogMaxAge))
	case "MOSS_TMDB_RATE":
		t.rate.Store(int64(v.Integer))
		t.applyLimiter()
	case "MOSS_TMDB_BURST":
		t.burst.Store(int64(v.Integer))
		t.applyLimiter()
	case "MOSS_TMDB_TASK_SHARE":
		t.sharePercent.Store(int64(v.Integer))
		t.applyLimiter()
	}
	if t.sched != nil {
		t.sched.Wake() // lane sizes and aging are read at the next round
	}
}

func (t *taskSettings) applyLimiter() {
	t.limiter.SetRate(float64(t.rate.Load()), int(t.burst.Load()), float64(t.sharePercent.Load())/100)
}

// SetTaskSetting applies a scheduler, retention or TMDB limiter change.
func (a settingsApplier) SetTaskSetting(key string, v config.SettingValue) { a.tasks.set(key, v) }

// goStop runs each fn in its own goroutine until the returned stop is called,
// which cancels their context and waits for them.
func goStop(fns ...func(ctx context.Context)) func() {
	ctx, cancel := context.WithCancel(context.Background())
	var wg sync.WaitGroup
	for _, fn := range fns {
		wg.Add(1)
		go func() { defer wg.Done(); fn(ctx) }()
	}
	var once sync.Once
	return func() { once.Do(func() { cancel(); wg.Wait() }) }
}
