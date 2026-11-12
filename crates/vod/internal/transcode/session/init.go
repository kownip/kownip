package session

import (
	"context"
	"errors"
	"fmt"
	"sync"
	"time"

	"github.com/kownip/vod/internal/transcode/initcache"
)

// Init returns the fMP4 init segment of the stream: from the init cache, or from
// the first run that uploads one (plan T10). A stream that is not fMP4 has no
// init, so asking for one is a caller bug and not an encoder failure.
func (m *Manager) Init(ctx context.Context, key StreamKey, open Opener) ([]byte, error) {
	key, err := m.pin(key)
	if err != nil {
		return nil, err
	}
	if !key.FMP4 {
		return nil, errors.New("init: not an fMP4 stream")
	}
	timer := time.NewTimer(m.cfg.SegmentTimeout)
	defer timer.Stop()
	hash := key.Hash()
	ik := m.initKey(key, hash)
	replans := 0
	for {
		if m.isClosed() {
			return nil, ErrClosed
		}
		// The store is read without the lock: a database tier can be slow, and a
		// hit is the common case after the first run of a stream.
		if init, ok := m.getInit(ctx, ik); ok {
			return init, nil
		}

		m.mu.Lock()
		s := m.streamLocked(key, hash)
		r, busy, err := m.initPlanLocked(ctx, key, hash, s, open)
		m.mu.Unlock()
		m.flush()
		if err != nil {
			return nil, err
		}
		if busy != nil {
			// Capacity is full of runs that are being stopped. Plan again once
			// one of them has exited, as Segment does.
			select {
			case <-busy:
				continue
			case <-timer.C:
				return nil, ErrTimeout
			case <-ctx.Done():
				return nil, ctx.Err()
			}
		}
		init, replan, err := m.awaitInit(ctx, timer, ik, r)
		if !replan {
			if err != nil && errors.Is(err, ErrEncoder) {
				if sw, ok := m.downgrade(key, hash); ok {
					key, hash = sw, sw.Hash()
					ik = m.initKey(key, hash)
					continue
				}
			}
			return init, err
		}
		if replans == maxReplans {
			return nil, ErrTimeout
		}
		replans++
	}
}

// isClosed reports whether the Manager has been closed. The lock is taken and
// released at once, so the caller can read the store outside it.
func (m *Manager) isClosed() bool {
	m.mu.Lock()
	defer m.mu.Unlock()
	return m.closed
}

// initPlanLocked is Init's step 7. Every fMP4 run uploads the init before its
// first segment, so a run of this stream that is already alive is waited for,
// whatever its start segment; otherwise a run at segment 0 is started that stops
// as soon as its init is pinned. That run is a normal run otherwise, so a
// segment request may keep using it, and the capacity rules, the dying-run wait
// and the open/start errors are the ones of startLocked.
func (m *Manager) initPlanLocked(ctx context.Context, key StreamKey, hash string, s *stream, open Opener) (*run, <-chan struct{}, error) {
	if len(s.runs) > 0 {
		r := s.runs[0]
		r.initWaiters++
		// An init request is a viewer of the run's output: it keeps the run from
		// the reaper without counting as segment use.
		r.lastUsed = m.now()
		return r, nil, nil
	}
	r, busy, _, err := m.startLocked(ctx, key, hash, s, open, 0, true)
	return r, busy, err
}

// awaitInit is Init's step 8. A run that ended for a reason vod chose makes the
// request plan again; a run that failed for real is an encoder failure, like a
// dead segment run.
func (m *Manager) awaitInit(ctx context.Context, timer *time.Timer, ik initcache.Key, r *run) ([]byte, bool, error) {
	for {
		if init, ok := m.getInit(ctx, ik); ok {
			m.mu.Lock()
			r.initWaiters--
			m.mu.Unlock()
			return init, false, nil
		}
		m.mu.Lock()
		if r.initOK {
			// The run has the init but the store does not (its Pin failed). The
			// bytes ffmpeg uploaded are still the ones every segment of the run
			// needs.
			r.initWaiters--
			init := append([]byte(nil), r.initBytes...)
			m.mu.Unlock()
			return init, false, nil
		}
		if r.ended {
			r.initWaiters--
			var (
				replan bool
				err    error
			)
			switch r.endReason {
			case reasonClosed:
				err = ErrClosed
			case reasonError:
				err = fmt.Errorf("%w: %w", ErrEncoder, r.err)
			default:
				replan = true
			}
			m.mu.Unlock()
			return nil, replan, err
		}
		ch := r.s.changed
		m.mu.Unlock()

		select {
		case <-ch:
		case <-timer.C:
			m.mu.Lock()
			r.initWaiters--
			m.mu.Unlock()
			return nil, false, ErrTimeout
		case <-ctx.Done():
			m.mu.Lock()
			r.initWaiters--
			m.mu.Unlock()
			return nil, false, ctx.Err()
		}
	}
}

// getInit reads the pinned init for ik. A store error is a miss: the run that is
// about to upload one will fill the gap (plan T10), and the caller must never
// fail a play because a cache tier is down.
func (m *Manager) getInit(ctx context.Context, ik initcache.Key) ([]byte, bool) {
	init, ok, err := m.cfg.Inits.Get(ctx, ik)
	if err != nil {
		m.cfg.Logger.Warn("transcode: read init", "err", err)
		return nil, false
	}
	if !ok || len(init) == 0 {
		return nil, false
	}
	// The caller holds the bytes while a run may pin again; a tier is free to
	// hand out its own buffer.
	return append([]byte(nil), init...), true
}

// memInits is the memory-only tier New installs when Config.Inits is nil. It is
// the same contract as the tiered cache: first writer wins, and bytes are copied
// in and out, because every reader holds its copy while a run may still upload.
type memInits struct {
	mu   sync.Mutex
	rows map[string][]byte
}

func newMemInits() *memInits {
	return &memInits{rows: make(map[string][]byte)}
}

func (s *memInits) Get(_ context.Context, k initcache.Key) ([]byte, bool, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	init, ok := s.rows[k.String()]
	if !ok {
		return nil, false, nil
	}
	return append([]byte(nil), init...), true, nil
}

func (s *memInits) Pin(_ context.Context, k initcache.Key, init []byte) ([]byte, bool, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	id := k.String()
	if pinned, ok := s.rows[id]; ok {
		return append([]byte(nil), pinned...), false, nil
	}
	s.rows[id] = append([]byte(nil), init...)
	return append([]byte(nil), init...), true, nil
}

var _ initcache.Store = (*memInits)(nil)
