package session

import (
	"errors"
	"fmt"
	"strings"
	"sync"
	"time"

	"github.com/kownip/vod/internal/transcode/initcache"
	"github.com/kownip/vod/internal/transcode/proc"
)

// run is one ffmpeg process and what the session knows about it. Its fields are
// guarded by Manager.mu, except the ones set before the supervisor starts.
type run struct {
	s          *stream
	hash       string
	segs       int // Segments() of the stream; uploads at or past it are refused
	id         uint64
	proc       proc.Process
	token      string // the run's URL token, scrubbed from stderr
	unregister func()
	release    func()
	done       chan struct{} // closed when the supervisor has finished with the run

	startedAt time.Time
	lastMark  time.Time // when the previous segment finished, or the last resume
	lastUsed  time.Time

	start, next int // first segment; lowest segment not yet finished
	lastK       int // highest segment a request has asked of this run
	waiters     int // segment requests blocked on this run right now
	used        int // requests the run has served or touched
	finished    int // uploads completed, counted for the end event

	fmp4      bool          // the stream is fragmented MP4: segments are .m4s
	initKey   initcache.Key // the init row this run pins and verifies
	initOnly  bool          // started by Init: stops once its init is pinned
	initOK    bool          // the run's init is pinned and matches
	initBytes []byte        // the verified init, kept when the store cannot keep it
	badInit   bool          // the run's init was refused: nothing it uploads is stored
	// initWaiters counts Init requests waiting on this run. It is separate from
	// waiters because an init request is not segment use: it never sets used, and
	// the merge and throttle rules ignore it. Every stop rule that protects a
	// segment waiter protects an init waiter too.
	initWaiters int
	// upMu serialises this run's uploads, so that an init mismatch is recorded
	// after the segment upload that was already in flight and before every later
	// one. Order is upMu, then m.mu, never the other way.
	upMu sync.Mutex
	// initFin is closed when the run's init upload has been answered. It is
	// created when that upload starts, so a segment upload that arrives while the
	// init is still being read can wait for it instead of reading the run as
	// "segment before init". Guarded by m.mu.
	initFin chan struct{}

	secPerSeg time.Duration // EWMA of encode time per segment
	haveRate  bool
	firstDone bool // the first segment has finished, so startupEst is updated

	paused     bool
	stopping   bool
	stopReason string

	ended     bool
	endReason string
	err       error // set with reason "error": the exit status and a short cause
}

// stopLocked asks the run to stop and takes it out of planning at once. Its
// Stop runs in its own goroutine: it can wait up to stopGrace, and the lock must
// not be held for that. The run stays in m.runs until its supervisor sees it
// exit, which is what the run count and the busy wait rely on.
func (m *Manager) stopLocked(r *run, reason string) {
	if r.stopping {
		return
	}
	r.stopping = true
	r.stopReason = reason
	r.s.runs = without(r.s.runs, r)
	p := r.proc
	go func() {
		if err := p.Stop(stopGrace); err != nil {
			m.cfg.Logger.Warn("transcode: stop ffmpeg", "reason", reason, "err", err)
		}
	}()
}

// pauseLocked suspends a run that is too far ahead. Where pausing is not
// possible (Windows) or safe (hardware encoders), the run is stopped instead, and a later request starts a
// new run at the first missing segment (plan D12).
func (m *Manager) pauseLocked(r *run) {
	if r.paused {
		return
	}
	if r.s.key.Encoder.Hardware() {
		// Measured 2026-11-11: a VideoToolbox session does not survive a long
		// SIGSTOP (encode error -17691 after 120 s), so a hardware run is
		// stopped like on Windows and a later request restarts it (plan D12).
		m.stopLocked(r, reasonAhead)
		return
	}
	if err := r.proc.Pause(); err != nil {
		if !errors.Is(err, proc.ErrPauseUnsupported) {
			m.cfg.Logger.Warn("transcode: pause ffmpeg", "err", err)
		}
		m.stopLocked(r, reasonAhead)
		return
	}
	r.paused = true
}

// resumeLocked wakes a paused run. If the wake fails the run would hold its
// connections open forever, so it is stopped rather than left paused.
func (m *Manager) resumeLocked(r *run) {
	if err := r.proc.Resume(); err != nil {
		m.cfg.Logger.Warn("transcode: resume ffmpeg", "err", err)
		m.stopLocked(r, reasonAhead)
		return
	}
	r.paused = false
	// The pause is not encode time, so the next segment's sample starts now.
	r.lastMark = m.now()
}

// supervise waits for the process to exit, then closes the run's loopback
// entry, which waits for any upload still in flight, so no segment can arrive
// after the run has ended. Only then does it record the end.
func (m *Manager) supervise(r *run) {
	defer m.wg.Done()
	waitErr := r.proc.Wait()
	if waitErr == nil {
		m.awaitFinalUpload(r)
	}
	r.unregister()
	r.release()

	m.mu.Lock()
	reason := r.stopReason
	var err error
	switch {
	case reason == "" && waitErr != nil:
		reason = reasonError
		err = m.exitError(r, waitErr)
	case reason == "":
		reason = reasonFinished
	case reason == reasonError:
		// vod stopped a run for its own cause (a bad init upload); the process
		// exit is only the consequence, so the cause is the run's error.
		err = r.err
	}
	r.endReason = reason
	r.err = err
	r.ended = true
	m.forgetLocked(r)
	r.s.signal()
	close(r.done)
	ev := Event{Kind: "end", ID: r.s.key.ID, Stream: r.hash, RunID: r.id, Spec: r.s.key.Spec,
		StartSegment: r.start + 1, Segments: r.finished, Reason: reason,
		Duration: m.now().Sub(r.startedAt), Err: err, Running: len(m.runs)}
	if reason == reasonError {
		ev.stderrTail = m.redactedStderrTail(r)
	}
	m.emitLocked(ev)
	m.mu.Unlock()
	m.flush()
}

// awaitFinalUpload gives a run that exited cleanly a moment to deliver its last
// segment. ffmpeg does not wait for the reply to its last PUT, so it can exit
// while that request is still on its way; unregistering at once would turn the
// request away and the segment would be 404 for good (measured: about 1 run in
// 25 of the audio conversion test under load). It returns as soon as the run's
// last segment is stored. A run that really ended short, or that vod is
// stopping, waits no longer than ExitGrace.
func (m *Manager) awaitFinalUpload(r *run) {
	timer := time.NewTimer(m.cfg.ExitGrace)
	defer timer.Stop()
	for {
		m.mu.Lock()
		done := r.stopping || r.next >= r.s.key.Segments()
		ch := r.s.changed
		m.mu.Unlock()
		if done {
			return
		}
		select {
		case <-ch:
		case <-timer.C:
			return
		}
	}
}

// forgetLocked removes a run that has exited from both lists.
func (m *Manager) forgetLocked(r *run) {
	m.runs = without(m.runs, r)
	r.s.runs = without(r.s.runs, r)
}

// exitError is the Err of an "error" end: the exit status and the first
// non-empty stderr line, with the token replaced so that the URL of the run
// never reaches an event or a log.
func (m *Manager) exitError(r *run, waitErr error) error {
	cause := ""
	for _, line := range strings.Split(r.proc.StderrTail(), "\n") {
		if line = strings.TrimSpace(line); line != "" {
			cause = line
			break
		}
	}
	if r.token != "" {
		cause = strings.ReplaceAll(cause, r.token, "<token>")
	}
	if len(cause) > 200 {
		cause = cause[:200]
	}
	if cause == "" {
		return fmt.Errorf("transcode: ffmpeg exited: %w", waitErr)
	}
	return fmt.Errorf("transcode: ffmpeg exited: %w: %s", waitErr, cause)
}

// maxStderrTailLog bounds the stderr the "run failed" line carries. The tail
// is 8 KiB; a log line does not need all of it.
const maxStderrTailLog = 2000

// redactedStderrTail returns the run's stderr with the loopback token replaced
// and the end of the tail kept, so the failure line describes why ffmpeg died
// without carrying the URL a caller could replay.
func (m *Manager) redactedStderrTail(r *run) string {
	tail := strings.TrimSpace(r.proc.StderrTail())
	if r.token != "" {
		tail = strings.ReplaceAll(tail, r.token, "<token>")
	}
	if len(tail) > maxStderrTailLog {
		tail = tail[len(tail)-maxStderrTailLog:]
	}
	return tail
}

// dyingLocked returns a run that has been asked to stop and has not exited yet,
// or nil.
func (m *Manager) dyingLocked() *run {
	for _, r := range m.runs {
		if r.stopping {
			return r
		}
	}
	return nil
}

// victimLocked returns the run that want accepts, is not already stopping, and is
// the least recently used of those. A nil want accepts every run.
func (m *Manager) victimLocked(want func(*run) bool) *run {
	var best *run
	for _, r := range m.runs {
		if r.stopping || !want(r) {
			continue
		}
		if best == nil || r.lastUsed.Before(best.lastUsed) {
			best = r
		}
	}
	return best
}

// without returns a new slice that holds runs minus r. A new slice, not an
// in-place delete, so that a loop over the old one is not disturbed.
func without(runs []*run, r *run) []*run {
	out := make([]*run, 0, len(runs))
	for _, x := range runs {
		if x != r {
			out = append(out, x)
		}
	}
	return out
}

// lastElement returns the last path element of a loopback URL, which is the
// token.
func lastElement(url string) string {
	return url[strings.LastIndex(url, "/")+1:]
}

// ewma weights the new sample equally with the average so far. The estimates
// only need to follow the encoder's pace, not track it precisely.
func ewma(old, sample time.Duration) time.Duration {
	return (old + sample) / 2
}
