package session

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/kownip/vod/internal/transcode/initcache"
	"github.com/kownip/vod/internal/transcode/loopback"
	"github.com/kownip/vod/internal/transcode/store"
)

// initLimit bounds one init upload. The init of a 4K stream is a few KB, so a
// megabyte is far above it and stops a runaway body from being buffered.
const initLimit = 1 << 20

// uploadFunc is the handler the loopback server calls for a run's uploads. ffmpeg
// uploads each file once it is finished, so a segment reaches the cache only
// when its body is complete (plan D5). The answers to uploads never change the
// encode: ffmpeg ignores them (measured, plan §3.4).
func (m *Manager) uploadFunc(r *run) loopback.UploadFunc {
	suffix := ".ts"
	if r.fmp4 {
		suffix = ".m4s"
	}
	return func(name string, body io.Reader) int {
		switch {
		case name == "ffmpeg.m3u8":
			// vod writes its own playlist, so the one ffmpeg sends is discarded.
			if _, err := io.Copy(io.Discard, body); err != nil {
				return http.StatusBadRequest
			}
			return http.StatusCreated
		case name == "init.mp4" && r.fmp4:
			return m.initUpload(r, body)
		}
		k, ok := segmentIndex(name, suffix, r.segs)
		if !ok {
			_, _ = io.Copy(io.Discard, body)
			return http.StatusBadRequest
		}
		return m.segmentUpload(r, k, body)
	}
}

// initUpload pins the run's init. The first init of a stream wins: a run whose
// bytes differ is an encoder whose output cannot be spliced with what players
// already hold, so it is stopped with the reason of a real failure (plan T10).
func (m *Manager) initUpload(r *run, body io.Reader) int {
	// ffmpeg opens the segment's upload while the init's is still open, and the
	// two handlers run concurrently (measured under CPU load: the segment took
	// upMu first). A segment upload waits on initFin for an init that has started.
	m.mu.Lock()
	if r.initFin == nil {
		fin := make(chan struct{})
		r.initFin = fin
		defer close(fin)
	}
	m.mu.Unlock()

	init, err := io.ReadAll(io.LimitReader(body, initLimit+1))
	if err != nil {
		_, _ = io.Copy(io.Discard, body)
		m.cfg.Logger.Debug("transcode: init upload discarded", "stream", r.hash, "err", err)
		return http.StatusBadRequest
	}
	if len(init) > initLimit {
		_, _ = io.Copy(io.Discard, body)
		m.cfg.Logger.Debug("transcode: init upload too large", "stream", r.hash, "size", len(init))
		return http.StatusRequestEntityTooLarge
	}
	if len(init) == 0 {
		// An empty body is not an init. Pinning it would make every later run of
		// the stream look like a mismatch, and the store treats an empty row as a
		// miss anyway.
		m.cfg.Logger.Debug("transcode: empty init upload", "stream", r.hash)
		return http.StatusBadRequest
	}

	// upMu holds off this run's segment uploads until the comparison is done, so
	// a mismatch is recorded before any segment that has not started yet. The
	// store is written under it, outside m.mu, because a database tier does I/O
	// and the manager lock must never be held for that.
	r.upMu.Lock()
	defer r.upMu.Unlock()
	pinned, _, pinErr := m.cfg.Inits.Pin(context.Background(), r.initKey, init)
	if pinErr != nil {
		// A failing tier is not the encoder's fault: the run's bytes are still
		// the ones its segments need, so the run counts as verified and a later
		// run tries to pin again.
		m.cfg.Logger.Warn("transcode: pin init", "stream", r.hash, "err", pinErr)
		pinned = init
	}

	m.mu.Lock()
	defer m.mu.Unlock()
	if r.badInit {
		return http.StatusConflict
	}
	if !bytes.Equal(pinned, init) {
		m.failInitLocked(r, fmt.Errorf("transcode: init: %w", initcache.ErrMismatch))
		return http.StatusConflict
	}
	r.initOK = true
	r.initBytes = init
	if r.initOnly && r.waiters == 0 && r.used == 0 {
		// Nobody wants a segment of a run that only existed to produce the init.
		// Its init is pinned, so the request that started it is answered from
		// the store.
		m.stopLocked(r, reasonInit)
	}
	// Wake the init waiters; a segment waiter is woken by its own upload.
	r.s.signal()
	return http.StatusCreated
}

// failInitLocked records that the run's output cannot be used and stops it. The
// recorded error becomes the end event's Err, so a caller that is not the one
// that uploaded sees the same cause as a segment waiter.
func (m *Manager) failInitLocked(r *run, err error) {
	r.badInit = true
	r.err = err
	m.cfg.Logger.Warn("transcode: bad init upload", "stream", r.hash, "run", r.id, "err", err)
	m.stopLocked(r, reasonError)
}

// segmentUpload stores one segment. On an fMP4 stream the init must be verified
// first: ffmpeg always uploads it first, so a segment before it means the run is
// not producing what vod thinks it is, and nothing of it may be kept.
func (m *Manager) segmentUpload(r *run, k int, body io.Reader) int {
	m.mu.Lock()
	fin := r.initFin
	m.mu.Unlock()
	if fin != nil {
		select {
		case <-fin:
		case <-time.After(m.cfg.SegmentTimeout):
		}
	}

	r.upMu.Lock()
	defer r.upMu.Unlock()

	// ffmpeg treats SIGTERM as a request to finish: it closes the segment it is
	// writing and uploads it, however few frames that segment holds. Such a
	// segment is complete as a file and wrong as a segment of the grid, so a
	// stopping run stores nothing (measured: a run stopped after its init had
	// 4 frames in segment 3). The plan's "no partial upload" holds for kill -9
	// only (plan §3.4).
	m.mu.Lock()
	stopping := r.stopping
	m.mu.Unlock()
	if stopping {
		_, _ = io.Copy(io.Discard, body)
		m.cfg.Logger.Debug("transcode: segment upload from a stopping run discarded", "stream", r.hash, "k", k)
		return http.StatusServiceUnavailable
	}

	if r.fmp4 {
		m.mu.Lock()
		bad := r.badInit || !r.initOK
		m.mu.Unlock()
		if bad {
			_, _ = io.Copy(io.Discard, body)
			m.mu.Lock()
			if !r.badInit {
				m.failInitLocked(r, fmt.Errorf("transcode: init: %w: segment before init", initcache.ErrMismatch))
			}
			m.mu.Unlock()
			return http.StatusConflict
		}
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

// segmentIndex parses "seg-<N><suffix>". N must be canonical decimal, with no
// sign and no leading zeros, and inside the stream's range. Anything else is
// refused.
func segmentIndex(name, suffix string, segs int) (int, bool) {
	const prefix = "seg-"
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
	r.s.served = true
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
