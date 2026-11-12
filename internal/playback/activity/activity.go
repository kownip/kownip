// Package activity records what the vod engine serves and loads: a small
// in-memory ring for GET /api/v1/activity plus a rate-limited summary log line.
//
// The recorder plugs into vod through its Hooks. Hooks run on the request path,
// so they only convert the event and try a non-blocking send: when the queue is
// full the event is dropped and counted, never waited for.
package activity

import (
	"log/slog"
	"sync"
	"sync/atomic"
	"time"

	"github.com/kownip/moss/internal/vodengine"
)

const (
	// queueSize bounds the hook-to-consumer handoff. Events beyond it are
	// dropped rather than slowing vod down.
	queueSize = 1024
	// ringSize bounds the recent-activity history and the endpoint's max limit.
	ringSize = 256

	defaultLogInterval = 10 * time.Second
	// timeFormat is RFC3339 with fixed millisecond precision.
	timeFormat = "2006-01-02T15:04:05.000Z07:00"
)

// Options tune a Recorder. The zero value is the production configuration.
type Options struct {
	// LogInterval is the shortest time between two summary lines. Zero means
	// 10 seconds.
	LogInterval time.Duration
	// Now is the clock used for event timestamps and the log interval. Nil
	// means time.Now; tests inject a fake so they need not sleep.
	Now func() time.Time
}

// Event is one request or load, as exposed by GET /api/v1/activity. Fields
// that do not apply to the event's type stay empty and are omitted.
type Event struct {
	Time   string `json:"time"`
	Type   string `json:"type"`
	FileID string `json:"file_id"`

	// Requests.
	Kind    string `json:"kind,omitempty"`
	Segment int    `json:"segment,omitempty"`
	Status  int    `json:"status,omitempty"`
	Bytes   int64  `json:"bytes,omitempty"`
	Range   bool   `json:"range,omitempty"`

	// Loads.
	Source    string `json:"source,omitempty"`
	BytesRead int64  `json:"bytes_read,omitempty"`

	// Transcodes. TranscodeKind is vod's "start", "end" or "reject"; Type is
	// "transcode". RunID is 0 and Stream is empty for a reject.
	TranscodeKind string `json:"transcode_kind,omitempty"`
	Stream        string `json:"stream,omitempty"`
	RunID         uint64 `json:"run_id,omitempty"`
	Reason        string `json:"reason,omitempty"`
	StartSegment  int    `json:"start_segment,omitempty"`
	Segments      int    `json:"segments,omitempty"`
	Running       int    `json:"running,omitempty"`
	Codec         string `json:"codec,omitempty"`
	MaxHeight     int    `json:"max_height,omitempty"`
	MaxBitrateBPS uint64 `json:"max_bitrate_bps,omitempty"`
	BurnSubtitle  int    `json:"burn_subtitle,omitempty"`
	// Encoder is the hardware backend a transcode start uses; empty means
	// software.
	Encoder string `json:"encoder,omitempty"`

	DurationMS int64  `json:"duration_ms"`
	Error      string `json:"error,omitempty"`
}

// Recorder consumes vod hooks into a recent-activity ring and a summary log
// line. It is safe for concurrent use by hooks.
type Recorder struct {
	log      *slog.Logger
	interval time.Duration
	now      func() time.Time

	events    chan Event
	stop      chan struct{}
	done      chan struct{}
	closed    atomic.Bool
	closeOnce sync.Once
	dropped   atomic.Int64

	mu     sync.Mutex
	ring   [ringSize]Event
	pos    int // next slot to write
	length int

	// The consumer goroutine owns the running totals below; the mutex is not
	// needed for them.
	requests    int64
	bytes       int64
	errors      int64
	loads       int64
	transcodes  int64
	lastDropped int64
	lastLog     time.Time
}

// New builds a Recorder and starts its consumer goroutine. Call Close to stop
// it. A nil logger suppresses the summary line.
func New(logger *slog.Logger, opts Options) *Recorder {
	r := newRecorder(logger, opts)
	go r.run()
	return r
}

// newRecorder builds the recorder without starting the consumer. Tests use it
// to exercise the hook path while nothing drains the queue.
func newRecorder(logger *slog.Logger, opts Options) *Recorder {
	if opts.LogInterval <= 0 {
		opts.LogInterval = defaultLogInterval
	}
	if opts.Now == nil {
		opts.Now = time.Now
	}
	r := &Recorder{
		log:      logger,
		interval: opts.LogInterval,
		now:      opts.Now,
		events:   make(chan Event, queueSize),
		stop:     make(chan struct{}),
		done:     make(chan struct{}),
	}
	r.lastLog = r.now()
	return r
}

// Hooks returns the vod hooks to install on the engine.
func (r *Recorder) Hooks() vodengine.Hooks {
	return vodengine.Hooks{OnRequest: r.onRequest, OnLoad: r.onLoad, OnTranscode: r.onTranscode}
}

func (r *Recorder) onRequest(e vodengine.RequestEvent) {
	r.push(Event{
		Time:       r.now().UTC().Format(timeFormat),
		Type:       "request",
		FileID:     e.ID,
		Kind:       e.Kind,
		Segment:    e.Segment,
		Status:     e.Status,
		Bytes:      e.Bytes,
		Range:      e.Range,
		DurationMS: e.Duration.Milliseconds(),
		Error:      errText(e.Err),
	})
}

func (r *Recorder) onLoad(e vodengine.LoadEvent) {
	r.push(Event{
		Time:       r.now().UTC().Format(timeFormat),
		Type:       "load",
		FileID:     e.ID,
		Source:     e.Source,
		BytesRead:  e.BytesRead,
		DurationMS: e.Duration.Milliseconds(),
		Error:      errText(e.Err),
	})
}

func (r *Recorder) onTranscode(e vodengine.TranscodeEvent) {
	r.push(Event{
		Time:          r.now().UTC().Format(timeFormat),
		Type:          "transcode",
		FileID:        e.ID,
		TranscodeKind: e.Kind,
		Stream:        e.Stream,
		RunID:         e.RunID,
		Reason:        e.Reason,
		StartSegment:  e.StartSegment,
		Segments:      e.Segments,
		Running:       e.Running,
		Codec:         e.Spec.VideoCodec,
		MaxHeight:     e.Spec.MaxHeight,
		MaxBitrateBPS: e.Spec.MaxBitrateBPS,
		BurnSubtitle:  e.Spec.BurnSubtitle,
		Encoder:       e.Encoder,
		DurationMS:    e.Duration.Milliseconds(),
		Error:         errText(e.Err),
	})
}

// push never blocks: a full queue drops the event and counts it.
func (r *Recorder) push(e Event) {
	if r.closed.Load() {
		return
	}
	select {
	case r.events <- e:
	default:
		r.dropped.Add(1)
	}
}

func (r *Recorder) run() {
	defer close(r.done)
	for {
		select {
		case e := <-r.events:
			r.record(e)
		case <-r.stop:
			// Keep what the hooks already handed over before shutting down.
			for {
				select {
				case e := <-r.events:
					r.record(e)
				default:
					return
				}
			}
		}
	}
}

// record adds e to the ring, updates the log counters and flushes the summary
// line when the interval has passed.
func (r *Recorder) record(e Event) {
	r.mu.Lock()
	r.ring[r.pos] = e
	r.pos = (r.pos + 1) % ringSize
	if r.length < ringSize {
		r.length++
	}
	r.mu.Unlock()

	switch e.Type {
	case "request":
		r.requests++
		r.bytes += e.Bytes
		if e.Status >= 400 || e.Error != "" {
			r.errors++
		}
	case "load":
		r.loads++
		if e.Error != "" {
			r.errors++
		}
	case "transcode":
		r.transcodes++
		if e.Error != "" {
			r.errors++
		}
	}
	r.maybeLog()
}

// maybeLog writes at most one line per interval. It is called only from the
// consumer, so an idle recorder prints nothing.
func (r *Recorder) maybeLog() {
	now := r.now()
	if now.Sub(r.lastLog) < r.interval {
		return
	}
	dropped := r.dropped.Load()
	sinceDropped := dropped - r.lastDropped
	if r.requests == 0 && r.bytes == 0 && r.errors == 0 && r.loads == 0 &&
		r.transcodes == 0 && sinceDropped == 0 {
		return
	}
	r.lastLog = now
	r.lastDropped = dropped
	if r.log != nil {
		r.log.Info("playback activity",
			"requests", r.requests,
			"bytes", r.bytes,
			"errors", r.errors,
			"loads", r.loads,
			"transcodes", r.transcodes,
			"dropped", sinceDropped,
		)
	}
	r.requests, r.bytes, r.errors, r.loads, r.transcodes = 0, 0, 0, 0, 0
}

// snapshot returns up to limit events, newest first, and the total number of
// dropped events.
func (r *Recorder) snapshot(limit int) ([]Event, int64) {
	r.mu.Lock()
	defer r.mu.Unlock()
	n := limit
	if n > r.length {
		n = r.length
	}
	items := make([]Event, 0, n)
	for i := 0; i < n; i++ {
		idx := (r.pos - 1 - i + ringSize) % ringSize
		items = append(items, r.ring[idx])
	}
	return items, r.dropped.Load()
}

// Recent returns up to limit events, newest first, and the total number of
// dropped events. Other packages use it to summarise activity.
func (r *Recorder) Recent(limit int) ([]Event, int64) { return r.snapshot(limit) }

// Close stops the consumer, after recording the events already queued, and
// waits for it. It is idempotent; hooks after Close are dropped silently.
func (r *Recorder) Close() error {
	r.closeOnce.Do(func() {
		r.closed.Store(true)
		close(r.stop)
		<-r.done
	})
	return nil
}

func errText(err error) string {
	if err == nil {
		return ""
	}
	return err.Error()
}
