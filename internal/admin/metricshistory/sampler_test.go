package metricshistory

import (
	"context"
	"errors"
	"math"
	"os"
	"testing"
	"time"
)

// fakeCPU is a CPU source whose readings a test sets directly.
type fakeCPU struct {
	procs   map[int32]time.Duration
	idle    time.Duration
	total   time.Duration
	procErr error
	hostErr error
}

func (f *fakeCPU) ProcessTree(context.Context) (map[int32]time.Duration, error) {
	if f.procErr != nil {
		return nil, f.procErr
	}
	out := make(map[int32]time.Duration, len(f.procs))
	for pid, d := range f.procs {
		out[pid] = d
	}
	return out, nil
}

func (f *fakeCPU) Host(context.Context) (time.Duration, time.Duration, error) {
	return f.idle, f.total, f.hostErr
}

type fakeBytes struct{ n uint64 }

func (b *fakeBytes) Total() uint64 { return b.n }

// newTestSampler returns a sampler whose clock reads at(0) until a test moves
// it, with the baseline already taken.
func newTestSampler(t *testing.T, cpu *fakeCPU, bytes *fakeBytes) (*Sampler, *Ring) {
	t.Helper()
	ring := NewRing()
	s := NewSampler(ring, cpu, bytes, nil)
	s.now = func() time.Time { return at(0) }
	s.baseline(context.Background())
	return s, ring
}

func sampleAt(t *testing.T, ring *Ring, when time.Time) *Sample {
	t.Helper()
	tick := tickOf(when)
	return ring.Range(tick, tick)[0]
}

func TestSamplerDifferencesCPUAndBytes(t *testing.T) {
	cpu := &fakeCPU{procs: map[int32]time.Duration{1: 2 * time.Second, 2: time.Second}}
	bytes := &fakeBytes{n: 1000}
	s, ring := newTestSampler(t, cpu, bytes)
	var cumulative []time.Duration
	s.OnSample = func(d time.Duration) { cumulative = append(cumulative, d) }

	// Ten seconds later: moss used 5 s, the old child 2 s, and a new child 4 s.
	// The host was idle for 5 s of the 10 s that passed.
	cpu.procs = map[int32]time.Duration{1: 7 * time.Second, 2: 3 * time.Second, 3: 4 * time.Second}
	cpu.idle, cpu.total = 5*time.Second, 10*time.Second
	bytes.n = 3000

	s.sample(context.Background(), at(1))

	got := sampleAt(t, ring, at(1))
	if got == nil {
		t.Fatal("no sample at the tick")
	}
	if math.Abs(got.ProcessPct-110) > 1e-9 {
		t.Errorf("process_pct = %v, want 110 (11 s over 10 s)", got.ProcessPct)
	}
	if got.HostPct == nil || math.Abs(*got.HostPct-50) > 1e-9 {
		t.Errorf("host_pct = %v, want 50", got.HostPct)
	}
	if got.OutBytesPerS != 200 {
		t.Errorf("out_bytes_per_s = %v, want 200 (2000 bytes over 10 s)", got.OutBytesPerS)
	}
	if len(cumulative) != 1 || cumulative[0] != 11*time.Second {
		t.Errorf("cumulative process cpu = %v, want [11s]", cumulative)
	}
}

func TestSamplerKeepsCumulativeWhenChildExits(t *testing.T) {
	cpu := &fakeCPU{procs: map[int32]time.Duration{1: 0, 2: 0, 3: 0}}
	bytes := &fakeBytes{}
	s, ring := newTestSampler(t, cpu, bytes)
	var last time.Duration
	s.OnSample = func(d time.Duration) { last = d }

	// First interval: child 2 used 6 s and then exits before the next sample.
	cpu.procs = map[int32]time.Duration{1: time.Second, 2: 6 * time.Second, 3: 0}
	s.sample(context.Background(), at(1))
	if last != 7*time.Second {
		t.Fatalf("cumulative after first interval = %v, want 7s", last)
	}

	// Child 2 is gone; moss used 1 s and a new child 3 used 2 s.
	cpu.procs = map[int32]time.Duration{1: 2 * time.Second, 3: 2 * time.Second}
	s.sample(context.Background(), at(2))
	got := sampleAt(t, ring, at(2))
	if got == nil || math.Abs(got.ProcessPct-30) > 1e-9 {
		t.Fatalf("sample = %+v, want 30 percent (3 s over 10 s)", got)
	}
	// The exited child's earlier time stays in the total, and a missing pid
	// never subtracts from it.
	if last != 10*time.Second {
		t.Errorf("cumulative after exit = %v, want 10s", last)
	}
}

func TestSamplerHostFailureLeavesHostNil(t *testing.T) {
	cpu := &fakeCPU{procs: map[int32]time.Duration{1: 0}}
	s, ring := newTestSampler(t, cpu, &fakeBytes{})
	cpu.hostErr = errors.New("no host")

	s.sample(context.Background(), at(1))
	got := sampleAt(t, ring, at(1))
	if got == nil {
		t.Fatal("a host failure dropped the whole sample")
	}
	if got.HostPct != nil {
		t.Errorf("host_pct = %v, want omitted", *got.HostPct)
	}
}

func TestSamplerProcessFailureSkipsTheSlot(t *testing.T) {
	cpu := &fakeCPU{procs: map[int32]time.Duration{1: 0}}
	s, ring := newTestSampler(t, cpu, &fakeBytes{})
	cpu.procErr = errors.New("gone")

	s.sample(context.Background(), at(1))
	if got := sampleAt(t, ring, at(1)); got != nil {
		t.Fatalf("a failed process reading wrote %+v", got)
	}

	// The next good sample is differenced from the last good reading, so its
	// rate spans the whole gap.
	cpu.procErr = nil
	cpu.procs = map[int32]time.Duration{1: 4 * time.Second}
	s.sample(context.Background(), at(2))
	got := sampleAt(t, ring, at(2))
	if got == nil || math.Abs(got.ProcessPct-20) > 1e-9 {
		t.Fatalf("sample after a gap = %+v, want 20 percent over 20 s", got)
	}
}

func TestSamplerSkipsSampleTooCloseToLast(t *testing.T) {
	cpu := &fakeCPU{procs: map[int32]time.Duration{1: 0}}
	s, ring := newTestSampler(t, cpu, &fakeBytes{})
	calls := 0
	s.OnSample = func(time.Duration) { calls++ }

	s.sample(context.Background(), at(0).Add(500*time.Millisecond))
	if calls != 0 || sampleAt(t, ring, at(0)) != nil {
		t.Fatalf("a sample 0.5 s after the baseline was recorded (calls %d)", calls)
	}
}

func TestSamplerFeedsStreamCounts(t *testing.T) {
	cpu := &fakeCPU{procs: map[int32]time.Duration{1: 0}}
	s, ring := newTestSampler(t, cpu, &fakeBytes{})
	s.Streams = func() (int, int) { return 3, 1 }

	s.sample(context.Background(), at(1))
	got := sampleAt(t, ring, at(1))
	if got == nil || got.Streams == nil || got.Transcodes == nil || *got.Streams != 3 || *got.Transcodes != 1 {
		t.Fatalf("sample = %+v, want streams 3 and transcodes 1", got)
	}
}

func TestSamplerWithoutStreamSourceLeavesCountsNil(t *testing.T) {
	cpu := &fakeCPU{procs: map[int32]time.Duration{1: 0}}
	s, ring := newTestSampler(t, cpu, &fakeBytes{})

	s.sample(context.Background(), at(1))
	got := sampleAt(t, ring, at(1))
	if got == nil || got.Streams != nil || got.Transcodes != nil {
		t.Fatalf("sample = %+v, want streams and transcodes nil", got)
	}
}

func TestSamplerStartStopIsIdempotent(t *testing.T) {
	cpu := &fakeCPU{procs: map[int32]time.Duration{1: 0}}
	s := NewSampler(NewRing(), cpu, &fakeBytes{}, nil)
	stop := s.Start(context.Background())
	stop()
	stop()
}

func TestNewCPUReadsThisProcess(t *testing.T) {
	cpu := NewCPU()
	procs, err := cpu.ProcessTree(context.Background())
	if err != nil {
		t.Fatalf("ProcessTree: %v", err)
	}
	if _, ok := procs[int32(os.Getpid())]; !ok {
		t.Errorf("process tree lacks moss's own pid %d", os.Getpid())
	}
	idle, total, err := cpu.Host(context.Background())
	if err != nil {
		t.Fatalf("Host: %v", err)
	}
	if total <= 0 || idle < 0 || idle > total {
		t.Errorf("host idle %v total %v, want 0 <= idle <= total with total > 0", idle, total)
	}
}
