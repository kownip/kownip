// Engine: the request pipeline. Ports the reference's state machine
// (ngx_http_vod_module.c:51-69) simplified for one file:
//
//	identify format by trying each demuxer's InitMetadataReader (mp4 then
//	mkv, ngx_http_vod_identify_format :1845) -> read+parse metadata ->
//	compute parse params (init_parse_params :1520/:1562) -> materialise the
//	frame table for the range -> run the writer.
//
// v1 simplifications (all documented, none silent):
//   - Reads: a file-backed asset retains no media bytes. MP4 reads the head +
//     moov (including moov-at-end) and serves segments from one ReadAt span
//     (C1 stage 1). MKV rebases frame offsets to absolute file positions and
//     also serves segments from one span, but its parse window is still the
//     full Cues-selected range (first cluster to EOF), so a cold MKV parse
//     reads the whole file. Per-request small windows and metadata-only MKV
//     manifests change output bytes at boundaries (D1 trailing duration, A5
//     retime successor) and for D8/BANDWIDTH aggregates — measured, see
//     docs/backlog.md C1. The reference's read-cache planner
//     (vod/input/read_cache.c) is reduced to the single span.
//   - Manifests parse the full frame table: from moov for MP4, from the
//     full-range cluster window for MKV. The reference parses almost nothing
//     for manifests under estimated durations (CONTEXT.md §6); the tables
//     produced are identical.
//   - Edit lists are ignored (vod_ignore_edit_list on, as in
//     tests/reference/nginx.conf and the module's own test config).
//   - Single file, single clip, single sequence, VOD only (CONTEXT.md §8
//     non-goals: no mapping backends, no multi-sequence ABR, no live).
package httpx

import (
	"context"
	"errors"
	"io"
	"log/slog"
	"net/http"
	"sort"
	"sync"
	"sync/atomic"
	"time"

	"github.com/kownip/vod/internal/codec"
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/mkv"
	"github.com/kownip/vod/internal/mp4"
	"github.com/kownip/vod/internal/segment"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/subtitles"
	"github.com/kownip/vod/internal/transcode/loopback"
	"github.com/kownip/vod/internal/transcode/session"
)

// Engine serves parsed routes. All request logic lives here so cmd/vod stays
// free of it.
type Engine struct {
	src             source.Source
	segConf         *segment.Conf
	cache           *metaCache
	maxMetadataSize uint64
	// revalidate is the staleness window: a cached entry older than this is
	// re-checked on the next request with one Source.Open + File.Version
	// comparison. Zero means defaultRevalidateAfter; a negative value checks on
	// every request (tests). Between checks no Source.Open happens, so N
	// segment requests inside the window cost no opens at all. See
	// SetRevalidateAfter and LoadAsset.
	revalidate time.Duration
	// flights is the C2 single-flight table (docs/backlog.md C2): concurrent
	// loads and version re-checks for the same cache key join one execution
	// instead of each opening/parsing the file. Guarded by mu; entries are
	// deleted when the leader finishes, so the table holds only in-flight work,
	// never results (errors in particular are shared with the waiters, never
	// cached as success).
	mu      sync.Mutex
	flights map[string]*flight
	// loads counts uncached load-pipeline executions (one per leader parse,
	// including failures). It is the C2 gate counter: N concurrent cold
	// LoadAsset calls must advance it by exactly one.
	loads atomic.Uint64
	// metaReads/sampleReads count bytes read from disk, split by purpose:
	// metadata (ftyp/moov identification and table parsing) vs media sample
	// bytes served into segments. They are the C1 stage-1 instrument: a
	// manifest must add metadata bytes only, a segment its span plus (on a
	// cold asset) the metadata. Always-on atomics, negligible cost, read
	// via ReadBytes and reset via ResetReadCounters (tests).
	metaReads   atomic.Uint64
	sampleReads atomic.Uint64
	// beforeLoad is a test-only seam for the C2 gate (nil in production):
	// the single-flight leader calls it, if set, before reading the file.
	// A failing load is microseconds fast, so concurrent error-sharing would
	// otherwise be timing-dependent; the test holds the leader here until
	// every waiter has joined the flight.
	beforeLoad func()
	// index is the optional persistent MKV index (stage 4b); nil disables it.
	// See indexwire.go.
	index       IndexStore
	indexWrites sync.WaitGroup
	indexHits   atomic.Uint64
	indexMisses atomic.Uint64
	// indexParses counts cold parses of a Matroska file that started through
	// the index path. It is the backlog-B2 single-flight gate instrument (one
	// Probe plus concurrent loads of the same cold MKV advance it by one);
	// see IndexParseCount.
	indexParses atomic.Uint64
	// indexFormats remembers the container of the file versions this engine
	// has loaded, so an MP4 or WebVTT load stops querying the store. See
	// formatMemo (indexwire.go); it needs no lock of its own here.
	indexFormats formatMemo
	// indexFlights is the per-(id, version) single-flight for cold index
	// loads: a Probe and concurrent request loads of the same cold MKV share
	// one parse and one store write (backlog B2). Like flights, entries exist
	// only while the work runs.
	indexMu      sync.Mutex
	indexFlights map[string]*indexFlight
	// indexFlightSeam is a test-only seam (nil in production): the leader runs
	// it before the store lookup and each joiner right after joining, so a
	// test can hold the leader until every follower is in place.
	indexFlightSeam func(leader bool)
	// loadHook reports a metadata load that missed the memory cache (stage 6
	// Part D). Set before serving; invoked without any engine lock held.
	loadHook func(LoadEvent)
	// logger receives the lines the engine writes itself: index and subtitle
	// problems. Set by SetLogger; nil means slog.Default().
	logger *slog.Logger
}

// defaultRevalidateAfter is the staleness window when no option is given: a
// replaced file is visible within two seconds of the change, and a burst of
// segment requests inside the window performs no Source.Open at all.
const defaultRevalidateAfter = 2 * time.Second

// flight is one in-flight load or version re-check. Waiters block on done,
// then read entry/err: close(done) happens after both are written, so the read
// is race-free without holding mu.
type flight struct {
	done  chan struct{}
	entry *cacheEntry
	err   error
}

// SetRevalidateAfter sets the staleness window: how long a cached entry is
// served without checking File.Version. Zero selects the default (2 s); a
// negative value re-checks on every request. It must be called before serving
// begins.
func (e *Engine) SetRevalidateAfter(d time.Duration) {
	if d == 0 {
		d = defaultRevalidateAfter
	}
	e.revalidate = d
}

// Invalidate drops the cached metadata and handle for id. A request that
// already holds a lease keeps reading its own handle; that handle closes when
// the last lease is released, never under a reader. The next request reparses.
func (e *Engine) Invalidate(id string) {
	e.cache.invalidate(id)
}

// SetCacheSize sets the metadata cache capacity in parsed-asset entries. It
// must be called before serving begins; a non-positive value keeps the default
// of 64 (docs/api.md §2: Options.CacheSize). A byte cap set by SetCacheBytes
// survives the replacement.
func (e *Engine) SetCacheSize(capacity int) {
	maxBytes := e.cache.maxBytes
	e.cache = newMetaCache(capacity)
	e.cache.maxBytes = maxBytes
}

// SetCacheBytes caps the metadata cache by estimated bytes (Asset.memBytes),
// on top of the entry cap. It must be called before serving begins; zero or a
// negative value means no byte cap, the default (Options.CacheBytes). A single
// asset above the cap is still cached alone so it can be served.
func (e *Engine) SetCacheBytes(n int64) {
	if n < 0 {
		n = 0
	}
	e.cache.mu.Lock()
	defer e.cache.mu.Unlock()
	e.cache.maxBytes = n
}

// Close refuses new loads, retires every cached entry and waits until all
// leases are released, closing the entry Files as they go.
//
// Leases are released when the context passed to LoadAsset is cancelled. Do
// not hold a lease taken with context.Background() across Close: it has no
// cancellation, so Close will block until that lease is released explicitly
// (tests use loadAssetLease for this).
func (e *Engine) Close() error {
	e.cache.closeAll()
	e.indexWrites.Wait()
	return nil
}

// ErrCloseTimeout reports that Close gave up waiting and force-closed the
// remaining Files (or abandoned pending index writes).
var ErrCloseTimeout = errors.New("httpx: close timed out")

// CloseWithTimeout refuses new loads, then waits up to d for outstanding
// leases and background index writes. A non-positive d waits forever (the
// historical Close behaviour). When the deadline passes, every File still held
// by a lease is force-closed and ErrCloseTimeout is returned; the Leases may
// still release later, which closes the already-closed File again harmlessly.
func (e *Engine) CloseWithTimeout(d time.Duration) error {
	var deadline time.Time
	if d > 0 {
		deadline = time.Now().Add(d)
	}
	timedOut := e.cache.closeAllUntil(deadline)
	if !waitGroupUntil(&e.indexWrites, deadline) {
		timedOut = true
	}
	if timedOut {
		return ErrCloseTimeout
	}
	return nil
}

// waitGroupUntil waits for wg until the deadline (zero: forever) and reports
// false when the deadline passed first.
func waitGroupUntil(wg *sync.WaitGroup, deadline time.Time) bool {
	if deadline.IsZero() {
		wg.Wait()
		return true
	}
	done := make(chan struct{})
	go func() {
		wg.Wait()
		close(done)
	}()
	timer := time.NewTimer(time.Until(deadline))
	defer timer.Stop()
	select {
	case <-done:
		return true
	case <-timer.C:
		return false
	}
}

// NewEngine builds an engine over a content source with the reference's
// segmentation settings (tests/reference/nginx.conf: 4 s segments,
// last_short, estimate, no alignment — the combination measured clean for
// every corpus file and protocol).
func NewEngine(src source.Source, segmentDuration uint64) (*Engine, error) {
	if segmentDuration == 0 {
		segmentDuration = 4000
	}
	conf := segment.DefaultConf()
	conf.SegmentDuration = segmentDuration
	conf.CountPolicy = segment.CountLastShort
	conf.DurationsMode = segment.DurationsEstimate
	conf.ManifestDurationPolicy = segment.DurationMax
	if err := segment.InitConfig(conf); err != nil {
		return nil, err
	}
	return &Engine{
		src:             src,
		segConf:         conf,
		cache:           newMetaCache(64),
		maxMetadataSize: 64 << 20,
		revalidate:      defaultRevalidateAfter,
		flights:         make(map[string]*flight),
	}, nil
}

// demuxers ports media_formats[] (ngx_http_vod_module.c:251): mp4 first,
// then mkv. (The shipped reference has mkv commented out — CONTEXT.md §0 —
// but this port reads MKV by design, PLAN.md D2.)
func demuxers() []media.Demuxer {
	return []media.Demuxer{mp4.Demuxer{}, mkv.Demuxer{}}
}

// fullParseType is the parse type for the single full-file parse: every frame
// field plus initial PTS delay, raw stsd capture for MP4 sources, audio
// extra data, and the duration-limits walk (min_frame_duration for the
// manifest frameRate/FRAME-RATE, mp4_parser.c:620 — a manifest-only flag in
// the reference's per-request parses, folded into our superset parse so the
// cached asset serves manifests and segments alike). Edit lists are excluded
// (vod_ignore_edit_list on).
const fullParseType = media.ParseFlagFramesAll |
	media.ParseFlagDurationLimits |
	media.ParseFlagInitialPTSDelay |
	media.ParseFlagExtraData |
	media.ParseFlagSaveRawAtoms

// LoadAsset returns the asset for id and takes a lease on its cache entry.
// The lease is released when ctx is done (the HTTP server passes r.Context(),
// cancelled as the handler returns), or explicitly through loadAssetLease in
// tests. While a lease is held the entry's File stays open even if the entry is
// evicted, invalidated or replaced, so no reader ever loses its handle.
//
// Cache correctness (stage 3): the cache is keyed by ID and each entry holds
// the source.File its metadata was parsed from; sample reads go through that
// same handle, so a replacement cannot mix old tables with new bytes. An entry
// older than Engine.revalidate is re-checked on the next request by opening the
// ID once and comparing File.Version (single-flight per ID):
//
//   - equal: the new File is closed and checkedAt is refreshed, no reparse;
//   - different: a fresh entry is parsed from the NEW File and the old entry is
//     retired (closed when its last lease is released).
//
// Between checks no Source.Open happens: with the default 2 s window a burst of
// N segment requests performs at most one open per window, and a replacement is
// visible within that window. A negative RevalidateAfter checks on every
// request (tests); it still collapses overlapping requests into one open.
//
// Backlog C2: loads and version checks run under a single-flight group keyed
// by ID, so N concurrent cold requests perform exactly one parse and share its
// outcome (success entry or error); only a success is cached.
func (e *Engine) LoadAsset(ctx context.Context, id string) (*Asset, error) {
	asset, release, err := e.loadAssetLease(ctx, id)
	if err != nil {
		return nil, err
	}
	context.AfterFunc(ctx, release)
	return asset, nil
}

// loadAssetLease is LoadAsset without the context hook: it returns the release
// function for the lease it took. Tests call it directly so lease lifetimes are
// deterministic; production only calls it through LoadAsset.
func (e *Engine) loadAssetLease(ctx context.Context, id string) (*Asset, func(), error) {
	for {
		if ent, ok := e.cache.acquireFresh(id, e.revalidateAfter(), time.Now()); ok {
			return ent.asset, e.releaseFunc(ent), nil
		}
		ent, err := e.flight(ctx, id)
		if err != nil {
			return nil, nil, err
		}
		if e.cache.acquire(ent) {
			return ent.asset, e.releaseFunc(ent), nil
		}
		// The entry was retired between the flight and our acquire
		// (Invalidate, eviction or Close): retry, which either finds a new
		// entry or reports that the engine is closed.
	}
}

func (e *Engine) releaseFunc(ent *cacheEntry) func() {
	var once sync.Once
	return func() { once.Do(func() { e.cache.release(ent) }) }
}

// TranscodeOpener returns the session.Opener a transcode run uses for id: each
// call leases the cached asset's File for the run's lifetime (plan §7.7). It
// uses the same lease LoadAsset takes, but the release function is called by
// the session after ffmpeg has exited and the run's loopback token is
// unregistered, not by a request context. A file replaced mid-run therefore
// keeps serving the bytes of the version the run started on, and
// CloseWithTimeout still sees the lease.
//
// The session calls the Opener under its lock (plan §7.6), so it must stay
// quick: a warm entry is one cache acquire, a cold one parses the file.
func (e *Engine) TranscodeOpener(id string) session.Opener {
	return func(ctx context.Context) (loopback.File, time.Time, func(), error) {
		// The lease outlives the request that started the run: a client that
		// disconnects while the run is starting must not cancel the open.
		asset, release, err := e.loadAssetLease(context.WithoutCancel(ctx), id)
		if err != nil {
			return nil, time.Time{}, nil, err
		}
		if asset.file == nil {
			release()
			return nil, time.Time{}, nil, errors.New("httpx: asset has no source file")
		}
		return asset.file, asset.ModTime, release, nil
	}
}

// AssetVersion returns the source version of a loaded asset: the version of
// the File the asset was parsed from. It is what a transcode stream key
// carries as StreamKey.Version (plan §7.6), so a replaced file starts a new
// stream instead of serving the old one's segments. Empty when the asset has
// no source handle (a legacy whole-file test asset).
func AssetVersion(asset *Asset) string {
	if asset == nil || asset.file == nil {
		return ""
	}
	return asset.file.Version()
}

// TranscodeWindow returns the media time segment k covers on the fixed
// transcode grid (plan D3, §7.7): [k*D, (k+1)*D) clamped to totalMS.
// ok=false means k is not a segment of the stream.
func TranscodeWindow(totalMS, segmentMS uint64, k uint32) (startMS, endMS uint64, ok bool) {
	if segmentMS == 0 || uint64(k) >= (totalMS+segmentMS-1)/segmentMS {
		return 0, 0, false
	}
	startMS = uint64(k) * segmentMS
	endMS = startMS + segmentMS
	if endMS > totalMS {
		endMS = totalMS
	}
	return startMS, endMS, true
}

func (e *Engine) revalidateAfter() time.Duration {
	if e.revalidate == 0 {
		return defaultRevalidateAfter
	}
	return e.revalidate
}

// flight runs (or joins) the single-flight work for id and returns the entry it
// produced.
func (e *Engine) flight(ctx context.Context, id string) (*cacheEntry, error) {
	if e.cache.isClosed() {
		return nil, Unavailable("engine is closed")
	}
	e.mu.Lock()
	if c, ok := e.flights[id]; ok {
		e.mu.Unlock()
		<-c.done
		return c.entry, c.err
	}
	c := &flight{done: make(chan struct{})}
	e.flights[id] = c
	e.mu.Unlock()

	ent, err := e.loadOrRevalidate(ctx, id)

	e.mu.Lock()
	delete(e.flights, id)
	c.entry, c.err = ent, err
	e.mu.Unlock()
	close(c.done)
	return ent, err
}

// loadOrRevalidate is the single-flight leader's decision: serve a fresh entry,
// re-check a stale one, or cold-load. The freshness re-check closes the window
// between a waiter observing staleness and becoming the leader: if another
// leader refreshed the entry in the meantime, no extra Source.Open happens.
func (e *Engine) loadOrRevalidate(ctx context.Context, id string) (*cacheEntry, error) {
	if ent, ok := e.cache.lookup(id); ok {
		if !ent.stale(e.revalidateAfter(), time.Now()) {
			return ent, nil
		}
		return e.revalidateEntry(ctx, id, ent)
	}
	return e.loadEntry(ctx, id, nil, nil)
}

// openSource opens id with a context detached from the request that triggered
// the open, and returns its cancel function. A cached File outlives the request
// (the context passed to LoadAsset only governs the lease), so a Source that
// remembers the Open context - httpfile cancels its later ranged GETs from it -
// must not see that request's cancellation. Values are preserved so an
// authorizing Source still sees them; Close cancels the context.
func (e *Engine) openSource(ctx context.Context, id string) (source.File, context.CancelFunc, error) {
	openCtx, cancel := context.WithCancel(context.WithoutCancel(ctx))
	f, err := e.src.Open(openCtx, id)
	if err != nil {
		cancel()
		return nil, nil, err
	}
	return f, cancel, nil
}

// revalidate checks one stale entry by opening the ID once and comparing
// File.Version. Equal: close the new File, refresh checkedAt, keep the old
// handle. Different: parse a fresh entry from the NEW handle (never a second
// open, which could observe a third file) and retire the old one.
func (e *Engine) revalidateEntry(ctx context.Context, id string, ent *cacheEntry) (*cacheEntry, error) {
	f, cancel, err := e.openSource(ctx, id)
	if err != nil {
		return nil, e.openError(id, err)
	}
	if f.Version() == ent.version {
		cancel()
		_ = f.Close()
		e.cache.markChecked(ent, time.Now())
		return ent, nil
	}
	return e.loadEntry(ctx, id, f, cancel)
}

// loadEntry parses f (opening it when f is nil) and publishes the resulting
// cache entry, transferring ownership of the File to the entry. On any failure
// the File is closed here.
//
// C1 STAGE 1 (MP4) + STAGE 2 (MKV): both sources take ReadAt-driven parse
// paths (parseMP4Asset / parseMKVAsset): only identification, metadata and
// the frame window cross the wire, and no media byte is retained — the cached
// asset holds the frame tables with absolute file offsets plus, for MP4, the
// moov. The entry keeps this same File open; a segment request reads one span
// covering its selected samples (interleaved gaps included, the reduced
// `read_cache` planner) through it.
//
// What stage 2 deliberately does NOT do (docs/backlog.md C1): the MKV frame
// window parsed here still covers the FULL range (first cluster to EOF), and
// manifests still parse the full table. Per-request small windows and
// metadata-only manifests change output bytes (provenance: TestWindowedTail*,
// D8's frame-extent rule), so the window stays full-range until that
// equivalence is resolved — the win is retained bytes (tables, not media),
// not read bytes.
func (e *Engine) loadEntry(ctx context.Context, id string, f source.File, cancel context.CancelFunc) (*cacheEntry, error) {
	e.loads.Add(1)
	if e.beforeLoad != nil {
		e.beforeLoad()
	}
	if f == nil {
		var err error
		f, cancel, err = e.openSource(ctx, id)
		if err != nil {
			return nil, e.openError(id, err)
		}
	}
	started := time.Now()
	version := f.Version()
	counted := &countingFile{File: f}
	asset, load, err := e.parseOrLoadIndex(ctx, counted, id)
	if err != nil {
		mapped := e.sourceError(id, err)
		if cancel != nil {
			cancel()
		}
		_ = f.Close()
		e.emitLoad(counted, id, version, load, started, mapped)
		return nil, mapped
	}
	ent := &cacheEntry{
		key:       id,
		asset:     asset,
		file:      f,
		version:   version,
		checkedAt: time.Now(),
		cancel:    cancel,
	}
	asset.file = f
	if !e.cache.insert(ent) {
		return nil, Unavailable("engine is closed")
	}
	e.emitLoad(counted, id, ent.version, load, started, nil)
	return ent, nil
}

// emitLoad reports one memory-cache miss to the load hook. A cold parse that
// queued an index write fires only after that write finished (the write runs
// off the response path, so this never delays a response); every other load
// fires immediately. The hook runs synchronously here, with no engine lock
// held (loadEntry is called by the single-flight leader outside mu).
//
// The save is a broadcast (indexSave), because every load that shared the cold
// parse shares its outcome.
func (e *Engine) emitLoad(f *countingFile, id, version string, load indexLoad, started time.Time, err error) {
	if e.loadHook == nil {
		return
	}
	calls, bytes := f.stats()
	ev := LoadEvent{
		ID:          id,
		Version:     version,
		Source:      load.source,
		ReadAtCalls: calls,
		BytesRead:   bytes,
		Duration:    time.Since(started),
		Err:         err,
	}
	if load.saved == nil {
		e.fireLoad(ev)
		return
	}
	go func() {
		<-load.saved.done
		ev.IndexSaved = load.saved.ok
		e.fireLoad(ev)
	}()
}

// openError maps a Source.Open failure. ErrChanged means the remote object
// moved under us: drop the ID and fail the request as retryable, never with a
// stale body.
func (e *Engine) openError(id string, err error) error {
	if errors.Is(err, source.ErrChanged) {
		e.Invalidate(id)
		return Unavailable("source changed while reading %q", id)
	}
	return NotFound("failed to open %q", id)
}

// sourceError classifies a parse or sample-read error: ErrChanged retires the
// ID and becomes a 503 (the next request reparses); everything else keeps the
// demuxer's status class.
func (e *Engine) sourceError(id string, err error) error {
	if errors.Is(err, source.ErrChanged) {
		e.Invalidate(id)
		return Unavailable("source changed while reading %q", id)
	}
	return err
}

// parseFile reads and parses one File. It never closes f (ownership stays with
// the caller) and never touches the cache.
func (e *Engine) parseFile(f source.File, id string) (*Asset, error) {
	size := f.Size()
	modTime := f.ModTime()
	headLen := min(int64(mp4HeadSize), size)
	head := make([]byte, headLen)
	if headLen > 0 {
		// ReadAt returns io.EOF alongside a short read at end of file;
		// the head is only box headers for identify, so a short head is
		// still usable. An empty file yields an empty head and falls
		// through to the legacy path (identify fails -> 404 downstream).
		if n, err := f.ReadAt(head, 0); err != nil && n == 0 && headLen > 0 {
			if errors.Is(err, source.ErrChanged) {
				return nil, err
			}
			return nil, NotFound("failed to open %q", id)
		} else {
			head = head[:n]
		}
	}
	e.metaReads.Add(uint64(len(head)))
	if mr, merr := (mp4.Demuxer{}).InitMetadataReader(head, e.maxMetadataSize); merr == nil {
		return e.parseMP4Asset(f, id, size, modTime, mr, head)
	} else if merr != media.ErrNotThisFormat {
		return nil, mapDemuxerError(merr)
	}
	if mr, merr := (mkv.Demuxer{}).InitMetadataReader(head, e.maxMetadataSize); merr == nil {
		return e.parseMKVAsset(f, id, size, modTime, mr, head)
	} else if merr != media.ErrNotThisFormat {
		return nil, mapDemuxerError(merr)
	}
	// Neither MP4 nor MKV: WebVTT side files keep the whole-file behaviour
	// (there is no metadata/frames split to drive; parseSubtitleAsset parses
	// the cues once). The Source path reads exactly Size() bytes through the
	// same File; a short read is an error, never a silently truncated body.
	data := make([]byte, size)
	if size > 0 {
		n, rerr := f.ReadAt(data, 0)
		if n != int(size) {
			if errors.Is(rerr, source.ErrChanged) {
				return nil, rerr
			}
			return nil, NotFound("failed to open %q", id)
		}
	}
	asset, err := e.parseAsset(data)
	if err != nil {
		return nil, err
	}
	asset.ID = id
	asset.FileSize = size
	asset.ModTime = modTime
	return asset, nil
}

// C1 stage-1 read sizes. The head must hold the first boxes for format
// identification (mp4_metadata_reader_init, vod/mp4/mp4_format.c:40-77);
// a probe re-reads at the walker's declared skip point, the way the nginx
// state machine re-enters mp4_metadata_reader_read with a fresh buffer.
const (
	mp4HeadSize  = 64 << 10
	mp4ProbeSize = 64 << 10
	// mkvSectionSize is the first window served for one MKV metadata
	// section (Info/Tracks/Cues). It matches the reader's own request size
	// (metadataReader.ReadMetadata, internal/mkv/reader.go); a section that
	// does not fit (the Cues index of a long file can be hundreds of KiB)
	// is re-requested and the window doubles, up to the file remainder.
	mkvSectionSize = 64 << 10
)

// readAt serves one ReadRequest with io.ReaderAt.ReadAt — the Go spelling of
// the file read the nginx state machine performs before re-entering a parser
// that returned VOD_AGAIN. Reads are clamped at EOF exactly like windowFor
// clamps the legacy window: a short final read returns its bytes with a nil
// error. Set sample to attribute the bytes to segment sample reads rather
// than metadata.
//
// flags carries the request's read flags (media.ReadFlag*):
//   - allow-empty: a read at or past EOF returns the available bytes (possibly
//     none) instead of an error. Plain ReadAt is already short-tolerant, so
//     this only matters at EOF, where it turns the miss into an empty success
//     (the C's read_cache short-read path). MP4 metadata requests never set
//     read flags (all three ReadRequest sites in vod/mp4/mp4_format.c:80-247
//     pass flags 0); MKV's metadata and frame requests do not set them either
//     today, but the flag-carrying form is honoured here so stage-2 callers
//     never need a second read path.
//   - realloc: accepted and ignored. In the C it grows the caller's buffer
//     across AGAIN rounds (vod/input/read_cache.c); every read here allocates
//     its own exact-size buffer instead, so there is nothing to grow.
func (e *Engine) readAt(f io.ReaderAt, offset, size uint64, sample bool, flags uint32) ([]byte, error) {
	if size == 0 {
		if flags&media.ReadFlagAllowEmptyRead != 0 {
			return nil, nil
		}
		return nil, NotFound("empty read at offset %d", offset)
	}
	buf := make([]byte, size)
	n, err := f.ReadAt(buf, int64(offset))
	if err != nil && err != io.EOF {
		// ErrChanged is preserved so the caller can retire the entry and
		// answer 503 instead of pretending the file is corrupt (404).
		if errors.Is(err, source.ErrChanged) {
			return nil, err
		}
		return nil, NotFound("failed to read at offset %d: %v", offset, err)
	}
	buf = buf[:n]
	if n == 0 && flags&media.ReadFlagAllowEmptyRead == 0 && err == io.EOF {
		// Read past EOF without allow-empty: the window is gone, not short.
		return nil, NotFound("failed to read at offset %d: end of file", offset)
	}
	if sample {
		e.sampleReads.Add(uint64(n))
	} else {
		e.metaReads.Add(uint64(n))
	}
	return buf, nil
}

// ReadBytes reports the C1 byte counters: metadata bytes and sample bytes
// read from disk since the last reset.
func (e *Engine) ReadBytes() (meta, sample uint64) {
	return e.metaReads.Load(), e.sampleReads.Load()
}

// ResetReadCounters zeroes the C1 byte counters (tests).
func (e *Engine) ResetReadCounters() {
	e.metaReads.Store(0)
	e.sampleReads.Store(0)
}

// parseMP4Asset ports the identify + read_metadata + parse_metadata +
// read_frames chain for an MP4 source with ReadAt-fed range reads instead of
// a whole-file buffer. Loop shape mirrors ngx_http_vod_init_parse_params in
// ngx_http_vod_module.c: drive mr.ReadMetadata to completion (serving each
// ReadRequest: a zero-size probe re-reads a window at the walker's declared
// skip point past mdat — mp4_format.c:162-188 — while a sized request pulls
// the moov body exactly), then ParseMetadata and the full frame-table walk.
// MP4 frames resolve to real file positions from the tables alone
// (Demuxer.ReadFrames ignores frameData), so no media byte is ever read
// here; the tables are identical to the whole-file parse frame-for-frame
// (same ParseMetadata + same fullParseType walk over the same moov bytes).
func (e *Engine) parseMP4Asset(f io.ReaderAt, id string, size int64, modTime time.Time, mr media.MetadataReader, head []byte) (*Asset, error) {
	demux := mp4.Demuxer{}
	var parts [][]byte
	var offset uint64
	buf := head
	var err error
	var req media.ReadRequest
	for i := 0; i < 8; i++ {
		var r media.ReadRequest
		parts, r, err = mr.ReadMetadata(offset, buf)
		if err == nil {
			break
		}
		if err != media.ErrAgain {
			return nil, mapDemuxerError(err)
		}
		req = r
		offset = req.Offset
		want := req.Size
		if want == 0 {
			// Probe past mdat using its DECLARED size
			// (mp4_parser_get_moov_atom_info, vod/mp4/mp4_parser.c:3010):
			// the walker reports a position past the unread media without
			// reading it, and the host re-reads there.
			want = mp4ProbeSize
		}
		if offset >= uint64(size) {
			return nil, unsupportedFormat("failed to identify the file format")
		}
		if end := offset + want; end > uint64(size) {
			want = uint64(size) - offset
		}
		buf, err = e.readAt(f, offset, want, false, req.Flags)
		if err != nil {
			return nil, err
		}
	}
	if err != nil {
		return nil, mapDemuxerError(err)
	}
	params := media.ParseParams{
		ClipTo:        media.UnboundedClipTo,
		MaxFrameCount: 1 << 20,
		MaxFramesSize: 1 << 60,
		ParseType:     fullParseType,
		CodecsMask:    ^uint64(0),
	}
	base, err := demux.ParseMetadata(params, parts)
	if err != nil {
		return nil, mapDemuxerError(err)
	}
	// MP4 ReadFrames never returns ErrAgain: offsets are file positions
	// resolved purely from the tables (internal/mp4/frames.go), so there is
	// no Cues-selected window to serve, unlike the MKV branch of parseAsset.
	tracks, _, err := demux.ReadFrames(params, base, nil, nil, nil)
	if err != nil {
		return nil, mapDemuxerError(err)
	}
	asset := &Asset{Format: demux.ID(), Tracks: tracks.Tracks, ID: id, FileSize: size, ModTime: modTime}
	// Task B1c: convert the embedded mov_text tracks once, here, so the cached
	// asset serves the cue tables. The sample payloads are read through the
	// same File, coalesced; nothing else is retained.
	asset.SubDocs = e.extractSubtitleDocs(f, id, asset.Tracks)
	// Retain the moov payload: the parsed trak tables alias it
	// (baseMetadata.moov, "retained: frame-table atoms slice into it",
	// internal/mp4/tracks.go:53), and base is dropped after ReadFrames.
	// parts = [ftyp payload, moov payload] as produced by metadataReader
	// (internal/mp4/tracks.go ParseMetadata doc): the moov payload is the
	// part whose top-level walk yields mvhd/trak children (a full-box scan
	// for "moov" never matches — there is no header on this part).
	for _, p := range parts {
		isMoov := false
		for _, b := range walkBoxes(p) {
			if b.typ == "mvhd" || b.typ == "trak" {
				isMoov = true
				break
			}
		}
		if isMoov {
			asset.Moov = p
			asset.HasStss = findBox(p, "stss", []string{"trak", "mdia", "minf", "stbl"}, 0)
		}
	}
	for i := range asset.Tracks {
		fillBitrate(&asset.Tracks[i])
	}
	asset.DurationMillis = assetTotalDuration(asset.Tracks)
	return asset, nil
}

// parseMKVAsset ports the identify + read_metadata + parse_metadata +
// read_frames chain for an MKV source with ReadAt-fed range reads instead of
// a whole-file buffer (C1 stage 2). Loop shape mirrors parseMP4Asset: drive
// mr.ReadMetadata to completion (serving each ReadRequest from the file; a
// section that overflows its window is re-requested with a doubled window,
// up to the file remainder), then ParseMetadata and the full-range frame
// window read. The window covers the same Cues-selected range as the legacy
// whole-file parse (full range on a cache miss: first cluster to EOF), so
// the tables are identical frame-for-frame — only the offsets differ
// (absolute file positions, rebased at parse time) and no media byte is
// retained. Per-request small windows are deliberately NOT parsed here: a
// windowed parse of one segment's range yields different boundary durations
// than the full table (the D1 trailing average is request-local, and the A5
// retime needs the presentation successor past the window end), which would
// change body bytes (internal/mkv TestWindowedTail* pins both cases).
func (e *Engine) parseMKVAsset(f io.ReaderAt, id string, size int64, modTime time.Time, mr media.MetadataReader, head []byte) (*Asset, error) {
	// A pipe-written MKV has an unknown Segment size (backlog G6): the
	// reader resolves it to the end of the file, so it needs the size.
	setReaderFileSize(mr, size)
	demux := mkv.Demuxer{}
	var parts [][]byte
	var offset uint64
	buf := head
	var err error
	var req media.ReadRequest
	var prevOffset, prevWant uint64
	for i := 0; i < 8; i++ {
		var r media.ReadRequest
		parts, r, err = mr.ReadMetadata(offset, buf)
		if err == nil {
			break
		}
		if err != media.ErrAgain {
			return nil, mapDemuxerError(err)
		}
		req = r
		offset = req.Offset
		want := req.Size
		if want == 0 {
			// No probe semantics on this path (unlike the MP4
			// moov-at-end probe): a sizeless request re-reads a
			// section window at the reader's declared offset.
			want = mkvSectionSize
		}
		if offset == prevOffset && i > 0 {
			// Same section re-requested: it overflows the window
			// (a large Cues index). Double up to the remainder.
			want = prevWant * 2
		}
		if offset >= uint64(size) {
			return nil, unsupportedFormat("failed to identify the file format")
		}
		if end := offset + want; end > uint64(size) {
			want = uint64(size) - offset
		}
		prevOffset, prevWant = offset, want
		buf, err = e.readAt(f, offset, want, false, req.Flags)
		if err != nil {
			return nil, err
		}
	}
	if err != nil {
		return nil, mapDemuxerError(err)
	}
	params := media.ParseParams{
		ClipTo:        media.UnboundedClipTo,
		MaxFrameCount: 1 << 20,
		MaxFramesSize: 1 << 60,
		ParseType:     fullParseType,
		CodecsMask:    ^uint64(0),
	}
	base, err := demux.ParseMetadata(params, parts)
	if err != nil {
		return nil, mapDemuxerError(err)
	}
	docType := metadataDocType(mr)
	tracks, req, err := demux.ReadFrames(params, base, nil, nil, nil)
	if err != media.ErrAgain {
		if err != nil {
			return nil, mapDemuxerError(err)
		}
		// No frames (empty range): metadata-only asset, same shape as the
		// legacy path's no-frames return.
		asset := &Asset{Format: demux.ID(), DocType: docType, Tracks: tracks.Tracks, ID: id, FileSize: size, ModTime: modTime}
		for i := range asset.Tracks {
			fillBitrate(&asset.Tracks[i])
		}
		asset.DurationMillis = assetTotalDuration(asset.Tracks)
		return asset, nil
	}
	if req.Offset >= uint64(size) {
		return nil, mapDemuxerError(mkv.ErrBadData)
	}
	// The Cues-selected window carries an extra read past the end time;
	// clamp a window running past EOF exactly like ParseAll does.
	want := req.Size
	if end := req.Offset + want; end > uint64(size) {
		want = uint64(size) - req.Offset
	}
	// A full-segment window (no Cues / no Duration, backlog G6) starts at
	// the Segment payload, inside the head just read. Reusing those bytes
	// keeps a Probe at or below one file's worth of reads instead of reading
	// the head twice.
	//
	// Task A2: the window is streamed, not materialised. mkv walks it in
	// fixed chunks through this reader, so a cold parse allocates one chunk
	// (8 MiB) instead of the whole cluster region (gap-verification C9).
	window := e.readFrameWindow(f, req.Offset, want, head)
	tracks, err = demux.ReadFramesWindow(base, window, req.Offset, want)
	if err != nil {
		return nil, mapDemuxerError(err)
	}
	e.deriveDTSTracks(f, tracks.Tracks)
	e.completeHEVCTracks(f, tracks.Tracks)
	asset := &Asset{Format: demux.ID(), DocType: docType, Tracks: tracks.Tracks, ID: id, FileSize: size, ModTime: modTime}
	// Task B1a: convert the embedded text subtitle tracks once, here, so the
	// cached asset (and the index blob) carries the cue tables. The payloads
	// are read by offset through the same File; nothing else is retained.
	asset.SubDocs = e.extractSubtitleDocs(f, id, asset.Tracks)
	// The captured payloads were only needed for the conversion above. Drop
	// them so the cached asset matches what the index blob carries (a warm
	// start rebuilds the same documents without them).
	for i := range asset.Tracks {
		asset.Tracks[i].SubtitlePayloads = nil
	}
	for i := range asset.Tracks {
		fillBitrate(&asset.Tracks[i])
	}
	asset.DurationMillis = assetTotalDuration(asset.Tracks)
	return asset, nil
}

// Subtitle extraction bounds (task B1a, design: "hard cap 16 MiB of cue
// payload per track and 20000 cues; beyond the cap the track is dropped with a
// log line"). The reader additionally caps its block table at the same cue
// count and reports SubtitleTruncated.
const (
	subtitleDocMaxBytes = subtitles.MaxCueBytes
	subtitleDocMaxCues  = subtitles.MaxCues
)

// subtitleDocConverter returns the converter for a text subtitle codec, or nil
// for an image-based/unknown one (those are never converted).
func subtitleDocConverter(codec media.CodecID) func([]subtitles.Block) *subtitles.Doc {
	switch codec {
	case media.CodecSRT:
		return subtitles.FromSRTBlocks
	case media.CodecASS, media.CodecSSA:
		return subtitles.FromASSBlocks
	case media.CodecWebVTT:
		return subtitles.FromWebVTTBlocks
	case media.CodecMovText:
		// Task B1c: ISO BMFF 3GPP timed text (tx3g) has the same cue table
		// and renders through the same WebVTT document.
		return subtitles.FromMovTextBlocks
	}
	return nil
}

// subtitleCoalesceGap is how close two subtitle block payloads must be for one
// ReadAt to serve both (task B1c): contiguous or within 64 KiB, otherwise a
// per-sample read. Coalescing never reads a large gap between cues, so the
// bytes moved stay proportional to the cue payloads.
const subtitleCoalesceGap = 64 << 10

// subtitleBlockData returns the payload bytes for every block of t. A reader
// that captured them alongside the frame window (the Matroska streaming parse,
// task B1c) hands them over with no I/O at all; otherwise the blocks are read
// through f, coalescing payloads that are contiguous or within
// subtitleCoalesceGap. The result is parallel to t.SubtitleBlocks (nil entries
// for zero-size blocks). ok=false means a read failed.
func (e *Engine) subtitleBlockData(f io.ReaderAt, t *media.Track) (data [][]byte, ok bool) {
	blocks := t.SubtitleBlocks
	if len(t.SubtitlePayloads) == len(blocks) {
		return t.SubtitlePayloads, true
	}
	data = make([][]byte, len(blocks))
	order := make([]int, 0, len(blocks))
	for i := range blocks {
		if blocks[i].Size > 0 {
			order = append(order, i)
		}
	}
	sort.SliceStable(order, func(a, b int) bool {
		return blocks[order[a]].Offset < blocks[order[b]].Offset
	})
	for k := 0; k < len(order); {
		first := order[k]
		start := blocks[first].Offset
		end := start + uint64(blocks[first].Size)
		last := k
		for last+1 < len(order) {
			b := blocks[order[last+1]]
			if b.Offset > end && b.Offset-end > subtitleCoalesceGap {
				break
			}
			if b.Offset+uint64(b.Size) > end {
				end = b.Offset + uint64(b.Size)
			}
			last++
		}
		span, err := e.readAt(f, start, end-start, false, 0)
		if err != nil || uint64(len(span)) != end-start {
			return nil, false
		}
		for m := k; m <= last; m++ {
			b := blocks[order[m]]
			rel := b.Offset - start
			data[order[m]] = span[rel : rel+uint64(b.Size)]
		}
		k = last + 1
	}
	return data, true
}

// extractSubtitleDocs builds the WebVTT document for every text subtitle track
// of an MKV or MP4 asset (task B1a/B1c). Cue payloads come from the reader when
// it captured them with the frame window (Matroska) or are read from the file
// by their recorded offset/size, coalesced where they are close; the media
// window itself is not retained. A track over the byte or cue cap, or one whose
// payload cannot be read, is left without a Doc and logged: it stays in the
// track list (Probe still lists it) but is not offered.
func (e *Engine) extractSubtitleDocs(f io.ReaderAt, id string, tracks []media.Track) map[int]*subtitles.Doc {
	var docs map[int]*subtitles.Doc
	for i := range tracks {
		t := &tracks[i]
		if t.MediaInfo.MediaType != media.MediaTypeSubtitle {
			continue
		}
		convert := subtitleDocConverter(t.MediaInfo.CodecID)
		if convert == nil {
			continue // image based or unknown: listed, never converted
		}
		blocks := t.SubtitleBlocks
		if len(blocks) == 0 {
			continue
		}
		if t.SubtitleTruncated || len(blocks) > subtitleDocMaxCues {
			e.slogger().Warn("vod: subtitle track dropped", "id", id,
				"track", t.MediaInfo.TrackID, "reason", "over the cue cap", "limit", subtitleDocMaxCues)
			continue
		}
		var total uint64
		for _, b := range blocks {
			total += uint64(b.Size)
			if total > subtitleDocMaxBytes {
				break
			}
		}
		if total > subtitleDocMaxBytes {
			e.slogger().Warn("vod: subtitle track dropped", "id", id,
				"track", t.MediaInfo.TrackID, "reason", "over the byte cap", "limit", subtitleDocMaxBytes)
			continue
		}
		payloads, ok := e.subtitleBlockData(f, t)
		if !ok {
			e.slogger().Warn("vod: subtitle track dropped", "id", id,
				"track", t.MediaInfo.TrackID, "reason", "cue payloads unreadable")
			continue
		}
		out := make([]subtitles.Block, 0, len(blocks))
		for j, b := range blocks {
			out = append(out, subtitles.Block{
				StartMs:    int64(b.StartMS),
				DurationMs: int64(b.DurationMS),
				Data:       payloads[j],
			})
		}
		if doc := convert(out); doc != nil {
			if docs == nil {
				docs = make(map[int]*subtitles.Doc)
			}
			docs[i] = doc
		}
	}
	return docs
}

// deriveDTSTracks reads the first frame of every DTS track (a few dozen bytes
// of its core header) so a DTS track in a file whose muxer wrote no decoder
// config still gets its sample rate, channels and bit rate (backlog I2). The
// frame window is streamed and never retained, hence the small direct read.
func (e *Engine) deriveDTSTracks(f io.ReaderAt, tracks []media.Track) {
	for i := range tracks {
		t := &tracks[i]
		if t.MediaInfo.CodecID != media.CodecDTS || len(t.Frames) == 0 {
			continue
		}
		first := t.Frames[0]
		n := uint64(first.Size)
		if n > 64 {
			n = 64
		}
		buf, err := e.readAt(f, first.Offset, n, false, 0)
		if err != nil {
			continue
		}
		mkv.DeriveDTS(t, buf)
	}
}

// setReaderFileSize tells a metadata reader the source's total size when it
// can use it. Only the MKV reader does (an unknown Segment size resolves to
// the end of the file, backlog G6); other readers ignore it.
func setReaderFileSize(mr media.MetadataReader, size int64) {
	if fs, ok := mr.(interface{ SetFileSize(int64) }); ok {
		fs.SetFileSize(size)
	}
}

// frameWindowReader serves the planned MKV frame window [offset,
// offset+size) on demand (mkv.WindowReader). It never materialises the window:
// the bounded-memory parser asks for one chunk / element at a time, and the
// bytes are read straight into its reused buffer.
type frameWindowReader struct {
	e      *Engine
	f      io.ReaderAt
	offset uint64
	size   uint64
	head   []byte
}

// readFrameWindow returns the on-demand reader for one frame-data window. When
// the window starts inside the already-read identification head, those bytes
// are reused instead of read a second time (the head covered the window prefix
// before this change too); the remainder is a direct ReadAt counted as metadata
// bytes, exactly like the single-buffer form it replaces. This keeps a
// full-segment window (backlog G6) within one file's worth of bytes.
func (e *Engine) readFrameWindow(f io.ReaderAt, offset, size uint64, head []byte) *frameWindowReader {
	return &frameWindowReader{e: e, f: f, offset: offset, size: size, head: head}
}

// ReadWindow implements mkv.WindowReader.
func (r *frameWindowReader) ReadWindow(dst []byte, off uint64) (int, error) {
	// The parser never asks outside its window; clamp defensively so a
	// malformed request cannot escape it.
	if off < r.offset || off > r.offset+r.size {
		return 0, NotFound("frame window read at %d outside [%d,+%d)", off, r.offset, r.size)
	}
	n := uint64(len(dst))
	if off+n > r.offset+r.size {
		n = r.offset + r.size - off
	}
	if n == 0 {
		return 0, nil
	}
	written := 0
	if off < uint64(len(r.head)) {
		take := n
		if avail := uint64(len(r.head)) - off; take > avail {
			take = avail
		}
		copy(dst, r.head[off:off+take])
		written = int(take)
	}
	if uint64(written) == n {
		return written, nil
	}
	readOff := off + uint64(written)
	got, err := r.f.ReadAt(dst[written:n], int64(readOff))
	r.e.metaReads.Add(uint64(got))
	written += got
	if err != nil && err != io.EOF {
		// ErrChanged is preserved so the caller can retire the entry and
		// answer 503 instead of pretending the file is corrupt (404).
		if errors.Is(err, source.ErrChanged) {
			return written, err
		}
		return written, NotFound("failed to read at offset %d: %v", readOff, err)
	}
	if got == 0 && err == io.EOF {
		// The window is clamped to the source size, so EOF here means the
		// source shrank under the parse: fail like readAt does.
		return written, NotFound("failed to read at offset %d: end of file", readOff)
	}
	return written, nil
}

// assetTotalDuration is the "longest track wins" summary (mp4_parser.c:2980-2985)
// over A/V tracks, falling back to every track for subtitle-only assets.
// Shared by the ReadAt load paths; parseAsset (legacy whole-file) keeps its
// own copy.
func assetTotalDuration(tracks []media.Track) uint64 {
	var total uint64
	for i := range tracks {
		if tracks[i].MediaInfo.MediaType != media.MediaTypeSubtitle &&
			uint64(tracks[i].MediaInfo.DurationMillis) > total {
			total = uint64(tracks[i].MediaInfo.DurationMillis)
		}
	}
	if total == 0 {
		for i := range tracks {
			if uint64(tracks[i].MediaInfo.DurationMillis) > total {
				total = uint64(tracks[i].MediaInfo.DurationMillis)
			}
		}
	}
	return total
}

// parseAsset ports the identify + read_metadata + parse_metadata + read_frames
// chain for a whole file: try each demuxer in order (mp4 then mkv), drive its
// metadata reader to completion from the in-memory buffer, parse metadata
// with all codecs/tracks selected, then materialise the full frame table.
//
// C1 STAGE 2: the ReadAt load paths (parseMP4Asset / parseMKVAsset) are used
// by the engine; this whole-file function remains for WebVTT side files and for
// direct test callers, and the mp4 demuxer stays in the identify list so those
// callers keep the old behaviour.
func (e *Engine) parseAsset(data []byte) (*Asset, error) {
	head := data
	if len(head) > 64<<10 {
		head = head[:64<<10]
	}
	var (
		demux media.Demuxer
		mr    media.MetadataReader
		err   error
	)
	for _, d := range demuxers() {
		mr, err = d.InitMetadataReader(head, e.maxMetadataSize)
		if err == nil {
			demux = d
			break
		}
		if err != media.ErrNotThisFormat {
			return nil, mapDemuxerError(err)
		}
	}
	if demux == nil {
		// port of ngx_http_vod_identify_format's fallthrough (:1865-1869):
		// "failed to identify the file format" is VOD_BAD_DATA -> 404 —
		// unless the bytes are a WebVTT side file, which is a subtitle
		// asset, not a format failure (webvtt_reader_init,
		// vod/subtitle/webvtt_format.c:165). The sniff runs after mp4+mkv
		// so real media keep their identification order; extension alone
		// is never enough.
		if subtitles.IsWebVTT(data) {
			return e.parseSubtitleAsset(data)
		}
		return nil, unsupportedFormat("failed to identify the file format")
	}
	// Drive the metadata reader to completion from the whole-file buffer.
	// Offsets are file positions, so every follow-up read is a slice.
	setReaderFileSize(mr, int64(len(data)))
	var parts [][]byte
	offset := uint64(0)
	buf := head
	for i := 0; i < 8; i++ {
		var req media.ReadRequest
		parts, req, err = mr.ReadMetadata(offset, buf)
		if err == nil {
			break
		}
		if err != media.ErrAgain {
			return nil, mapDemuxerError(err)
		}
		offset = req.Offset
		if offset >= uint64(len(data)) {
			return nil, unsupportedFormat("failed to identify the file format")
		}
		// The whole file is already in memory, so serve the reader every
		// remaining byte instead of a fixed 64 KiB window. Large sections do
		// not fit that window: the Cues index of a long MKV can be hundreds of
		// KiB, and re-requesting the same window made this loop expire with
		// ErrAgain ("need more data") -> 404.
		buf = data[offset:]
	}
	if err != nil {
		return nil, mapDemuxerError(err)
	}
	params := media.ParseParams{
		ClipTo:        media.UnboundedClipTo,
		MaxFrameCount: 1 << 20,
		MaxFramesSize: 1 << 60,
		ParseType:     fullParseType,
		CodecsMask:    ^uint64(0),
	}
	base, err := demux.ParseMetadata(params, parts)
	if err != nil {
		return nil, mapDemuxerError(err)
	}
	tracks, req, err := demux.ReadFrames(params, base, nil, nil, nil)
	if err == media.ErrAgain {
		// MKV plans a Cues-selected window first, then parses it
		// (mkv_read_frames, mkv_format.c:2188). Serve the window from the
		// whole-file buffer.
		tracks, _, err = demux.ReadFrames(params, base, nil, nil, windowFor(data, req))
	}
	if err != nil {
		return nil, mapDemuxerError(err)
	}
	asset := &Asset{Data: data, Format: demux.ID(), DocType: metadataDocType(mr), Tracks: tracks.Tracks, FileSize: int64(len(data))}
	if demux.ID() == media.FormatIDMP4 {
		asset.HasStss = hasStss(data)
	}
	// No FrameWindow retention: MKV frame offsets are absolute file positions
	// since C1 stage 2 (rebased at parse time), so the retained Data serves
	// them directly with base 0 (sampleSource). The ReadAt load path
	// (parseMKVAsset) retains neither Data nor window and serves spans.
	var total uint64
	for i := range asset.Tracks {
		t := &asset.Tracks[i]
		fillBitrate(t)
		if t.MediaInfo.MediaType != media.MediaTypeSubtitle &&
			uint64(t.MediaInfo.DurationMillis) > total {
			total = uint64(t.MediaInfo.DurationMillis)
		}
	}
	if total == 0 {
		// No A/V tracks: a subtitle-only asset runs on its own timeline
		// (the VTT duration estimate). The reference's media set duration
		// is the subtitle duration here (subtitle_parse sets base.duration,
		// subtitle_format.c:142); without this the manifests would cover
		// an empty timeline.
		for i := range asset.Tracks {
			if uint64(asset.Tracks[i].MediaInfo.DurationMillis) > total {
				total = uint64(asset.Tracks[i].MediaInfo.DurationMillis)
			}
		}
	}
	asset.DurationMillis = total
	return asset, nil
}

// parseSubtitleAsset ports the subtitle identify + parse chain for a side
// file (webvtt_reader_init + webvtt_parse + subtitle_parse,
// vod/subtitle/webvtt_format.c:165 + :414 + subtitle_format.c:58): sniffed
// bytes become a one-track subtitle asset. There is no metadata/frames split
// to drive (subtitle_reader_read answers the whole buffer at once,
// subtitle_format.c:33) and no range selection: the whole file is parsed
// once, and requests slice the cue table.
func (e *Engine) parseSubtitleAsset(data []byte) (*Asset, error) {
	doc, err := subtitles.Parse(data)
	if err != nil {
		return nil, mapDemuxerError(err)
	}
	track := subtitles.NewTrack(doc, len(data))
	return &Asset{
		Data:           data,
		Format:         media.FormatIDWebVTT,
		Tracks:         []media.Track{track},
		DurationMillis: uint64(track.MediaInfo.DurationMillis),
		Subtitle:       doc,
	}, nil
}

// windowFor slices the frame-data window out of the whole-file buffer,
// clamping a window that runs past EOF exactly like ParseAll does (the
// Cues-selected window carries an extra read past the end time).
func windowFor(data []byte, req media.ReadRequest) []byte {
	if req.Offset >= uint64(len(data)) {
		return nil
	}
	end := req.Offset + req.Size
	if end > uint64(len(data)) {
		end = uint64(len(data))
	}
	return data[req.Offset:end]
}

// fillBitrate estimates a missing bitrate from the frame table, porting the
// mp4_parser.c:3292 fallback (total size * timescale * 8 / full duration).
// MP4 tracks parsed from esds already carry the file's bitrate and are left
// alone; MKV tracks always take this path.
func fillBitrate(t *media.Track) {
	if t.MediaInfo.Bitrate != 0 || t.MediaInfo.FullDuration == 0 {
		return
	}
	t.MediaInfo.Bitrate = uint32(t.TotalFramesSize * uint64(t.MediaInfo.Timescale) * 8 / t.MediaInfo.FullDuration)
}

// mapDemuxerError converts demuxer errors to the reference's status classes:
// corrupt input is VOD_BAD_DATA -> 404 (error_map, ngx_http_vod_utils.c:3),
// resource-limit rejections are VOD_BAD_REQUEST -> 400, everything else 500.
// The Go demuxers wrap sentinel errors, so classification is by message
// prefix where no sentinel applies; explicit 400-class sentinels (e.g. the
// MP4 track-count overflow, mp4_parser.c:2953 -> VOD_BAD_REQUEST) are
// honoured first.
func mapDemuxerError(err error) error {
	if err == nil {
		return nil
	}
	if se, ok := err.(*StatusError); ok {
		return se
	}
	// 400-class: request/limit rejections the reference raises as
	// VOD_BAD_REQUEST (track count, read-size limits).
	if isBadRequestError(err) {
		return BadRequest("%s", err.Error())
	}
	// Containers the engine recognises but cannot read: a fragmented MP4.
	// It keeps the reference's 404 class and message; the typed cause is
	// what stage 6 Part C adds. (A pipe-written MKV with an unknown Segment
	// size used to be here; backlog G6 reads it to EOF instead.)
	if isUnsupportedContainerError(err) {
		return unsupportedFormat("%s", err.Error())
	}
	return NotFound("%s", err.Error())
}

// rescaleTrack ports ngx_http_vod_update_track_timescale
// (ngx_http_vod_module.c:2676) for the no-clip path (single-file VOD: no
// clip_to, one frame part). Frames are rescaled through the running DTS so
// durations partition the new timescale exactly like the C; media_info
// follows (duration, full_duration, min_frame_duration clamped to >= 1,
// initial_pts_delay, timescale).
func rescaleTrack(t *media.Track, newTimescale uint32, ptsDelay uint32) error {
	cur := t.MediaInfo.Timescale
	dts := t.FirstFrameTimeOffset
	scaledDts := media.RescaleTime(dts, cur, newTimescale)
	clipStart := scaledDts
	t.FirstFrameTimeOffset = scaledDts
	t.TotalFramesDuration = 0
	for i := range t.Frames {
		f := &t.Frames[i]
		pts := dts + uint64(f.PTSDelay)
		scaledPts := media.RescaleTime(pts, cur, newTimescale)
		f.PTSDelay = uint32(scaledPts - scaledDts + uint64(ptsDelay))
		dts += uint64(f.Duration)
		next := media.RescaleTime(dts, cur, newTimescale)
		f.Duration = uint32(next - scaledDts)
		scaledDts = next
	}
	t.TotalFramesDuration += scaledDts - clipStart
	t.MediaInfo.Duration = media.RescaleTime(t.MediaInfo.Duration, cur, newTimescale)
	t.MediaInfo.FullDuration = media.RescaleTime(t.MediaInfo.FullDuration, cur, newTimescale)
	if t.MediaInfo.FullDuration == 0 {
		return NotFound("full duration is zero following rescale")
	}
	if t.MediaInfo.MediaType == media.MediaTypeVideo {
		if t.MediaInfo.MinFrameDuration != 0 {
			t.MediaInfo.MinFrameDuration = uint32(media.RescaleTime(uint64(t.MediaInfo.MinFrameDuration), cur, newTimescale))
			if t.MediaInfo.MinFrameDuration == 0 {
				t.MediaInfo.MinFrameDuration = 1
			}
		}
		if t.MediaInfo.Video != nil {
			t.MediaInfo.Video.InitialPTSDelay = uint32(media.RescaleTime(uint64(t.MediaInfo.Video.InitialPTSDelay), cur, newTimescale))
		}
	}
	t.MediaInfo.Timescale = newTimescale
	t.MediaInfo.FramesTimescale = newTimescale
	return nil
}

// requestTracks filters the asset's tracks by the descriptor's codec mask and
// the request's track masks, then validates per validate_streams
// (ngx_http_vod_module.c:2605): no surviving tracks is VOD_NO_STREAMS (404
// for segments, 400 otherwise); SINGLE_TRACK demands exactly one;
// SINGLE_TRACK_PER_MEDIA_TYPE demands at most one per A/V type. The result
// is in demuxer order with per-type Index values intact.
func requestTracks(route *Route, asset *Asset) ([]media.Track, error) {
	var out []media.Track
	// codecMatched distinguishes "the target cannot carry this codec" from
	// "the request named a track index that does not exist": both end as
	// VOD_NO_STREAMS, but only the first is an unsupported-codec error
	// (stage 6 Part C).
	codecMatched := false
	for i := range asset.Tracks {
		t := asset.Tracks[i]
		if t.MediaInfo.MediaType >= media.MediaTypeCount {
			continue
		}
		// Task B1b/B1c: an embedded text subtitle (Matroska SRT/ASS/SSA/WebVTT
		// or MP4 mov_text) is served as WebVTT whatever its source codec, so
		// the codec mask is checked against CodecWebVTT, not the container
		// codec (none of them is in a descriptor's mask). Image-based tracks
		// and recognised-but-unconverted text tracks never get a Doc and are
		// never served. Side-file WebVTT assets (FormatIDWebVTT) keep their
		// one subtitle track and its legacy serving path below.
		embedded := (asset.Format == media.FormatIDMKV || asset.Format == media.FormatIDMP4) &&
			t.MediaInfo.MediaType == media.MediaTypeSubtitle
		if embedded {
			if !embeddedSubtitleRouteAllows(route) {
				continue
			}
			if asset.SubDocs == nil || asset.SubDocs[i] == nil {
				continue
			}
			if !media.CodecInMask(media.CodecWebVTT, route.Desc.CodecsMask) {
				continue
			}
			if !media.TrackMaskIsBitSet(&route.TracksMask[media.MediaTypeSubtitle], t.Index) {
				continue
			}
			codecMatched = true
			out = append(out, t)
			continue
		}
		if !media.CodecInMask(t.MediaInfo.CodecID, route.Desc.CodecsMask) {
			continue
		}
		codecMatched = true
		// Subtitle tracks ignore the v/a track masks: extract_track_tokens
		// zeroes every media type's mask
		// (ngx_http_vod_request_parse.c:148), yet subtitle_parse never
		// consults required_tracks_mask — it filters by codecs_mask and
		// langs_mask only (subtitle_format.c:83-105). Measured: seg-1-v1-a1.vtt,
		// index-v1-a1.m3u8 and sub-v1.vtt all serve 200 on a subtitle asset
		// despite the v1/a1 tokens clearing the subtitle bit. Media tracks
		// keep the mask check; A/V assets carry no subtitle tracks, so
		// their behaviour is unchanged (a .vtt segment on them still 404s).
		if t.MediaInfo.MediaType != media.MediaTypeSubtitle &&
			!media.TrackMaskIsBitSet(&route.TracksMask[t.MediaInfo.MediaType], t.Index) {
			continue
		}
		out = append(out, t)
	}
	if len(out) == 0 {
		// port of ngx_http_vod_validate_streams (:2608-2628). The message
		// and status are the reference's; the typed cause only adds
		// errors.Is support (stage 6 Part C).
		if route.Desc.Class == ClassSegment {
			if !codecMatched {
				return nil, unsupportedCodec(http.StatusNotFound, "no matching streams were found, probably invalid segment index")
			}
			return nil, NotFound("no matching streams were found, probably invalid segment index")
		}
		if !codecMatched {
			return nil, unsupportedCodec(http.StatusBadRequest, "no matching streams were found")
		}
		return nil, BadRequest("no matching streams were found")
	}
	if route.Desc.Flags&ReqFlagSingleTrack != 0 && len(out) != 1 {
		return nil, BadRequest("got %d streams while only a single stream is supported", len(out))
	}
	if route.Desc.Flags&ReqFlagSingleTrackPerMediaType != 0 {
		var counts [media.MediaTypeCount]uint32
		for _, t := range out {
			counts[t.MediaInfo.MediaType]++
		}
		if counts[media.MediaTypeVideo] > 1 || counts[media.MediaTypeAudio] > 1 {
			return nil, BadRequest("one stream at most per media type is allowed video=%d audio=%d",
				counts[media.MediaTypeVideo], counts[media.MediaTypeAudio])
		}
		if counts[media.MediaTypeSubtitle] > 0 && len(out) != 1 {
			return nil, BadRequest("cannot mix a subtitle track with other track types")
		}
	}
	return out, nil
}

// embeddedSubtitleRouteAllows reports whether a route can carry an embedded
// Matroska subtitle track in its served set. Subtitle-specific artifacts
// (master, text manifest, .vtt) can; A/V payloads (init, fragment, TS/fMP4
// segment, iframes) cannot. An HLS media playlist mixes its tracks into one
// segment stream, so it carries subtitles only when the request selects
// nothing else: `index-t2.m3u8` is the subtitle rendition, `index-v1-a1.m3u8`
// is the A/V one.
func embeddedSubtitleRouteAllows(route *Route) bool {
	switch route.Kind {
	case KindHLSMaster, KindDASHManifest, KindHLSVTT, KindDASHVTT:
		return true
	case KindHLSIndex:
		for _, mt := range []media.MediaType{media.MediaTypeVideo, media.MediaTypeAudio} {
			for _, w := range route.TracksMask[mt] {
				if w != 0 {
					return false
				}
			}
		}
		return true
	}
	return false
}

// ServeTracks returns request-filtered tracks rescaled to the descriptor
// timescale, with RFC 6381 codec names attached. The asset's cached tables
// are never mutated: filtering copies the slice header and rescaling copies
// the frames.
func (e *Engine) ServeTracks(route *Route, asset *Asset) ([]media.Track, error) {
	tracks, err := requestTracks(route, asset)
	if err != nil {
		return nil, err
	}
	// The -da<N> default-audio token names a per-type Number; it is a 400
	// when no served audio track carries it (like any other bad track token).
	if route.DefaultAudio > 0 {
		found := false
		for i := range tracks {
			if tracks[i].MediaInfo.MediaType == media.MediaTypeAudio &&
				int(tracks[i].Index)+1 == route.DefaultAudio {
				found = true
				break
			}
		}
		if !found {
			return nil, BadRequest("default audio track %d does not exist", route.DefaultAudio)
		}
	}
	// The -dt<N> default-subtitle token names a servable subtitle Number.
	if route.DefaultSubtitle > 0 {
		found := false
		for i := range tracks {
			if tracks[i].MediaInfo.MediaType == media.MediaTypeSubtitle &&
				int(tracks[i].Index)+1 == route.DefaultSubtitle {
				found = true
				break
			}
		}
		if !found {
			return nil, BadRequest("default subtitle track %d does not exist", route.DefaultSubtitle)
		}
	}
	out := make([]media.Track, len(tracks))
	for i, t := range tracks {
		out[i] = t
		out[i].Frames = append([]media.Frame(nil), t.Frames...)
		if t.MediaInfo.Video != nil {
			vc := *t.MediaInfo.Video
			out[i].MediaInfo.Video = &vc
		}
		if t.MediaInfo.Audio != nil {
			ac := *t.MediaInfo.Audio
			out[i].MediaInfo.Audio = &ac
		}
		out[i].MediaInfo.CodecName = codec.CodecName(&out[i].MediaInfo, nil)
		// The demuxers keep the raw 3-letter language code; the reference
		// resolves it through its language table at parse time
		// (mp4_parser.c:531-541 over language_code.c), so the engine
		// completes that deferred resolution here (lang.go). Subtitle
		// tracks skip it: subtitle_parse sets tags directly — lang_str
		// "eng", never the rfc5646 short form — and only falls back to
		// English when no sequence language exists
		// (subtitle_format.c:89-97), so resolving would corrupt lang="eng"
		// into lang="en" on the DASH text AdaptationSet.
		if out[i].MediaInfo.MediaType != media.MediaTypeSubtitle {
			if raw := out[i].MediaInfo.Tags.LangStr; raw != "" {
				out[i].MediaInfo.Tags.LangStr, out[i].MediaInfo.Tags.Label =
					resolveLanguage(raw, out[i].MediaInfo.Tags.Label)
			}
		}
		if err := rescaleTrack(&out[i], route.Desc.Timescale, 0); err != nil {
			return nil, err
		}
	}
	return out, nil
}

// ClipTiming synthesizes the single-clip timeline for manifests: one clip of
// the asset duration starting at 0 (media_set.timing for a local file).
func ClipTiming(asset *Asset) media.ClipTiming {
	total := uint32(asset.DurationMillis)
	return media.ClipTiming{
		Durations:       []uint32{total},
		Times:           []uint64{0},
		OriginalTimes:   []uint64{0},
		SegmentBaseTime: 0,
		TotalDuration:   uint64(total),
		FirstTime:       0,
	}
}

// ManifestDurations ports the estimate half of get_segment_durations for a
// manifest request: nominal-grid durations over the asset timeline
// (segmenter_get_segment_durations_estimate, vod/segmenter.c:1672).
func (e *Engine) ManifestDurations(asset *Asset) (*segment.SegmentDurations, error) {
	timing := ClipTiming(asset)
	return segment.EstimateForSet(e.segConf, timing, false, 0, segment.SequenceInfo{}, 0)
}

// ManifestDurationsForTracks is ManifestDurations over an explicit (served) track
// set rather than the whole asset. A muxed HLS playlist's segment grid is the max
// over the tracks IN THE REQUEST: measured 2026-10-20, `index-v1.m3u8` on
// avc_aac.mp4 is 3 segments on the reference (video is exactly 12.000 s) while the
// asset runs to 12.021 s on audio - using the asset duration produced a phantom
// 0.021 s fourth segment in a video-only playlist. DASH was already correct
// because its durations are computed per media type.
func (e *Engine) ManifestDurationsForTracks(tracks []media.Track) (*segment.SegmentDurations, error) {
	total := uint32(TrackSetDurationMillis(tracks))
	timing := media.ClipTiming{
		Durations:       []uint32{total},
		Times:           []uint64{0},
		OriginalTimes:   []uint64{0},
		SegmentBaseTime: 0,
		TotalDuration:   uint64(total),
		FirstTime:       0,
	}
	return segment.EstimateForSet(e.segConf, timing, false, 0, segment.SequenceInfo{}, 0)
}

// ManifestDurationsForTracksAligned is ManifestDurationsForTracks with the
// segment grid snapped to the asset's video key frames (see keyFrameGrid).
// The grid is asset-level, so audio-only renditions share the video
// segments' boundaries instead of drifting on their own nominal grid.
// Only HLS fMP4 playlists use it (see handleHLSIndex); TS keeps the
// nominal grid the reference emits.
func (e *Engine) ManifestDurationsForTracksAligned(asset *Asset, tracks []media.Track) (*segment.SegmentDurations, error) {
	total := uint32(TrackSetDurationMillis(tracks))
	timing := media.ClipTiming{
		Durations:       []uint32{total},
		Times:           []uint64{0},
		OriginalTimes:   []uint64{0},
		SegmentBaseTime: 0,
		TotalDuration:   uint64(total),
		FirstTime:       0,
	}
	return segment.EstimateForSet(e.segConf, timing, false, 0, alignedSeq(asset), 0)
}

// SegmentRange ports the no-discontinuity range lookup for a segment request
// (segmenter_get_start_end_ranges_no_discontinuity, vod/segmenter.c:495)
// over an explicit total: the REQUEST tracks' max duration, not the asset's.
// A single-track request past its own track's end 404s even while a longer
// track exists in the file (DASH fragment-4-v1-x3 on avc_aac.mp4: video ends
// at 12000 ms, the asset runs to 12021 ms on audio — the reference's media
// set holds one track, its ranges end at 3 segments, the request 404s). A
// segment index past the end yields zero ranges, which the caller turns into
// 404 (empty clip ranges behave as VOD_NO_STREAMS downstream).
func (e *Engine) SegmentRange(totalMillis uint64, segIndex uint32) (startMs, endMs uint64, ok bool) {
	return e.segmentRange(totalMillis, segIndex, segment.SequenceInfo{})
}

// SegmentRangeAligned is SegmentRange with the window snapped to the
// asset's video key frames (see keyFrameGrid). It is used whenever the
// resolved HLS container is fMP4 (FragmentBody/SegmentWindow select on
// hlsSegmentsAligned, mirroring the server's container choice): fMP4 segments
// must start on a key frame for random access, while TS keeps the nominal grid
// the reference emits.
func (e *Engine) SegmentRangeAligned(asset *Asset, totalMillis uint64, segIndex uint32) (startMs, endMs uint64, ok bool) {
	return e.segmentRange(totalMillis, segIndex, alignedSeq(asset))
}

// SegmentWindow reports the media time a segment/fragment response covers,
// for request hooks. It mirrors the body builders exactly (FragmentBody in
// bodies.go, TSBody in ts.go): the request tracks' frame extent and the
// container's grid, aligned for HLS fMP4 and nominal otherwise. It performs no
// rescaling, so it is cheap relative to building the body and never mutates
// the cached asset.
func (e *Engine) SegmentWindow(route *Route, asset *Asset) (startMS, endMS uint64, ok bool) {
	tracks, err := requestTracks(route, asset)
	if err != nil {
		return 0, 0, false
	}
	total := initDurationMillis(tracks)
	if hlsSegmentsAligned(route, tracks) {
		return e.SegmentRangeAligned(asset, total, route.SegmentIndex)
	}
	return e.SegmentRange(total, route.SegmentIndex)
}

func (e *Engine) segmentRange(totalMillis uint64, segIndex uint32, seq segment.SequenceInfo) (startMs, endMs uint64, ok bool) {
	timing := media.ClipTiming{
		Durations:       []uint32{uint32(totalMillis)},
		Times:           []uint64{0},
		OriginalTimes:   []uint64{0},
		SegmentBaseTime: 0,
		TotalDuration:   uint64(totalMillis),
		FirstTime:       0,
	}
	res, err := segment.StartEndRangesNoDiscontinuity(&segment.ClipRangesParams{
		Conf:                e.segConf,
		Timing:              timing,
		SegmentIndex:        segIndex,
		AllowLastSegment:    true,
		KeyFrameDurations:   seq.KeyFrameDurations,
		FirstKeyFrameOffset: seq.FirstKeyFrameOffset,
	})
	if err != nil || res.ClipCount == 0 || len(res.Ranges) == 0 {
		return 0, 0, false
	}
	return res.Ranges[0].Start, res.Ranges[0].End, true
}

// keyFrameGrid derives the asset's video key-frame grid for aligned
// segmentation (vod_align_segments_to_key_frames): boundary durations in
// milliseconds plus the first key frame's offset. It returns nil when the
// asset has no usable video key frames, leaving the nominal grid in place.
//
// The tick-to-millisecond conversion truncates instead of using
// RescaleTime on purpose: RescaleTime rounds half-up, which can push a
// snapped boundary up to a millisecond past the key frame it names, and
// the rescaled window would then exclude that very key frame.
func keyFrameGrid(asset *Asset) (durations []uint32, firstOffset int64) {
	if asset == nil {
		return nil, 0
	}
	var vt *media.Track
	for i := range asset.Tracks {
		if asset.Tracks[i].MediaInfo.MediaType == media.MediaTypeVideo {
			vt = &asset.Tracks[i]
			break
		}
	}
	if vt == nil || vt.MediaInfo.Timescale == 0 || len(vt.Frames) == 0 {
		return nil, 0
	}
	ts := uint64(vt.MediaInfo.Timescale)
	var bounds []uint64
	cum := vt.FirstFrameTimeOffset
	for _, f := range vt.Frames {
		if f.KeyFrame != 0 {
			bounds = append(bounds, cum*1000/ts)
		}
		cum += uint64(f.Duration)
	}
	if len(bounds) < 2 {
		return nil, 0
	}
	total := cum * 1000 / ts
	durations = make([]uint32, 0, len(bounds))
	prev := bounds[0]
	for _, b := range bounds[1:] {
		durations = append(durations, uint32(b-prev))
		prev = b
	}
	durations = append(durations, uint32(total-prev))
	return durations, int64(bounds[0])
}

// alignedSeq builds the SequenceInfo for aligned segmentation from the
// asset's video key frames, or the zero value (nominal grid) without them.
func alignedSeq(asset *Asset) segment.SequenceInfo {
	if kf, kfo := keyFrameGrid(asset); kf != nil {
		return segment.SequenceInfo{FirstKeyFrameOffset: kfo, KeyFrameDurations: kf}
	}
	return segment.SequenceInfo{}
}

// sliceFrames selects a track's frames for [startTick, endTick) in the
// rescaled (request-timescale) domain, porting the mp4 stts walk's window
// semantics (mp4_parser.c:669-1163 as ported in internal/mp4/frames.go
// parseStts): the first included frame is the first with start >= range
// start (the containing frame is skipped via divCeil), and emission runs
// while the frame start is below the range end. Returns the selected frames,
// the first frame's DTS (tfdt), its index in the full table (for the
// writer's per-sequence counters), and whether any frame was selected. An
// empty selection is legal (the reference emits an empty traf with tfdt 0 —
// measured on the last segment of avc_aac.mp4).
func sliceFrames(t *media.Track, startTick, endTick uint64) (frames []media.Frame, firstDTS uint64, firstIndex uint32, ok bool) {
	dts := t.FirstFrameTimeOffset
	var index uint32
	for _, f := range t.Frames {
		start := dts
		dts += uint64(f.Duration)
		if start < startTick || start >= endTick {
			index++
			continue
		}
		if len(frames) == 0 {
			firstDTS = start
			firstIndex = index
		}
		frames = append(frames, f)
		index++
	}
	if len(frames) == 0 {
		return nil, 0, 0, false
	}
	return frames, firstDTS, firstIndex, true
}

// isBadRequestError reports the 400-class sentinel errors the demuxers raise
// for request/limit rejections (VOD_BAD_REQUEST in the C: track-count
// overflow, read-size limits).
func isBadRequestError(err error) bool {
	return errors.Is(err, mkv.ErrBadRequest) || errors.Is(err, mp4.ErrBadRequest)
}

// isUnsupportedContainerError reports the recognised-but-unreadable container
// classes (stage 6 Part C): a fragmented MP4. An MKV with an unknown Segment
// size is readable since backlog G6 (it runs to EOF).
func isUnsupportedContainerError(err error) bool {
	return errors.Is(err, mp4.ErrFragmented)
}

// SegmentConf exposes the segmenter config (durations mode, max segment
// duration for TARGETDURATION/minBufferTime floors).
func (e *Engine) SegmentConf() *segment.Conf { return e.segConf }

// CacheStats exposes the metadata-cache counters for structured logging.
func (e *Engine) CacheStats() (hits, misses, evictions uint64) {
	e.cache.mu.Lock()
	defer e.cache.mu.Unlock()
	return e.cache.hits, e.cache.misses, e.cache.evictions
}

// LoadCount reports how many uncached load-pipeline executions have run: one
// per single-flight leader, including failures. It is the backlog-C2 gate
// counter (N concurrent cold LoadAsset calls advance it by exactly one) and
// is otherwise unused in production.
func (e *Engine) LoadCount() uint64 { return e.loads.Load() }

// StatusCode maps an error to its HTTP status for the top-level handler.
func StatusCode(err error) int {
	if se, ok := err.(*StatusError); ok {
		return se.code
	}
	return http.StatusInternalServerError
}

// completeHEVCTracks repairs empty Matroska decoder configurations before the
// asset is cached or persisted. Limit the read to one bounded access unit.
func (e *Engine) completeHEVCTracks(f io.ReaderAt, tracks []media.Track) {
	for i := range tracks {
		t := &tracks[i]
		extra := t.MediaInfo.ExtraData
		if t.MediaInfo.CodecID != media.CodecHEVC || len(extra) != 23 || extra[22] != 0 || len(t.Frames) == 0 {
			continue
		}
		first := t.Frames[0]
		if first.Size > 4<<20 {
			continue
		}
		sample, err := e.readAt(f, first.Offset, uint64(first.Size), false, 0)
		if err != nil {
			continue
		}
		repaired, err := mkv.CompleteHEVCConfig(extra, sample)
		if err != nil {
			e.slogger().Warn("vod: HEVC decoder configuration recovery failed", "track", t.MediaInfo.TrackID, "error", err)
			continue
		}
		t.MediaInfo.ExtraData = repaired
	}
}
