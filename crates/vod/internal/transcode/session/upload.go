package session

import (
	"errors"
	"io"
	"net/http"
	"strconv"
	"strings"

	"github.com/kownip/vod/internal/transcode/loopback"
	"github.com/kownip/vod/internal/transcode/store"
)

// uploadFunc is the handler the loopback server calls for a run's uploads. ffmpeg
// uploads each segment once it is finished, so a segment reaches the cache only
// when its body is complete (plan D5). The answers to uploads never change the
// encode: ffmpeg ignores them (measured, plan §3.4).
func (m *Manager) uploadFunc(r *run) loopback.UploadFunc {
	return func(name string, body io.Reader) int {
		if name == "ffmpeg.m3u8" {
			// vod writes its own playlist, so the one ffmpeg sends is discarded.
			if _, err := io.Copy(io.Discard, body); err != nil {
				return http.StatusBadRequest
			}
			return http.StatusCreated
		}
		k, ok := segmentIndex(name, r.segs)
		if !ok {
			_, _ = io.Copy(io.Discard, body)
			return http.StatusBadRequest
		}
		stored, _, err := m.cfg.Cache.Put(r.hash, k, body)
		if err != nil {
			// A cut-off or oversized body stores nothing, so the segment is still
			// missing and the run's next one will not depend on it.
			m.cfg.Logger.Debug("transcode: segment upload discarded", "stream", r.hash, "k", k, "err", err)
			switch {
			case errors.Is(err, store.ErrTooLarge):
				return http.StatusRequestEntityTooLarge
			case errors.Is(err, store.ErrClosed):
				return http.StatusServiceUnavailable
			default:
				return http.StatusBadRequest
			}
		}
		if !stored {
			m.cfg.Logger.Debug("transcode: duplicate segment kept first copy", "stream", r.hash, "k", k)
		}
		m.mu.Lock()
		m.segmentDoneLocked(r, k)
		m.mu.Unlock()
		return http.StatusCreated
	}
}

// segmentIndex parses "seg-<N>.ts". N must be canonical decimal, with no sign and
// no leading zeros, and inside the stream's range. Anything else is refused.
func segmentIndex(name string, segs int) (int, bool) {
	const prefix, suffix = "seg-", ".ts"
	if len(name) <= len(prefix)+len(suffix) || !strings.HasPrefix(name, prefix) || !strings.HasSuffix(name, suffix) {
		return 0, false
	}
	digits := name[len(prefix) : len(name)-len(suffix)]
	if digits[0] == '0' && len(digits) > 1 {
		return 0, false
	}
	for _, c := range digits {
		if c < '0' || c > '9' {
			return 0, false
		}
	}
	k, err := strconv.Atoi(digits)
	if err != nil || k >= segs {
		return 0, false
	}
	return k, true
}

// segmentDoneLocked updates the run after segment k is in the cache. It advances
// the run's next segment, refreshes the speed estimates, wakes the waiters, and
// applies the two rules that follow a segment: merge into a run that has caught
// up, and pause a run that is too far ahead.
func (m *Manager) segmentDoneLocked(r *run, k int) {
	now := m.now()
	if !r.firstDone {
		r.firstDone = true
		r.s.startupEst = ewma(r.s.startupEst, now.Sub(r.startedAt))
	}
	sample := now.Sub(r.lastMark)
	r.lastMark = now
	if r.haveRate {
		r.secPerSeg = ewma(r.secPerSeg, sample)
	} else {
		r.secPerSeg = sample
		r.haveRate = true
	}
	r.finished++
	if k+1 > r.next {
		r.next = k + 1
	}
	r.s.signal()

	if r.stopping {
		return
	}
	// Merge: the next segment is already cached, so this run would repeat work.
	// Its viewer keeps playing from the cache, and a later request for a missing
	// segment finds or starts the run that produces it.
	if m.cfg.Cache.Has(r.hash, r.next) {
		m.stopLocked(r, reasonMerged)
		return
	}
	// Throttle: the run is more than MaxAhead segments ahead of its furthest
	// viewer, so it pauses until a viewer comes within MaxAhead/2.
	if r.next-r.lastK > m.cfg.MaxAhead {
		m.pauseLocked(r)
	}
}
