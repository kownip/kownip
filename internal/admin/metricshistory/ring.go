// Package metricshistory keeps a day of process samples in memory and serves
// them to KOW: CPU of the moss process tree and of the host, and the media
// bytes moss sent on /video/ as a rate. A sampler writes one sample every
// Interval into a Ring; GET /api/v1/admin/metrics reads it. History is lost on
// restart.
package metricshistory

import (
	"math"
	"sync"
	"time"
)

const (
	// Interval is the sampling period. Samples sit on multiples of it, so a
	// tick number identifies a sample's slot.
	Interval = 10 * time.Second
	// Retention is how much history the ring holds: the largest window a
	// request may ask for.
	Retention = 24 * time.Hour
	// Capacity is the number of samples Retention spans.
	Capacity = int(Retention / Interval)
)

// Sample is one reading. Pointer fields are absent when the value is not known.
type Sample struct {
	Time time.Time
	// ProcessPct is CPU of the moss process and its live children, in percent
	// of one core, so it can exceed 100.
	ProcessPct float64
	// HostPct is whole-machine CPU in percent, nil when it could not be read.
	HostPct *float64
	// OutBytesPerS is the media bytes moss sent on /video/ per second since the
	// previous sample.
	OutBytesPerS float64
	// Streams and Transcodes are nil until the playback counts are wired in.
	Streams    *int
	Transcodes *int
}

// Ring holds the last Capacity samples. A slot is keyed by its tick, so a tick
// whose slot was never written, or was overwritten by a newer tick, reads as
// missing. It is safe for concurrent use.
type Ring struct {
	mu    sync.Mutex
	slots []slot
}

type slot struct {
	tick   int64
	sample Sample
	ok     bool
}

// NewRing returns an empty ring of Capacity slots.
func NewRing() *Ring {
	return &Ring{slots: make([]slot, Capacity)}
}

// tickOf is the tick a time falls in: its whole number of Intervals since the
// Unix epoch.
func tickOf(t time.Time) int64 {
	return t.Unix() / int64(Interval/time.Second)
}

func tickTime(tick int64) time.Time {
	return time.Unix(tick*int64(Interval/time.Second), 0).UTC()
}

func (r *Ring) index(tick int64) int {
	n := int64(len(r.slots))
	return int(((tick % n) + n) % n)
}

// Put stores s in the slot of its time.
func (r *Ring) Put(s Sample) {
	tick := tickOf(s.Time)
	r.mu.Lock()
	defer r.mu.Unlock()
	r.slots[r.index(tick)] = slot{tick: tick, sample: s, ok: true}
}

// Range returns the samples for ticks first through last, oldest first. A
// tick with no sample is nil.
func (r *Ring) Range(first, last int64) []*Sample {
	r.mu.Lock()
	defer r.mu.Unlock()
	out := make([]*Sample, 0, max(last-first+1, 0))
	for tick := first; tick <= last; tick++ {
		sl := r.slots[r.index(tick)]
		if !sl.ok || sl.tick != tick {
			out = append(out, nil)
			continue
		}
		s := sl.sample
		out = append(out, &s)
	}
	return out
}

// Series returns the window that ends at now, cut into buckets of step. Each
// bucket averages the samples in it and is stamped with its last tick. A
// bucket with no samples is nil. window and step must be multiples of Interval
// and window must be a multiple of step; the handler arranges that.
func (r *Ring) Series(now time.Time, window, step time.Duration) []*Sample {
	perBucket := int64(step / Interval)
	buckets := int64(window / step)
	last := tickOf(now)
	first := last - buckets*perBucket + 1
	raw := r.Range(first, last)

	out := make([]*Sample, 0, buckets)
	for b := int64(0); b < buckets; b++ {
		group := raw[b*perBucket : (b+1)*perBucket]
		out = append(out, average(group, tickTime(first+(b+1)*perBucket-1)))
	}
	return out
}

// average folds the present samples of group into one stamped at. It returns
// nil when none is present, and an optional value only when some sample has it.
func average(group []*Sample, at time.Time) *Sample {
	var n, hostN, streamN, transcodeN int
	var proc, out, host, streams, transcodes float64
	for _, s := range group {
		if s == nil {
			continue
		}
		n++
		proc += s.ProcessPct
		out += s.OutBytesPerS
		if s.HostPct != nil {
			hostN++
			host += *s.HostPct
		}
		if s.Streams != nil {
			streamN++
			streams += float64(*s.Streams)
		}
		if s.Transcodes != nil {
			transcodeN++
			transcodes += float64(*s.Transcodes)
		}
	}
	if n == 0 {
		return nil
	}
	avg := &Sample{Time: at, ProcessPct: proc / float64(n), OutBytesPerS: out / float64(n)}
	if hostN > 0 {
		v := host / float64(hostN)
		avg.HostPct = &v
	}
	if streamN > 0 {
		v := int(math.Round(streams / float64(streamN)))
		avg.Streams = &v
	}
	if transcodeN > 0 {
		v := int(math.Round(transcodes / float64(transcodeN)))
		avg.Transcodes = &v
	}
	return avg
}
