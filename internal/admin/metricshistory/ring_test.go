package metricshistory

import (
	"testing"
	"time"
)

// at is a sample time on the 10 s grid, n slots after the epoch's first hour.
func at(n int64) time.Time {
	return time.Unix(3600+n*10, 0).UTC()
}

func put(r *Ring, n int64, proc float64, out float64) {
	r.Put(Sample{Time: at(n), ProcessPct: proc, OutBytesPerS: out})
}

func TestRingWrapOverwritesOldestSlot(t *testing.T) {
	r := NewRing()
	base := tickOf(at(0))
	put(r, 0, 1, 0)
	// Capacity slots later the same index belongs to a newer tick.
	put(r, int64(Capacity), 2, 0)

	if got := r.Range(base, base)[0]; got != nil {
		t.Fatalf("overwritten tick %d still reads as %+v", base, got)
	}
	newer := base + int64(Capacity)
	if got := r.Range(newer, newer)[0]; got == nil || got.ProcessPct != 2 {
		t.Fatalf("tick %d = %+v, want process 2", newer, got)
	}
}

func TestRangeMarksMissingTicksNil(t *testing.T) {
	r := NewRing()
	base := tickOf(at(0))
	put(r, 1, 10, 0)
	put(r, 3, 30, 0)

	got := r.Range(base, base+4)
	if len(got) != 5 {
		t.Fatalf("len = %d, want 5", len(got))
	}
	want := []float64{-1, 10, -1, 30, -1}
	for i, w := range want {
		switch {
		case w < 0 && got[i] != nil:
			t.Errorf("tick %d = %+v, want missing", i, got[i])
		case w >= 0 && (got[i] == nil || got[i].ProcessPct != w):
			t.Errorf("tick %d = %+v, want process %v", i, got[i], w)
		}
	}
}

func TestSeriesAveragesStepAndKeepsGapsNull(t *testing.T) {
	r := NewRing()
	// Six slots make one minute. Slots 0..5 hold 10..60 except slot 2, which is
	// missing, so the bucket averages the five present samples.
	for n := int64(0); n < 6; n++ {
		if n == 2 {
			continue
		}
		put(r, n, float64(10*(n+1)), float64(n))
	}
	// The next minute has no samples at all, so its bucket is nil.

	now := at(11)
	series := r.Series(now, 2*time.Minute, time.Minute)
	if len(series) != 2 {
		t.Fatalf("buckets = %d, want 2", len(series))
	}
	if series[1] != nil {
		t.Fatalf("empty bucket = %+v, want nil", series[1])
	}
	first := series[0]
	if first == nil {
		t.Fatal("first bucket is nil, want an average")
	}
	if wantProc := (10.0 + 20 + 40 + 50 + 60) / 5; first.ProcessPct != wantProc {
		t.Errorf("process average = %v, want %v", first.ProcessPct, wantProc)
	}
	if wantOut := (0.0 + 1 + 3 + 4 + 5) / 5; first.OutBytesPerS != wantOut {
		t.Errorf("net average = %v, want %v", first.OutBytesPerS, wantOut)
	}
	if want := tickTime(tickOf(now) - 6); !first.Time.Equal(want) {
		// The bucket is stamped with its last slot, which is slot 5.
		t.Errorf("bucket time = %v, want %v", first.Time, want)
	}
}

func TestSeriesAt10sIsOneSamplePerBucket(t *testing.T) {
	r := NewRing()
	put(r, 5, 42, 7)
	series := r.Series(at(5), 10*time.Second, 10*time.Second)
	if len(series) != 1 || series[0] == nil {
		t.Fatalf("series = %+v, want one sample", series)
	}
	if series[0].ProcessPct != 42 || series[0].OutBytesPerS != 7 {
		t.Errorf("sample = %+v", series[0])
	}
	if !series[0].Time.Equal(at(5)) {
		t.Errorf("time = %v, want %v", series[0].Time, at(5))
	}
}

func TestAverageLeavesOptionalsOutUnlessSomeSampleHasThem(t *testing.T) {
	host := 50.0
	streams := 3
	group := []*Sample{
		{ProcessPct: 1, HostPct: &host, Streams: &streams},
		{ProcessPct: 3},
		nil,
	}
	avg := average(group, at(0))
	if avg.HostPct == nil || *avg.HostPct != 50 {
		t.Errorf("host = %v, want 50 from the one sample that has it", avg.HostPct)
	}
	if avg.Streams == nil || *avg.Streams != 3 {
		t.Errorf("streams = %v, want 3", avg.Streams)
	}
	if avg.Transcodes != nil {
		t.Errorf("transcodes = %v, want nil when no sample has it", *avg.Transcodes)
	}
	if avg.ProcessPct != 2 {
		t.Errorf("process = %v, want 2 over the two present samples", avg.ProcessPct)
	}
	if average([]*Sample{nil, nil}, at(0)) != nil {
		t.Error("a group with no samples is not nil")
	}
}
