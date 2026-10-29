// Package admission bounds how many playback viewers moss lets into
// transcoding at once.
//
// Two caps apply. moss's own MOSS_TRANSCODE_MAX_STREAMS counts viewers: vod
// shares one encoder run and its finished segments between viewers of the same
// stream, so vod's process cap alone would let one popular stream use the
// whole budget. vod's MaxConcurrent is a separate cap on ffmpeg processes; a
// start that would exceed it is refused here with the same answer, instead of
// leaving the client to discover vod's 503 on its first segment. A viewer of a
// stream that is already running shares its run and is never refused by vod's
// cap.
//
// A playback session has no explicit end. A viewer slot is released when vod
// reports the matching stream's last run ended for good (idle, finished,
// closed or evicted), which is when nobody is watching it any more. A
// transient end (seek, ahead, merged, error) keeps the slot, because vod
// restarts the run for the same viewer. As a fallback for a link that never
// starts a run, the slot also expires with the signed link's TTL, after which
// the client cannot fetch anything anyway.
package admission

import (
	"fmt"
	"sync"
	"time"

	"github.com/kownip/moss/internal/vodengine"
)

// RetryAfter is the busy hint for a refused request. It matches vod's own
// Retry-After for a full concurrency cap; it is an estimate, not a promise.
const RetryAfter = 5 * time.Second

// Option configures a Limiter.
type Option func(*Limiter)

// WithOnReject installs a callback that runs whenever Admit refuses a
// request. The application uses it to count rejections in its metrics.
func WithOnReject(fn func()) Option {
	return func(l *Limiter) { l.onReject = fn }
}

// Limiter counts admitted transcode viewers and the vod runs currently alive.
// It is safe for concurrent use.
type Limiter struct {
	maxStreams int
	vodMax     int
	ttl        time.Duration
	onReject   func()

	now func() time.Time

	mu      sync.Mutex
	viewers []viewer
	running int            // vod's Running from the last transcode event
	active  map[string]int // stream key -> live vod runs
}

type viewer struct {
	key     string
	expires time.Time
}

// New builds a Limiter. maxStreams is moss's viewer cap and vodMax is vod's
// ffmpeg-process cap; zero means unlimited for either. ttl is the signed
// playback link's lifetime, the fallback slot expiry. A nil clock means
// time.Now.
func New(maxStreams, vodMax int, ttl time.Duration, opts ...Option) *Limiter {
	l := &Limiter{
		maxStreams: maxStreams,
		vodMax:     vodMax,
		ttl:        ttl,
		now:        time.Now,
		active:     map[string]int{},
	}
	for _, opt := range opts {
		opt(l)
	}
	return l
}

// SetMaxStreams changes moss's viewer cap. Zero means unlimited. Viewers
// already admitted keep their slot; the cap applies to the next Admit.
func (l *Limiter) SetMaxStreams(n int) {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.maxStreams = n
}

// SetMaxConcurrent changes vod's ffmpeg-process cap. Zero means unlimited. A
// stream already running keeps going; the cap applies to the next Admit.
func (l *Limiter) SetMaxConcurrent(n int) {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.vodMax = n
}

// SetTTL changes the fallback viewer-slot expiry used for links admitted
// afterwards. Slots already admitted keep the expiry they were given.
func (l *Limiter) SetTTL(ttl time.Duration) {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.ttl = ttl
}

// Admit reserves one viewer slot for a playback start of id at spec. It
// returns false when either cap is reached; retryAfter is the client hint for
// when to try again.
func (l *Limiter) Admit(id string, spec *vodengine.TranscodeSpec) (retryAfter time.Duration, ok bool) {
	key := streamKey(id, spec)
	l.mu.Lock()
	now := l.now()
	l.expireLocked(now)
	if l.overCapLocked(key) {
		l.mu.Unlock()
		if l.onReject != nil {
			l.onReject()
		}
		return RetryAfter, false
	}
	l.viewers = append(l.viewers, viewer{key: key, expires: now.Add(l.ttl)})
	l.mu.Unlock()
	return 0, true
}

// Active returns the number of playback viewers currently holding a slot.
// Expired slots are dropped first, so the answer follows the same clock as
// Admit. It is a snapshot for reporting; the count can change immediately.
func (l *Limiter) Active() int {
	l.mu.Lock()
	defer l.mu.Unlock()
	l.expireLocked(l.now())
	return len(l.viewers)
}

// overCapLocked reports whether a start for key must be refused. A stream
// that is already running shares a vod run, so only vod's process cap can
// refuse it; moss's viewer cap still applies because it counts viewers.
func (l *Limiter) overCapLocked(key string) bool {
	if l.maxStreams > 0 && len(l.viewers) >= l.maxStreams {
		return true
	}
	if l.vodMax > 0 && l.running >= l.vodMax && l.active[key] == 0 {
		return true
	}
	return false
}

// Observe updates the limiter from a vod transcode event. Every event carries
// the live run count, and an end event releases the viewers of that stream.
func (l *Limiter) Observe(e vodengine.TranscodeEvent) {
	key := streamKey(e.ID, &e.Spec)
	l.mu.Lock()
	defer l.mu.Unlock()
	l.running = e.Running
	switch e.Kind {
	case "start":
		l.active[key]++
	case "end":
		if l.active[key] > 1 {
			l.active[key]--
			return
		}
		delete(l.active, key)
		// Only a run that stopped for good frees its viewers. seek, ahead,
		// merged and error runs are replaced while their viewers keep
		// watching, so their slots stay until the link TTL expires.
		switch e.Reason {
		case "idle", "finished", "closed", "evicted":
			l.releaseLocked(key)
		}
	}
}

// expireLocked drops viewers whose signed link has expired.
func (l *Limiter) expireLocked(now time.Time) {
	kept := l.viewers[:0]
	for _, v := range l.viewers {
		if v.expires.After(now) {
			kept = append(kept, v)
		}
	}
	l.viewers = kept
}

// releaseLocked drops every viewer of key after its last run ended.
func (l *Limiter) releaseLocked(key string) {
	kept := l.viewers[:0]
	for _, v := range l.viewers {
		if v.key != key {
			kept = append(kept, v)
		}
	}
	l.viewers = kept
}

// streamKey identifies one transcode stream: the item plus the output spec.
// Every viewer of the same item at the same quality shares a vod run, so they
// share this key. It mirrors the fields of vod's TranscodeEvent.Spec.
func streamKey(id string, spec *vodengine.TranscodeSpec) string {
	if spec == nil {
		return id
	}
	return fmt.Sprintf("%s\x00%s\x00%d\x00%d\x00%d",
		id, spec.VideoCodec, spec.MaxHeight, spec.MaxBitrateBPS, spec.BurnSubtitle)
}
