package progress

import "sync/atomic"

// DefaultResumeMaxPercent is the watched threshold moss has always used: a
// heartbeat at 90% of the duration marks the item watched.
const DefaultResumeMaxPercent = 90

// Thresholds are the resume and watched percentages of a title, read on every
// request so a settings change applies at once. Below Min percent a title does
// not resume; at or above Max percent it counts as watched.
type Thresholds struct {
	min atomic.Int64
	max atomic.Int64
}

// NewThresholds returns thresholds at minPercent and maxPercent.
func NewThresholds(minPercent, maxPercent int) *Thresholds {
	t := &Thresholds{}
	t.SetMin(minPercent)
	t.SetMax(maxPercent)
	return t
}

// Min returns the resume minimum in percent of the duration.
func (t *Thresholds) Min() int64 { return t.min.Load() }

// Max returns the watched threshold in percent of the duration.
func (t *Thresholds) Max() int64 { return t.max.Load() }

// SetMin sets the resume minimum.
func (t *Thresholds) SetMin(percent int) { t.min.Store(int64(percent)) }

// SetMax sets the watched threshold.
func (t *Thresholds) SetMax(percent int) { t.max.Store(int64(percent)) }

// resumable reports whether a saved position of position ms in an item of
// duration ms is far enough in to resume from.
func (t *Thresholds) resumable(position, duration int64) bool {
	return position*100 >= duration*t.Min()
}

// watched reports whether a position of position ms in an item of duration ms
// counts as watched.
func (t *Thresholds) watched(position, duration int64) bool {
	return position*100 >= duration*t.Max()
}

// thresholdsOrDefault returns t, or the built-in thresholds when t is nil.
func thresholdsOrDefault(t *Thresholds) *Thresholds {
	if t == nil {
		return NewThresholds(0, DefaultResumeMaxPercent)
	}
	return t
}
