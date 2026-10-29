package metricshistory

import (
	"context"
	"log/slog"
	"sync"
	"time"
)

// minElapsed is the shortest gap a sample may follow. A reading closer than
// this to the last one would make the CPU percentage noise, so it is skipped
// and the next sample covers the longer gap.
const minElapsed = time.Second

// CPUSource reports cumulative CPU time. The sampler differences successive
// readings, so every value must only grow, except for processes that exit.
type CPUSource interface {
	// ProcessTree returns the cumulative CPU time of every live process in
	// the moss tree, moss itself included, keyed by pid.
	ProcessTree(ctx context.Context) (map[int32]time.Duration, error)
	// Host returns the cumulative idle and total CPU time of the machine.
	Host(ctx context.Context) (idle, total time.Duration, err error)
}

// ByteCounter reports the media bytes moss has sent. *mediabytes.Counter
// satisfies it.
type ByteCounter interface {
	Total() uint64
}

// Sampler writes one Sample into a Ring per Interval. It is the only writer.
type Sampler struct {
	ring  *Ring
	cpu   CPUSource
	bytes ByteCounter
	log   *slog.Logger
	now   func() time.Time

	// Streams, when set, reports the playback viewers and running transcodes
	// for each sample. Nil leaves both fields out.
	Streams func() (streams, transcodes int)
	// OnSample, when set, receives the cumulative process CPU after every
	// recorded sample. The /metrics counter is fed from it.
	OnSample func(processCPU time.Duration)

	// The state below is the reading the next sample is differenced from.
	// It moves only when a sample is recorded.
	prevAt      time.Time
	prevBytes   uint64
	prevProc    map[int32]time.Duration
	prevIdle    time.Duration
	prevTotal   time.Duration
	processCPU  time.Duration // cumulative, the sum of every fresh slice of CPU seen
	hostPrimed  bool
	baselineSet bool
}

// NewSampler returns a sampler over cpu and bytes. log may be nil.
func NewSampler(ring *Ring, cpu CPUSource, bytes ByteCounter, log *slog.Logger) *Sampler {
	if log == nil {
		log = slog.Default()
	}
	return &Sampler{ring: ring, cpu: cpu, bytes: bytes, log: log, now: time.Now}
}

// Start takes the baseline reading, then samples on every Interval boundary
// until the returned func is called, which waits for the loop to exit.
func (s *Sampler) Start(ctx context.Context) (stop func()) {
	s.baseline(ctx)
	ctx, cancel := context.WithCancel(ctx)
	done := make(chan struct{})
	go func() {
		defer close(done)
		s.run(ctx)
	}()

	var once sync.Once
	return func() {
		once.Do(func() {
			cancel()
			<-done
		})
	}
}

func (s *Sampler) run(ctx context.Context) {
	for {
		now := s.now()
		next := now.Truncate(Interval).Add(Interval)
		timer := time.NewTimer(next.Sub(now))
		select {
		case <-ctx.Done():
			timer.Stop()
			return
		case <-timer.C:
		}
		s.sample(ctx, next)
	}
}

// baseline records the readings a first sample is differenced from. A failed
// read leaves that part unset; the first sample then waits for the next one.
func (s *Sampler) baseline(ctx context.Context) {
	at := s.now()
	procs, err := s.cpu.ProcessTree(ctx)
	if err != nil {
		s.log.Warn("metricshistory: process cpu baseline", "error", err)
		return
	}
	s.prevAt, s.prevProc, s.prevBytes = at, procs, s.bytes.Total()
	s.baselineSet = true
	s.readHost(ctx)
}

// sample records one Sample stamped at. A sample whose process reading fails,
// or that follows the previous one too closely, is skipped and leaves no slot,
// so it reads as missing.
func (s *Sampler) sample(ctx context.Context, at time.Time) {
	if !s.baselineSet {
		s.baseline(ctx)
		return
	}
	elapsed := at.Sub(s.prevAt)
	if elapsed < minElapsed {
		return
	}

	procs, err := s.cpu.ProcessTree(ctx)
	if err != nil {
		s.log.Warn("metricshistory: process cpu", "error", err)
		return
	}
	var fresh time.Duration
	for pid, cur := range procs {
		prev, seen := s.prevProc[pid]
		switch {
		case !seen:
			// A process that appeared since the last sample has run since then.
			fresh += cur
		case cur > prev:
			fresh += cur - prev
		}
	}
	s.processCPU += fresh

	bytes := s.bytes.Total()
	sample := Sample{
		Time:         at,
		ProcessPct:   100 * fresh.Seconds() / elapsed.Seconds(),
		OutBytesPerS: float64(bytes-s.prevBytes) / elapsed.Seconds(),
	}
	if host, ok := s.readHost(ctx); ok {
		sample.HostPct = &host
	}
	if s.Streams != nil {
		streams, transcodes := s.Streams()
		sample.Streams, sample.Transcodes = &streams, &transcodes
	}

	s.ring.Put(sample)
	s.prevAt, s.prevProc, s.prevBytes = at, procs, bytes
	if s.OnSample != nil {
		s.OnSample(s.processCPU)
	}
}

// readHost differences the host CPU against the last good reading and returns
// the busy percentage. It reports false, and keeps the old reading, when the
// read fails or no time has passed.
func (s *Sampler) readHost(ctx context.Context) (float64, bool) {
	idle, total, err := s.cpu.Host(ctx)
	if err != nil {
		s.log.Warn("metricshistory: host cpu", "error", err)
		return 0, false
	}
	dTotal := total - s.prevTotal
	hasPrev := s.hostPrimed && dTotal > 0
	dIdle := idle - s.prevIdle
	s.prevIdle, s.prevTotal, s.hostPrimed = idle, total, true
	if !hasPrev {
		return 0, false
	}
	busy := 100 * (1 - dIdle.Seconds()/dTotal.Seconds())
	return min(max(busy, 0), 100), true
}
