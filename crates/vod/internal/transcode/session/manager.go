// Package session decides which ffmpeg process produces which segment. A media
// request is answered by one Segment call: it returns a cached segment, waits
// for a run that is about to produce it, or starts a run there. The rest of the
// package keeps that cheap without leaving encoders running that nobody uses:
// runs are shared by viewers at the same position, merged when they catch up,
// paused or stopped when they run too far ahead, and reaped when idle.
//
// Why one mutex: each decision reads several runs and streams at once (whether a
// run reaches a segment, whether a slot is free, which run is idle), and they
// must see one consistent state. The lock is never held while waiting for ffmpeg
// or for an upload body. Two calls do run under it, the Opener and the loopback
// Register, and both must stay quick: they are made once per run start.
package session

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"sync"
	"time"

	"github.com/kownip/vod/internal/transcode/ffargs"
	"github.com/kownip/vod/internal/transcode/initcache"
	"github.com/kownip/vod/internal/transcode/loopback"
	"github.com/kownip/vod/internal/transcode/policy"
	"github.com/kownip/vod/internal/transcode/proc"
	"github.com/kownip/vod/internal/transcode/spec"
	"github.com/kownip/vod/internal/transcode/store"
)

var (
	ErrBusy    = errors.New("transcode: concurrency cap reached")    // 503, Retry-After: 5
	ErrTimeout = errors.New("transcode: segment not ready in time")  // 503, Retry-After: 2
	ErrEncoder = errors.New("transcode: encoder failed")             // 502
	ErrPastEnd = errors.New("transcode: segment past end of output") // 404
	ErrClosed  = errors.New("transcode: manager closed")             // 503
	// ErrCodecUnavailable: HEVC and AV1 are encoded by hardware only, and no
	// usable hardware encoder has the codec (backlog B8 P7). 404.
	ErrCodecUnavailable = errors.New("transcode: no hardware encoder for the codec")
	// ErrHDRUnavailable: the source is HDR and no tone-mapping chain passed the
	// probe for the encoder that would run it (plan §10). 404.
	ErrHDRUnavailable = errors.New("transcode: no tone-mapping chain for the HDR source")
)

// Reasons a run ends with. The first group is set by vod when it stops a run;
// "finished" and "error" are the process's own outcome.
const (
	reasonSeek     = "seek"
	reasonMerged   = "merged"
	reasonAhead    = "ahead"
	reasonIdle     = "idle"
	reasonEvicted  = "evicted"
	reasonClosed   = "closed"
	reasonInit     = "init"
	reasonFinished = "finished"
	reasonError    = "error"
	reasonBusy     = "busy"
)

const (
	// stopGrace is how long a stopped ffmpeg may take to exit after SIGTERM
	// before it is killed. It bounds how long a request can wait for a slot.
	stopGrace = 2 * time.Second
	// failureMemo is how long a segment whose run failed for real is refused
	// without a new start, so that a broken file does not spawn a process per
	// request.
	failureMemo = 10 * time.Second
	// maxReplans bounds how often one request plans again after its run was
	// stopped under it. A run stopped by vod is not a failure, but a request
	// that keeps losing its run should not wait forever.
	maxReplans = 3
	// defaultStartup is the startup estimate before any run has finished a
	// segment.
	defaultStartup = 3 * time.Second
)

// Registrar hands a run its loopback URLs. *loopback.Server satisfies it.
type Registrar interface {
	Register(f loopback.File, modTime time.Time, onUpload loopback.UploadFunc) (loopback.Run, func())
}

// Opener leases the source File for the run's lifetime. release is called
// exactly once, after ffmpeg has exited and the run's token is unregistered.
type Opener func(ctx context.Context) (f loopback.File, modTime time.Time, release func(), err error)

// Event is the internal mirror of vod.TranscodeEvent. Kind is "start", "end" or
// "reject". Every "start" is followed by exactly one "end" with the same RunID.
// StartSegment is the 1-based wire number, as the public event reports it.
type Event struct {
	Kind         string
	ID           string
	Stream       string
	Encoder      string // "" = software, else the hardware backend of the stream
	EncoderWhy   string // "start": why the policy chose that encoder
	RunID        uint64
	Spec         spec.Spec
	StartSegment int
	Segments     int
	Reason       string
	Duration     time.Duration
	Err          error
	Running      int
	// stderrTail is the redacted stderr of an "error" end, kept for the log
	// line only: the public event carries the short Err, never the whole tail.
	stderrTail string
}

// Config is the Manager's wiring and limits. Zero durations and counts take the
// defaults named in each comment.
type Config struct {
	FFmpeg string
	Cache  *store.Cache // built by the caller from TranscodeOptions
	// Inits is the tiered init cache for fMP4 streams. nil = memory only.
	Inits initcache.Store
	// FFmpegVersion is the detected version line; it is part of the init key.
	FFmpegVersion  string
	MaxConcurrent  int // running ffmpeg processes; 0 = unlimited
	IdleTimeout    time.Duration
	SegmentTimeout time.Duration
	MaxAhead       int // segments a run may get ahead of its furthest viewer; 0 = 15
	Threads        int
	Preset         string // x264 preset; "" = "veryfast"
	// Policy chooses the encoder of a new stream (plan §8.4); nil means software.
	// It is called once per stream, at its first request, so a probe that
	// finishes later only affects new streams. PolicyBase supplies the parts of
	// the input the engine owns (mode, probe report, limits); the Manager adds the
	// stream's own facts, the hardware streams in use and the degraded backends.
	Policy     func(policy.Input) policy.Decision
	PolicyBase func() policy.Input
	Starter    proc.Starter // nil = proc.ExecStarter()
	Loopback   Registrar    // *loopback.Server in production
	Logger     *slog.Logger // nil = slog.Default()
	// OnEvent receives events in order and never concurrently. It runs with the
	// Manager's lock released, so it may call Running, but it must not call
	// Segment or Close.
	OnEvent      func(Event)
	Now          func() time.Time // nil = time.Now
	ReapInterval time.Duration    // 0 = 5 s
	// ExitGrace is how long a run that exited cleanly before its last segment
	// is given for that segment's upload to arrive. 0 = 2 s.
	ExitGrace time.Duration
}

// Manager owns every stream and every ffmpeg run of one process.
type Manager struct {
	cfg Config

	// mu guards everything below and the state of every run and stream.
	mu      sync.Mutex
	streams map[string]*stream
	// pinned remembers the encoder a stream (by its software-form hash) first
	// got, so a probe that finishes mid-playback cannot move it (plan §8.1).
	pinned  map[string]pinnedEncoder
	health  *policy.Health
	runs    []*run // every process not yet ended, stopping ones included
	closed  bool
	nextRun uint64
	events  []Event

	deliver  sync.Mutex     // serialises OnEvent, so events leave in queue order
	wg       sync.WaitGroup // one per supervisor goroutine
	reapStop chan struct{}
	reapDone chan struct{}
}

// New starts a Manager and its idle reaper.
func New(cfg Config) (*Manager, error) {
	if cfg.FFmpeg == "" {
		return nil, errors.New("transcode session: FFmpeg path is empty")
	}
	if cfg.Cache == nil {
		return nil, errors.New("transcode session: Cache is nil")
	}
	if cfg.Loopback == nil {
		return nil, errors.New("transcode session: Loopback is nil")
	}
	if cfg.MaxConcurrent < 0 || cfg.IdleTimeout < 0 || cfg.SegmentTimeout < 0 ||
		cfg.MaxAhead < 0 || cfg.Threads < 0 || cfg.ReapInterval < 0 || cfg.ExitGrace < 0 {
		return nil, errors.New("transcode session: negative limit")
	}
	if cfg.IdleTimeout == 0 {
		cfg.IdleTimeout = 60 * time.Second
	}
	if cfg.SegmentTimeout == 0 {
		cfg.SegmentTimeout = 30 * time.Second
	}
	if cfg.MaxAhead == 0 {
		cfg.MaxAhead = 15
	}
	if cfg.Preset == "" {
		cfg.Preset = "veryfast"
	}
	if cfg.ReapInterval == 0 {
		cfg.ReapInterval = 5 * time.Second
	}
	if cfg.ExitGrace == 0 {
		cfg.ExitGrace = 2 * time.Second
	}
	if cfg.Starter == nil {
		cfg.Starter = proc.ExecStarter()
	}
	if cfg.Logger == nil {
		cfg.Logger = slog.Default()
	}
	if cfg.Now == nil {
		cfg.Now = time.Now
	}
	if cfg.OnEvent == nil {
		cfg.OnEvent = func(Event) {}
	}
	if cfg.Inits == nil {
		// A caller that wires no init tier still gets working fMP4: the init of
		// the first run of a stream is kept for the life of this Manager.
		cfg.Inits = newMemInits()
	}
	m := &Manager{
		cfg:      cfg,
		streams:  make(map[string]*stream),
		pinned:   make(map[string]pinnedEncoder),
		health:   policy.NewHealth(),
		reapStop: make(chan struct{}),
		reapDone: make(chan struct{}),
	}
	go m.reapLoop()
	return m, nil
}

// Segment returns segment k (0-based) of the stream, held: the caller serves it
// and then closes it. It is steps 1 to 8 of plan §7.6.
func (m *Manager) Segment(ctx context.Context, key StreamKey, open Opener, k int) (store.Segment, error) {
	key, err := m.pin(key)
	if err != nil {
		return nil, err
	}
	if k < 0 || k >= key.Segments() {
		return nil, ErrPastEnd
	}
	timer := time.NewTimer(m.cfg.SegmentTimeout)
	defer timer.Stop()
	hash := key.Hash()
	replans := 0
	for {
		m.mu.Lock()
		r, busy, seg, err := m.planLocked(ctx, key, hash, open, k)
		m.mu.Unlock()
		m.flush()
		if seg != nil || err != nil {
			return seg, err
		}
		if busy != nil {
			// Capacity is full of runs that are being stopped. Plan again once
			// one of them has exited.
			select {
			case <-busy:
				continue
			case <-timer.C:
				return nil, ErrTimeout
			case <-ctx.Done():
				return nil, ctx.Err()
			}
		}
		seg, replan, err := m.await(ctx, timer, hash, k, r)
		if !replan {
			if err != nil && errors.Is(err, ErrEncoder) {
				if sw, ok := m.downgrade(key, hash); ok {
					key, hash = sw, sw.Hash()
					continue
				}
			}
			return seg, err
		}
		if replans == maxReplans {
			return nil, ErrTimeout
		}
		replans++
	}
}

// planLocked is steps 2 to 7. It returns exactly one of: a cached segment, an
// error, a channel to wait on while capacity is busy, or a run to wait for. In
// the last case the run's waiter count already includes this request.
func (m *Manager) planLocked(ctx context.Context, key StreamKey, hash string, open Opener, k int) (*run, <-chan struct{}, store.Segment, error) {
	if m.closed {
		return nil, nil, nil, ErrClosed
	}
	s := m.streamLocked(key, hash)
	now := m.now()
	gap := gapMax(key.SegmentMS)

	// Step 3: this request touches every run whose range covers k.
	for _, r := range s.runs {
		if r.start <= k && k <= r.next+gap {
			r.lastUsed = now
			if k > r.lastK {
				r.lastK = k
			}
			r.used++
			if r.paused && r.next-k <= m.cfg.MaxAhead/2 {
				m.resumeLocked(r)
			}
		}
	}

	// Step 4.
	if seg, ok := m.cfg.Cache.Open(hash, k); ok {
		return nil, nil, seg, nil
	}

	// Step 5.
	if r := m.reachingLocked(s, k, gap); r != nil {
		r.waiters++
		return r, nil, nil, nil
	}

	// Step 6.
	if at, ok := s.failedAt[k]; ok && now.Sub(at) < failureMemo {
		return nil, nil, nil, ErrEncoder
	}

	// Step 7.
	return m.startLocked(ctx, key, hash, s, open, k, false)
}

// startLocked is step 7: free a slot if one can be freed, then start a run at k.
// It returns a busy channel instead of a run when the caller must wait for a
// run that is being stopped first. initOnly marks a run that Init started: it is
// counted as an init waiter rather than a segment waiter, and its own upload of
// the init stops it (see initUpload).
func (m *Manager) startLocked(ctx context.Context, key StreamKey, hash string, s *stream, open Opener, k int, initOnly bool) (*run, <-chan struct{}, store.Segment, error) {
	// 7a. A scrubbing viewer leaves runs nobody waits for and nobody used. An
	// init request counts as a waiter here, so a run that only exists to produce
	// an init is not torn down under the request that started it; if the init
	// waiter did lose the run it would have to plan again and could race the
	// start that replaced it. At the capacity cap (7b) that run is still
	// reclaimable as abandoned, and the init request then replans onto whatever
	// run takes its place: every fMP4 run uploads the same init (plan T10).
	for _, r := range s.runs {
		if r.waiters == 0 && r.initWaiters == 0 && r.used == 0 {
			m.stopLocked(r, reasonSeek)
		}
	}
	// A new process starts only after every stopping one has exited, so that at
	// most one dying run overlaps a new one and the count below is exact.
	if d := m.dyingLocked(); d != nil {
		return nil, d.done, nil, nil
	}

	// 7b. At the cap, reclaim an abandoned run, then an idle one. A run with
	// waiters or recent use is never stopped to make room.
	if max := m.cfg.MaxConcurrent; max > 0 && len(m.runs) >= max {
		if v := m.victimLocked(func(r *run) bool { return r.waiters == 0 && r.used == 0 }); v != nil {
			m.stopLocked(v, reasonSeek)
			return nil, v.done, nil, nil
		}
		idle := m.now().Add(-m.cfg.IdleTimeout / 2)
		if v := m.victimLocked(func(r *run) bool {
			return r.waiters == 0 && r.initWaiters == 0 && r.lastUsed.Before(idle)
		}); v != nil {
			m.stopLocked(v, reasonEvicted)
			return nil, v.done, nil, nil
		}
		m.emitLocked(Event{Kind: "reject", ID: key.ID, Stream: hash, Spec: key.Spec,
			StartSegment: k + 1, Reason: reasonBusy, Running: len(m.runs)})
		return nil, nil, nil, ErrBusy
	}

	// 7c.
	now := m.now()
	f, modTime, release, err := open(ctx)
	if err != nil {
		if ctx.Err() != nil {
			// The viewer went away while the source was opening: not an encoder
			// failure, and not a 502.
			return nil, nil, nil, ctx.Err()
		}
		return nil, nil, nil, fmt.Errorf("%w: open source: %w", ErrEncoder, err)
	}
	m.nextRun++
	r := &run{
		s:         s,
		hash:      hash,
		segs:      key.Segments(),
		id:        m.nextRun,
		startedAt: now,
		lastMark:  now,
		lastUsed:  now,
		start:     k,
		next:      k,
		lastK:     k,
		done:      make(chan struct{}),
		fmp4:      key.FMP4,
		initKey:   m.initKey(key, hash),
		initOnly:  initOnly,
	}
	if initOnly {
		r.initWaiters = 1
	} else {
		r.waiters = 1
	}
	lr, unregister := m.cfg.Loopback.Register(f, modTime, m.uploadFunc(r))
	argv := m.argvFor(key, k, lr.InputURL, lr.OutputBase)
	p, err := m.cfg.Starter.Start(context.Background(), argv, "")
	if err != nil {
		unregister()
		release()
		s.failedAt[k] = now
		return nil, nil, nil, fmt.Errorf("%w: start ffmpeg: %w", ErrEncoder, err)
	}
	m.cfg.Logger.Debug("transcode: ffmpeg started",
		"id", key.ID, "run", r.id, "start_segment", k+1, "pid", p.Pid())
	r.proc = p
	r.unregister = unregister
	r.release = release
	r.token = lastElement(lr.InputURL)
	m.runs = append(m.runs, r)
	s.runs = append(s.runs, r)
	m.wg.Add(1)
	go m.supervise(r)
	m.emitLocked(Event{Kind: "start", ID: key.ID, Stream: hash, Encoder: string(key.Encoder.Backend), EncoderWhy: m.whyLocked(key), RunID: r.id, Spec: key.Spec,
		StartSegment: k + 1, Running: len(m.runs)})
	return r, nil, nil, nil
}

// jobFor builds the ffmpeg job of a run of key at start, on top of the URLs the
// loopback handed out. It is the one place the job is built, so the argv of a
// run and the init key's fingerprint cannot drift apart.
func (m *Manager) jobFor(key StreamKey, start int, inputURL, outputBase string) ffargs.Job {
	return ffargs.Job{
		FFmpeg:       m.cfg.FFmpeg,
		InputURL:     inputURL,
		StartSegment: start,
		SegmentMS:    key.SegmentMS,
		VideoPos:     key.VideoPos,
		AudioPos:     key.AudioPos,
		BurnPos:      key.BurnPos,
		SrcWidth:     key.SrcWidth,
		SrcHeight:    key.SrcHeight,
		Spec:         key.Spec,
		Preset:       m.cfg.Preset,
		Threads:      m.cfg.Threads,
		OutputBase:   outputBase,
		FMP4:         key.FMP4,
		Encoder:      key.Encoder,
		ToneMap:      key.ToneMap,
	}
}

// whyLocked is the policy reason recorded for key's stream.
func (m *Manager) whyLocked(key StreamKey) string {
	base := key
	base.Encoder = ffargs.Profile{}
	return m.pinned[base.Hash()].reason
}

// pinnedEncoder is a stream's encoder decision, kept for the stream's life.
type pinnedEncoder struct {
	profile ffargs.Profile
	reason  string
	toneMap ffargs.ToneMap // HDR streams: the chain this encoder runs
	swTM    ffargs.ToneMap // HDR streams: the software chain a restart would use, "" = none
}

// pin gives a video stream its encoder: the one it already has, or the one the
// policy picks now (plan §8.1). Audio-only streams never use hardware.
func (m *Manager) pin(key StreamKey) (StreamKey, error) {
	if key.AudioOnly() || key.Encoder.Hardware() {
		return key, nil
	}
	if m.cfg.Policy == nil {
		if key.Spec.VideoCodec != "" && key.Spec.VideoCodec != "h264" {
			return key, ErrCodecUnavailable
		}
		if key.HDR {
			return key, ErrHDRUnavailable
		}
		return key, nil
	}
	base := key.Hash()
	m.mu.Lock()
	p, ok := m.pinned[base]
	if !ok {
		in := policy.Input{}
		if m.cfg.PolicyBase != nil {
			in = m.cfg.PolicyBase()
		}
		in.Intent = policy.Intent(key.Intent)
		in.Burn = key.BurnPos >= 0
		in.Codec = key.Spec.VideoCodec
		in.Source.HDR = key.HDR
		in.SegmentMS = key.SegmentMS
		in.Source.Width, in.Source.Height = key.SrcWidth, key.SrcHeight
		in.Degraded = m.health.Degraded(m.now())
		for _, e := range m.pinned {
			if e.profile.Hardware() {
				in.HWInUse++
			}
		}
		d := m.cfg.Policy(in)
		if d.Reason == policy.ReasonCodecUnavailable {
			m.mu.Unlock()
			return key, ErrCodecUnavailable
		}
		if key.HDR && d.ToneMap == ffargs.ToneMapNone {
			m.mu.Unlock()
			return key, ErrHDRUnavailable
		}
		p = pinnedEncoder{profile: d.Profile, reason: d.Reason, toneMap: d.ToneMap, swTM: in.ToneMap["software"]}
		m.pinned[base] = p
	}
	m.mu.Unlock()
	key.Encoder, key.ToneMap = p.profile, p.toneMap
	return key, nil
}

// downgrade is fallback item 6 (plan §9): a hardware run failed before the
// stream served any segment, so the stream restarts in software, once, and the
// waiting request gets its segment. It returns the software key and true when
// it applied.
func (m *Manager) downgrade(key StreamKey, hash string) (StreamKey, bool) {
	// HEVC and AV1 have no software encoder to restart in.
	if !key.Encoder.Hardware() || key.Spec.VideoCodec != "h264" {
		return key, false
	}
	base := key
	base.Encoder, base.ToneMap = ffargs.Profile{}, ffargs.ToneMapNone
	m.mu.Lock()
	defer m.mu.Unlock()
	if s := m.streams[hash]; s != nil && s.served {
		return key, false
	}
	// An HDR stream restarts only where a software chain exists.
	sw := m.pinned[base.Hash()].swTM
	if key.HDR && sw == ffargs.ToneMapNone {
		return key, false
	}
	base.ToneMap = sw
	m.pinned[base.Hash()] = pinnedEncoder{reason: policy.ReasonHardwareFailed, toneMap: sw, swTM: sw}
	return base, true
}

// argvFor is the ffmpeg argv of a run: the video transcode, or for an
// audio-only key (backlog B7) the audio rendition. Both the run and the init
// fingerprint go through it.
func (m *Manager) argvFor(key StreamKey, start int, inputURL, outputBase string) []string {
	if key.AudioOnly() {
		return ffargs.BuildAudio(ffargs.AudioJob{
			FFmpeg:       m.cfg.FFmpeg,
			InputURL:     inputURL,
			StartSegment: start,
			SegmentMS:    key.SegmentMS,
			AudioPos:     key.AudioPos,
			Spec:         key.Audio,
			Threads:      m.cfg.Threads,
			OutputBase:   outputBase,
		})
	}
	return ffargs.Build(m.jobFor(key, start, inputURL, outputBase))
}

// initKey names the stream's init row: the stream hash, the ffmpeg build and the
// arguments that do not depend on the start segment (plan T10). An ffmpeg
// upgrade or a changed encoder setting therefore misses an older row instead of
// pairing an old init with new segments.
func (m *Manager) initKey(key StreamKey, hash string) initcache.Key {
	return initcache.Key{
		Stream: hash,
		FFmpeg: m.cfg.FFmpegVersion,
		Args:   m.fingerprintFor(key),
	}
}

// fingerprintFor is ffargs.Fingerprint for the key's kind of run.
func (m *Manager) fingerprintFor(key StreamKey) string {
	if key.AudioOnly() {
		return ffargs.FingerprintAudio(ffargs.AudioJob{
			FFmpeg: m.cfg.FFmpeg, SegmentMS: key.SegmentMS, AudioPos: key.AudioPos, Spec: key.Audio, Threads: m.cfg.Threads,
		})
	}
	return ffargs.Fingerprint(m.jobFor(key, 0, "in", "out"))
}

// Touch refreshes the idle clock of the stream's runs. The playlist request calls
// it, because a viewer that is reading the playlist is still watching.
// HDROK reports whether any tone-mapping chain passed the probe, so an HDR
// source can be served at all. Which chain a stream gets is decided per stream.
func (m *Manager) HDROK() bool {
	if m == nil || m.cfg.Policy == nil || m.cfg.PolicyBase == nil {
		return false
	}
	return len(m.cfg.PolicyBase().ToneMap) > 0
}

func (m *Manager) Touch(key StreamKey) {
	m.mu.Lock()
	defer m.mu.Unlock()
	if p, ok := m.pinned[key.Hash()]; ok && !key.AudioOnly() {
		key.Encoder, key.ToneMap = p.profile, p.toneMap
	}
	s := m.streams[key.Hash()]
	if s == nil {
		return
	}
	now := m.now()
	for _, r := range s.runs {
		r.lastUsed = now
	}
}

// Running is the number of ffmpeg processes alive, stopping ones included.
func (m *Manager) Running() int {
	m.mu.Lock()
	defer m.mu.Unlock()
	return len(m.runs)
}

// Close stops every run with reason "closed", waits for their supervisors (up
// to ctx), and delivers the remaining events. The caller closes the cache after.
// A second call returns nil.
func (m *Manager) Close(ctx context.Context) error {
	m.mu.Lock()
	if m.closed {
		m.mu.Unlock()
		return nil
	}
	m.closed = true
	for _, r := range m.runs {
		m.stopLocked(r, reasonClosed)
	}
	m.mu.Unlock()

	close(m.reapStop)
	<-m.reapDone

	drained := make(chan struct{})
	go func() {
		m.wg.Wait()
		close(drained)
	}()
	var err error
	select {
	case <-drained:
	case <-ctx.Done():
		err = ctx.Err()
	}
	m.flush()
	return err
}

// await is step 8. It blocks until the run has produced segment k, has ended, or
// the request's timer or context fires. replan is true when the run ended for a
// reason vod chose and the request must plan again.
func (m *Manager) await(ctx context.Context, timer *time.Timer, hash string, k int, r *run) (store.Segment, bool, error) {
	for {
		m.mu.Lock()
		if seg, ok := m.cfg.Cache.Open(hash, k); ok {
			r.waiters--
			r.used++
			m.mu.Unlock()
			return seg, false, nil
		}
		if r.ended {
			r.waiters--
			var (
				replan bool
				err    error
			)
			switch r.endReason {
			case reasonClosed:
				err = ErrClosed
			case reasonFinished:
				if k >= r.next {
					err = ErrPastEnd
				} else {
					replan = true
				}
			case reasonError:
				// Through the map, not r.s: the reaper may have dropped the stream
				// object, and the memo must live in the one that is looked up.
				m.streamLocked(r.s.key, hash).failedAt[k] = m.now()
				if r.s.key.Encoder.Hardware() {
					m.health.Fail(string(r.s.key.Encoder.Backend), m.now())
				}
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
			r.waiters--
			m.mu.Unlock()
			return nil, false, ErrTimeout
		case <-ctx.Done():
			m.mu.Lock()
			r.waiters--
			m.mu.Unlock()
			return nil, false, ctx.Err()
		}
	}
}

func (m *Manager) reapLoop() {
	defer close(m.reapDone)
	t := time.NewTicker(m.cfg.ReapInterval)
	defer t.Stop()
	for {
		select {
		case <-m.reapStop:
			return
		case <-t.C:
			m.reap()
		}
	}
}

// reap stops every run that no request has used for IdleTimeout and that no
// request is waiting on. It is per run: an encoder whose viewer left stops even
// when another viewer keeps the stream active. It also drops stream state that
// no run or failure memo needs any more.
func (m *Manager) reap() {
	m.mu.Lock()
	defer m.mu.Unlock()
	now := m.now()
	for _, r := range m.runs {
		if !r.stopping && r.waiters == 0 && r.initWaiters == 0 && now.Sub(r.lastUsed) > m.cfg.IdleTimeout {
			m.stopLocked(r, reasonIdle)
		}
	}
	for hash, s := range m.streams {
		for k, at := range s.failedAt {
			if now.Sub(at) >= failureMemo {
				delete(s.failedAt, k)
			}
		}
		if len(s.runs) == 0 && len(s.failedAt) == 0 {
			delete(m.streams, hash)
			k := s.key
			k.Encoder = ffargs.Profile{}
			delete(m.pinned, k.Hash())
		}
	}
}

// flush delivers queued events in order. Only one goroutine delivers at a time,
// and a caller returns only after every event queued before it has been
// delivered, so a Close that returns has delivered every "end".
func (m *Manager) flush() {
	m.deliver.Lock()
	defer m.deliver.Unlock()
	for {
		m.mu.Lock()
		if len(m.events) == 0 {
			m.mu.Unlock()
			return
		}
		e := m.events[0]
		m.events = m.events[1:]
		m.mu.Unlock()
		m.cfg.OnEvent(e)
		m.logEvent(e)
	}
}

// logEvent writes one lifecycle line per event, outside the Manager's lock so
// a slow handler cannot stall planning: a start, a normal end and a reject are
// Info; an error end is Warn with the redacted stderr tail. No line carries the
// run's URL token or its ffmpeg argument list.
func (m *Manager) logEvent(e Event) {
	switch e.Kind {
	case "start":
		m.cfg.Logger.Info("transcode: run started",
			"id", e.ID, "run", e.RunID, "start_segment", e.StartSegment, "running", e.Running)
	case "end":
		attrs := []any{
			"id", e.ID, "run", e.RunID, "reason", e.Reason,
			"start_segment", e.StartSegment, "segments", e.Segments,
			"duration", e.Duration, "running", e.Running,
		}
		if e.Reason != reasonError {
			m.cfg.Logger.Info("transcode: run ended", attrs...)
			return
		}
		if e.Err != nil {
			attrs = append(attrs, "err", e.Err)
		}
		if e.stderrTail != "" {
			attrs = append(attrs, "stderr", e.stderrTail)
		}
		m.cfg.Logger.Warn("transcode: run failed", attrs...)
	case "reject":
		m.cfg.Logger.Info("transcode: busy",
			"id", e.ID, "start_segment", e.StartSegment, "running", e.Running)
	}
}

func (m *Manager) emitLocked(e Event) {
	m.events = append(m.events, e)
}

func (m *Manager) now() time.Time {
	return m.cfg.Now()
}

func (m *Manager) streamLocked(key StreamKey, hash string) *stream {
	s := m.streams[hash]
	if s == nil {
		s = &stream{
			key:        key,
			startupEst: defaultStartup,
			failedAt:   make(map[int]time.Time),
			changed:    make(chan struct{}),
		}
		m.streams[hash] = s
	}
	return s
}
