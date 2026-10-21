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
	"errors"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"sync"
	"sync/atomic"
	"time"

	"github.com/kownip/vod/internal/codec"
	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/mkv"
	"github.com/kownip/vod/internal/mp4"
	"github.com/kownip/vod/internal/segment"
	"github.com/kownip/vod/internal/subtitles"
)

// Engine serves parsed routes. All request logic lives here so cmd/vod stays
// free of it.
type Engine struct {
	root            string
	segConf         *segment.Conf
	cache           *metaCache
	maxMetadataSize uint64
	// validateCache is PLAN.md D5's opt-in safety net. The DEFAULT is false:
	// the reference validates nothing (no mtime, no etag, no size), so a file
	// replaced under a running server keeps serving stale metadata, and
	// reproducing that is a deliberate fidelity choice. Turning it on makes
	// LoadAsset compare size+mtime against the parsed bytes and reparse on a
	// mismatch. It is a flag rather than the default so the byte-identical
	// tests keep measuring the reference's actual behaviour.
	validateCache bool
	// flights is the C2 single-flight table (docs/backlog.md C2): concurrent
	// cold LoadAsset calls for the same cache key join one parse instead of
	// each parsing the file. Guarded by mu; entries are deleted when the
	// leader finishes, so the table holds only in-flight parses, never
	// results (errors in particular are shared with the waiters, never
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
}

// flight is one in-flight uncached load. Waiters block on done, then read
// asset/err: close(done) happens after both are written, so the read is
// race-free without holding mu.
type flight struct {
	done  chan struct{}
	asset *Asset
	err   error
}

// SetCacheValidation turns the D5 opt-in validator on or off. Off is the
// faithful default; see the validateCache field and cache.go.
func (e *Engine) SetCacheValidation(on bool) { e.validateCache = on }

// NewEngine builds an engine over a content root with the reference's
// segmentation settings (tests/reference/nginx.conf: 4 s segments,
// last_short, estimate, no alignment — the combination measured clean for
// every corpus file and protocol).
func NewEngine(root string, segmentDuration uint64) (*Engine, error) {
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
		root:            root,
		segConf:         conf,
		cache:           newMetaCache(64),
		maxMetadataSize: 64 << 20,
		flights:         make(map[string]*flight),
	}, nil
}

// MappedPath joins the content root and the requested file, sanitised: no
// traversal (the reference's mapped_uri is a raw path join — CONTEXT.md §3
// Stage 1 — so sanitising here is a hardening of the glue, not a behaviour
// change for legal paths).
func (e *Engine) MappedPath(file string) (string, error) {
	if file == "" || file == "." || file == ".." {
		return "", NotFound("bad path %q", file)
	}
	clean := filepath.Clean(string(filepath.Separator) + file)
	abs := filepath.Join(e.root, clean)
	rel, err := filepath.Rel(e.root, abs)
	if err != nil || rel == ".." || len(rel) > 2 && rel[:3] == "../" {
		return "", NotFound("bad path %q", file)
	}
	return abs, nil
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

// LoadAsset returns the cached asset for (host, mappedPath), parsing the
// file on a miss. The cache key is md5(host + mapped_uri) exactly like the
// reference (cache.go; PLAN.md D5: no mtime validation, deliberately).
//
// Backlog C2: the parse runs under a single-flight group keyed like the
// cache, so N concurrent cold requests perform exactly one parse and share
// its outcome (success pointer or error); only a success is cached.
func (e *Engine) LoadAsset(host, mapped string) (*Asset, error) {
	key := fileKey(host, mapped)
	if a, ok := e.cache.get(key); ok {
		if !e.validateCache || assetMatchesFile(a, mapped) {
			return a, nil
		}
		// D5 opt-in: the file changed under us. Fall through and reparse; the
		// stale entry is replaced by the put below (assets are immutable, so a
		// concurrent reader keeps its snapshot, exactly like an eviction).
	}

	e.mu.Lock()
	if c, ok := e.flights[key]; ok {
		e.mu.Unlock()
		<-c.done
		return c.asset, c.err
	}
	c := &flight{done: make(chan struct{})}
	e.flights[key] = c
	e.mu.Unlock()

	asset, err := e.loadAndCache(key, mapped)

	e.mu.Lock()
	delete(e.flights, key)
	c.asset, c.err = asset, err
	e.mu.Unlock()
	close(c.done)
	return asset, err
}

// loadAndCache is the single-flight leader's work: read the file, parse it,
// and cache the asset on success. Failures are returned to the leader and
// its waiters but never cached, so the next request retries.
//
// C1 STAGE 1 (MP4) + STAGE 2 (MKV): both sources take ReadAt-driven parse
// paths (parseMP4Asset / parseMKVAsset): only identification, metadata and
// the frame window cross the wire, and no media byte is retained — the
// cached asset holds the frame tables with absolute file offsets plus, for
// MP4, the moov. A segment request opens the file, reads one span covering
// its selected samples (interleaved gaps included, the reduced `read_cache`
// planner) and closes. WebVTT side files keep the v1 whole-file read (there
// is no metadata/frames split to drive). File handles are never cached: the
// metadata loop holds one open file for the duration of the parse and each
// segment body opens its own for one span read, so LRU eviction needs no
// close hook and an evicted asset's readers keep their bytes (assets stay
// immutable).
//
// What stage 2 deliberately does NOT do (docs/backlog.md C1): the MKV frame
// window parsed here still covers the FULL range (first cluster to EOF), and
// manifests still parse the full table. Per-request small windows and
// metadata-only manifests change output bytes (provenance: TestWindowedTail*,
// D8's frame-extent rule), so the window stays full-range until that
// equivalence is resolved — the win is retained bytes (tables, not media),
// not read bytes.
func (e *Engine) loadAndCache(key, mapped string) (*Asset, error) {
	e.loads.Add(1)
	if e.beforeLoad != nil {
		e.beforeLoad()
	}
	f, err := os.Open(mapped)
	if err != nil {
		return nil, NotFound("failed to open %q", mapped)
	}
	st, err := f.Stat()
	if err != nil {
		f.Close()
		return nil, NotFound("failed to open %q", mapped)
	}
	size := st.Size()
	headLen := min(int64(mp4HeadSize), size)
	head := make([]byte, headLen)
	if headLen > 0 {
		// ReadAt returns io.EOF alongside a short read at end of file;
		// the head is only box headers for identify, so a short head is
		// still usable. An empty file yields an empty head and falls
		// through to the legacy path (identify fails -> 404 downstream).
		if n, err := f.ReadAt(head, 0); err != nil && n == 0 && headLen > 0 {
			f.Close()
			return nil, NotFound("failed to open %q", mapped)
		} else {
			head = head[:n]
		}
	}
	e.metaReads.Add(uint64(len(head)))
	if mr, merr := (mp4.Demuxer{}).InitMetadataReader(head, e.maxMetadataSize); merr == nil {
		asset, perr := e.parseMP4Asset(f, mapped, size, st.ModTime(), mr, head)
		f.Close()
		if perr != nil {
			return nil, perr
		}
		e.cache.put(key, asset)
		return asset, nil
	} else if merr != media.ErrNotThisFormat {
		f.Close()
		return nil, mapDemuxerError(merr)
	}
	if mr, merr := (mkv.Demuxer{}).InitMetadataReader(head, e.maxMetadataSize); merr == nil {
		asset, perr := e.parseMKVAsset(f, mapped, size, st.ModTime(), mr, head)
		f.Close()
		if perr != nil {
			return nil, perr
		}
		e.cache.put(key, asset)
		return asset, nil
	} else if merr != media.ErrNotThisFormat {
		f.Close()
		return nil, mapDemuxerError(merr)
	}
	f.Close()
	// Neither MP4 nor MKV: WebVTT side files keep the whole-file behaviour
	// (there is no metadata/frames split to drive; parseSubtitleAsset parses
	// the cues once).
	data, err := os.ReadFile(mapped)
	if err != nil {
		return nil, NotFound("failed to open %q", mapped)
	}
	asset, err := e.parseAsset(data)
	if err != nil {
		return nil, err
	}
	asset.Path = mapped
	asset.FileSize = size
	if st2, statErr := os.Stat(mapped); statErr == nil {
		asset.ModTime = st2.ModTime()
	}
	e.cache.put(key, asset)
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

// readAt serves one ReadRequest with os.File.ReadAt — the Go spelling of the
// file read the nginx state machine performs before re-entering a parser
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
func (e *Engine) readAt(f *os.File, offset, size uint64, sample bool, flags uint32) ([]byte, error) {
	if size == 0 {
		if flags&media.ReadFlagAllowEmptyRead != 0 {
			return nil, nil
		}
		return nil, NotFound("empty read at offset %d", offset)
	}
	buf := make([]byte, size)
	n, err := f.ReadAt(buf, int64(offset))
	if err != nil && err != io.EOF {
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

// readAtPath is the per-request sample path: open, one span ReadAt, close.
// Opening per request (instead of caching a handle in the Asset) is
// deliberate: the LRU has no close-on-eviction hook, and a cached *os.File
// would race eviction against in-flight segment bodies. One open+ReadAt+close
// per segment is dwarfed by the mux that follows.
func (e *Engine) readAtPath(path string, offset, size uint64, sample bool, flags uint32) ([]byte, error) {
	f, err := os.Open(path)
	if err != nil {
		return nil, NotFound("failed to open %q", path)
	}
	defer f.Close()
	return e.readAt(f, offset, size, sample, flags)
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
func (e *Engine) parseMP4Asset(f *os.File, mapped string, size int64, modTime time.Time, mr media.MetadataReader, head []byte) (*Asset, error) {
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
			return nil, NotFound("failed to identify the file format")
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
	asset := &Asset{Format: demux.ID(), Tracks: tracks.Tracks, Path: mapped, FileSize: size, ModTime: modTime}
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
func (e *Engine) parseMKVAsset(f *os.File, mapped string, size int64, modTime time.Time, mr media.MetadataReader, head []byte) (*Asset, error) {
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
			return nil, NotFound("failed to identify the file format")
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
	tracks, req, err := demux.ReadFrames(params, base, nil, nil, nil)
	if err != media.ErrAgain {
		if err != nil {
			return nil, mapDemuxerError(err)
		}
		// No frames (empty range): metadata-only asset, same shape as the
		// legacy path's no-frames return.
		asset := &Asset{Format: demux.ID(), Tracks: tracks.Tracks, Path: mapped, FileSize: size, ModTime: modTime}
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
	window, err := e.readAt(f, req.Offset, want, false, req.Flags)
	if err != nil {
		return nil, err
	}
	tracks, _, err = demux.ReadFrames(params, base, nil, nil, window)
	if err != nil {
		return nil, mapDemuxerError(err)
	}
	asset := &Asset{Format: demux.ID(), Tracks: tracks.Tracks, Path: mapped, FileSize: size, ModTime: modTime}
	for i := range asset.Tracks {
		fillBitrate(&asset.Tracks[i])
	}
	asset.DurationMillis = assetTotalDuration(asset.Tracks)
	return asset, nil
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

// assetMatchesFile is the D5 opt-in validator: the cached asset still describes
// the file on disk when both its size and its mtime are unchanged. Size alone
// catches truncation/replacement; mtime catches edits that keep the length.
// It is a cheap stat, and it is only called when validation is enabled.
// C1: the size comes from the file stat at parse time (FileSize), because MP4
// assets no longer retain Data to measure.
func assetMatchesFile(a *Asset, mapped string) bool {
	st, err := os.Stat(mapped)
	if err != nil {
		return false
	}
	return a.FileSize == st.Size() && a.ModTime.Equal(st.ModTime())
}

// parseAsset ports the identify + read_metadata + parse_metadata + read_frames
// chain for a whole file: try each demuxer in order (mp4 then mkv), drive its
// metadata reader to completion from the in-memory buffer, parse metadata
// with all codecs/tracks selected, then materialise the full frame table.
//
// C1 STAGE 2 OWNS THIS FUNCTION for MKV and WebVTT side files: they keep the
// whole-file read because MKV frame offsets index the parsed cluster window
// (mkv_format.c:1836), not file positions. MP4 sources no longer reach here
// (loadAndCache routes them to parseMP4Asset); the mp4 demuxer stays in the
// identify list only so direct callers keep the old behaviour.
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
		return nil, NotFound("failed to identify the file format")
	}
	// Drive the metadata reader to completion from the whole-file buffer.
	// Offsets are file positions, so every follow-up read is a slice.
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
			return nil, NotFound("failed to identify the file format")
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
	asset := &Asset{Data: data, Format: demux.ID(), Tracks: tracks.Tracks, FileSize: int64(len(data))}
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
	for _, t := range asset.Tracks {
		if t.MediaInfo.MediaType >= media.MediaTypeCount {
			continue
		}
		if !media.CodecInMask(t.MediaInfo.CodecID, route.Desc.CodecsMask) {
			continue
		}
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
		// port of ngx_http_vod_validate_streams (:2608-2628)
		if route.Desc.Class == ClassSegment {
			return nil, NotFound("no matching streams were found, probably invalid segment index")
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

// ServeTracks returns request-filtered tracks rescaled to the descriptor
// timescale, with RFC 6381 codec names attached. The asset's cached tables
// are never mutated: filtering copies the slice header and rescaling copies
// the frames.
func (e *Engine) ServeTracks(route *Route, asset *Asset) ([]media.Track, error) {
	tracks, err := requestTracks(route, asset)
	if err != nil {
		return nil, err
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
// asset's video key frames (see keyFrameGrid). Only the HLS fMP4 path uses
// it (FragmentBody selects on route.Proto): fMP4 segments must start on a
// key frame for random access, while TS keeps the nominal grid the
// reference emits.
func (e *Engine) SegmentRangeAligned(asset *Asset, totalMillis uint64, segIndex uint32) (startMs, endMs uint64, ok bool) {
	return e.segmentRange(totalMillis, segIndex, alignedSeq(asset))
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
