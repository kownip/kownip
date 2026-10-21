// Metadata cache: an LRU. Stage 2a keys it on the Source ID (the Host header
// stops participating when the engine moves behind Source/File); the
// reference's md5(host + mapped_uri) derivation still exists in fileKey for
// the router test that pins it.
//
// Ports the file_key computation (ngx_http_vod_module.c:3972-3982, prefix
// from :5492) and the metadata-cache lookup/store around
// ngx_http_vod_state_machine_parse_metadata.
//
// PROMINENT DEVIATION NOTE (PLAN.md D5, DECIDED 2026-10-20): the reference
// validates nothing — no mtime, no etag, no size. A file replaced under a
// running server keeps serving the OLD metadata until eviction (measured live:
// stale hvcC contaminated 3 goldens, tests/README.md "The metadata cache will
// lie to you").
//
// D5 resolution: the DEFAULT stays faithful (path-only keying, no validation),
// because that staleness is observable reference behaviour and the
// byte-identical gates must keep measuring it. Operators who replace media
// under a running server can opt in with -cache-validate, which compares size
// and mtime from the Source's File and reparses on a mismatch
// (Engine.SetCacheValidation, assetMatchesSource). Pinned by
// TestCacheValidationOptIn, which proves the staleness with the flag off and
// the fresh metadata with it on.
package httpx

import (
	"container/list"
	"crypto/md5"
	"encoding/hex"
	"sync"
	"time"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/subtitles"
)

// fileKey ports the file_key computation (ngx_http_vod_module.c:3972-3982):
// md5(host + mapped_uri). mapped_uri here is the sanitised absolute
// filesystem path (local mode); the Host header is hashed in front exactly
// like the reference. The stage-2a engine keys its cache by the Source ID
// directly (LoadAsset); this helper and TestFileKeyIncludesHost stay as the
// pinned reference derivation until the versioned cache lands (stage 3).
func fileKey(host, mappedURI string) string {
	sum := md5.Sum([]byte(host + mappedURI))
	return hex.EncodeToString(sum[:])
}

// Asset is one cached file's parsed metadata: the full frame tables in
// source timescale plus whatever source bytes the serving path still needs.
// The frame tables are parsed once (PARSE_FLAG_FRAMES_ALL-class work) and
// every request slices them; this is the v1 simplification of the
// reference's two-phase metadata/frames split (CONTEXT.md §3 Stage 2),
// documented in engine.go.
//
// C1 (MP4 stage 1, MKV stage 2): a file-backed asset retains NO media
// bytes. MP4 frames come from the moov tables (offsets are real file
// positions, mp4_parser_parse_stco_atom, vod/mp4/mp4_parser.c:1327) and MKV
// frames are rebased to file positions at parse time (internal/mkv,
// C1 stage 2), so sample bytes are pulled on demand through ID with one
// span ReadAt per segment. MP4 retains only the moov part (it backs the
// parsed tables and the stss presence check); MKV retains only the frame
// tables. See docs/backlog.md C1.
type Asset struct {
	// Data is the whole source file for legacy whole-file assets only
	// (direct parseAsset callers in tests, and WebVTT side files whose cue
	// bodies render from Subtitle). LoadAsset never sets it for MP4/MKV;
	// use ID/ReadAt instead.
	Data []byte
	// FrameWindow is retired (always nil from LoadAsset since C1 stage 2):
	// MKV frame offsets used to index the parsed cluster buffer rather than
	// file positions (mkv_format.c:1836); they are now absolute, so no
	// window is retained or served. The field stays for the legacy
	// whole-file shape until its last test caller migrates (sampleSource
	// still honours it).
	FrameWindow []byte
	// Moov is the retained moov box (full box, header included) for MP4
	// assets: it backs the parsed trak tables and the stss presence probe.
	// KBs, not MBs. Nil for MKV/WebVTT.
	Moov []byte
	// HasStss reports whether the MP4 source's moov contains an stss atom,
	// precomputed at parse time because Data is not retained for MP4. Port
	// of the `stss->size == 0 → return VOD_OK (bitrate untouched)' preamble
	// of mp4_parser_parse_stsz_atom_key_frame_bitrate
	// (vod/mp4/mp4_parser.c:1629-1642).
	HasStss bool
	// ID is the Source ID this asset was opened with, used for on-demand
	// sample reads through Source.Open (MP4 stage 1, MKV stage 2). Set for
	// every asset, including legacy ones.
	ID string
	// FileSize is the source file's size at parse time. It feeds the D5
	// opt-in validator (assetMatchesSource) now that MP4 assets carry no Data
	// to measure.
	FileSize int64
	// Format is the demuxer that identified the file (FORMAT_ID_*).
	Format media.FormatID
	// Tracks are the full-file frame tables in source timescale, in demuxer
	// order, before request filtering and timescale normalisation.
	Tracks []media.Track
	// DurationMillis is the asset duration (max over A/V tracks), the
	// "longest track wins" summary (mp4_parser.c:2980-2985).
	DurationMillis uint64
	// ModTime is the source file's mtime at parse time. It is NOT emitted
	// (the reference sends no Last-Modified and ignores If-Modified-Since)
	// and NOT a cache validator (PLAN.md D5: path-only keying, deliberately).
	// Retained for operator logging only.
	ModTime time.Time
	// Subtitle is the parsed side file for WebVTT assets (nil for media).
	// The cue table lives here rather than in Track.Frames: cue bodies are
	// rendered from the Doc by the subtitle builders, while Frames stays
	// empty (port of subtitle_parse, which never fills a frame table —
	// cues become frames only per request range in webvtt_parse_frames).
	Subtitle *subtitles.Doc
	// Bitrates/CodecNames are filled per track below; CodecName is computed
	// at serve time from ExtraData (media_format_finalize_track).
}

// cacheEntry is one LRU row.
type cacheEntry struct {
	key   string
	asset *Asset
}

// metaCache is a mutex-guarded LRU of parsed assets. Capacity is in entries
// (the reference sizes its cache in bytes: vod_metadata_cache 256m; entries
// is the honest v1 equivalent for whole-file assets — documented).
type metaCache struct {
	mu        sync.Mutex
	cap       int
	items     map[string]*list.Element
	order     *list.List // front = most recently used
	hits      uint64
	misses    uint64
	evictions uint64
}

func newMetaCache(capacity int) *metaCache {
	if capacity <= 0 {
		capacity = 64
	}
	return &metaCache{
		cap:   capacity,
		items: make(map[string]*list.Element),
		order: list.New(),
	}
}

func (c *metaCache) get(key string) (*Asset, bool) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if el, ok := c.items[key]; ok {
		c.order.MoveToFront(el)
		c.hits++
		return el.Value.(*cacheEntry).asset, true
	}
	c.misses++
	return nil, false
}

func (c *metaCache) put(key string, asset *Asset) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if el, ok := c.items[key]; ok {
		c.order.MoveToFront(el)
		el.Value.(*cacheEntry).asset = asset
		return
	}
	el := c.order.PushFront(&cacheEntry{key: key, asset: asset})
	c.items[key] = el
	for len(c.items) > c.cap {
		back := c.order.Back()
		if back == nil {
			break
		}
		c.order.Remove(back)
		delete(c.items, back.Value.(*cacheEntry).key)
		c.evictions++
	}
}
