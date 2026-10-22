// Metadata cache: an LRU keyed on the Source ID, holding one parsed asset AND
// the source.File it was parsed from.
//
// Stage 3 (cache correctness) retired the D5 opt-in. Validation is always on
// and version-based: an entry older than Engine.revalidate is re-checked with
// one Source.Open and a File.Version comparison. Sample reads go through the
// SAME held File, so an atomic replacement (a new inode) can never mix old
// metadata with new bytes; the old handle stays readable until its last lease
// is released and is then closed.
//
// The reference's md5(host + mapped_uri) derivation still exists in fileKey for
// the router test that pins it (ngx_http_vod_module.c:3972-3982).
package httpx

import (
	"container/list"
	"context"
	"crypto/md5"
	"encoding/hex"
	"sync"
	"time"
	"unsafe"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/source"
	"github.com/kownip/vod/internal/subtitles"
)

// fileKey ports the file_key computation (ngx_http_vod_module.c:3972-3982):
// md5(host + mapped_uri). mapped_uri here is the sanitised absolute
// filesystem path (local mode); the Host header is hashed in front exactly
// like the reference. The engine keys its cache by the Source ID directly
// (LoadAsset); this helper and TestFileKeyIncludesHost remain as the pinned
// reference derivation.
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
// C1 stage 2), so sample bytes are pulled on demand through the entry's held
// File with one span ReadAt per segment. MP4 retains only the moov part (it
// backs the parsed tables and the stss presence check); MKV retains only the
// frame tables. See docs/backlog.md C1.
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
	// ID is the Source ID this asset was opened with (also the cache key).
	ID string
	// FileSize is the source file's size at parse time, from the held File.
	FileSize int64
	// Format is the demuxer that identified the file (FORMAT_ID_*).
	Format media.FormatID
	// DocType is the EBML DocType for Matroska sources ("matroska" or
	// "webm"), empty for every other format. Probe uses it to report "webm"
	// instead of collapsing both Matroska flavours to "matroska".
	DocType string
	// Tracks are the full-file frame tables in source timescale, in demuxer
	// order, before request filtering and timescale normalisation.
	Tracks []media.Track
	// DurationMillis is the asset duration (max over A/V tracks), the
	// "longest track wins" summary (mp4_parser.c:2980-2985).
	DurationMillis uint64
	// ModTime is the source file's mtime at parse time. It is NOT emitted
	// (the reference sends no Last-Modified and ignores If-Modified-Since).
	// It is also not consulted directly: the cache validator compares
	// File.Version (which for DirSource derives from size, mtime and inode).
	// Retained for operator logging only.
	ModTime time.Time
	// Subtitle is the parsed side file for WebVTT assets (nil for media).
	// The cue table lives here rather than in Track.Frames: cue bodies are
	// rendered from the Doc by the subtitle builders, while Frames stays
	// empty (port of subtitle_parse, which never fills a frame table —
	// cues become frames only per request range in webvtt_parse_frames).
	Subtitle *subtitles.Doc
	// SubDocs holds the converted WebVTT document of every text subtitle
	// track embedded in an MKV, keyed by the track's index in Tracks (task
	// B1a). It is built once per cold parse and carried by the index blob, so
	// a warm start needs no cue extraction. Nil when the file has none. An
	// image-based subtitle track never gets a Doc, and neither does a text
	// track whose extraction hit a cap or a read error (it stays listed for
	// Probe but is unservable).
	SubDocs map[int]*subtitles.Doc
	// Bitrates/CodecNames are filled per track below; CodecName is computed
	// at serve time from ExtraData (media_format_finalize_track).

	// file is the source handle this asset was parsed from. Segment sample
	// reads go through THIS handle rather than a fresh Source.Open, so the
	// bytes always belong to the metadata: an atomic replacement leaves the
	// old inode readable through the held handle, and hybrids are impossible
	// by construction (stage 3). Nil for legacy whole-file assets built
	// directly by tests, where Data is the source.
	file source.File
}

// subtitleCueBytes is the estimated fixed cost of one subtitle cue: the Cue
// struct, its ID, and its share of the cue slice. It is a rough constant, not a
// measurement (see memBytes).
const subtitleCueBytes = 64

// memBytes estimates the heap cost of one cached asset for the byte cap: the
// retained source bytes (Data, FrameWindow, Moov), the frame tables, the codec
// extra data, and the subtitle documents (a fixed cost per cue plus its tail
// text). It is an estimate, not an accounting: slice and map headers, the
// held File and allocator rounding are not counted.
func (a *Asset) memBytes() int64 {
	n := int64(len(a.Data) + len(a.FrameWindow) + len(a.Moov))
	frameSize := int64(unsafe.Sizeof(media.Frame{}))
	for i := range a.Tracks {
		t := &a.Tracks[i]
		n += int64(len(t.Frames))*frameSize + int64(len(t.MediaInfo.ExtraData))
	}
	n += docBytes(a.Subtitle)
	for _, doc := range a.SubDocs {
		n += docBytes(doc)
	}
	return n
}

// docBytes estimates one subtitle document (see memBytes).
func docBytes(doc *subtitles.Doc) int64 {
	if doc == nil {
		return 0
	}
	n := int64(len(doc.Header)) + int64(len(doc.Cues))*subtitleCueBytes
	for i := range doc.Cues {
		n += int64(len(doc.Cues[i].Tail))
	}
	return n
}

// cacheEntry is one LRU row: the parsed asset plus the handle it was parsed
// from and the lifecycle state that decides when that handle may close.
//
// All fields except asset (immutable once published) are guarded by metaCache.mu.
type cacheEntry struct {
	key       string
	asset     *Asset
	file      source.File
	size      int64     // asset.memBytes() at insert; counted in metaCache.curBytes
	version   string    // File.Version() of the held handle
	checkedAt time.Time // when the version was last confirmed (or parsed)
	leases    int       // outstanding LoadAsset leases
	retired   bool      // removed from the cache; close when leases reach 0
	closed    bool      // the File has been closed
	// cancel cancels the context the File was opened with. The context is
	// detached from the opening request (see Engine.openSource) because the
	// File outlives that request; closing the entry cancels it.
	cancel context.CancelFunc
}

// stale reports whether the entry must be re-checked before it is served.
// A negative interval means every request (tests that need to observe a swap
// immediately); otherwise the entry is trusted for interval after checkedAt.
func (ent *cacheEntry) stale(interval time.Duration, now time.Time) bool {
	if interval < 0 {
		return true
	}
	return now.Sub(ent.checkedAt) >= interval
}

// metaCache is a mutex-guarded LRU of parsed assets. Capacity is in entries
// (the reference sizes its cache in bytes: vod_metadata_cache 256m; entries
// is the honest v1 equivalent for whole-file assets — documented). B3 adds an
// optional byte cap on top: maxBytes 0 means unlimited, the default.
//
// curBytes is the sum of size over the live entries (items), not the retired
// ones still held open by leases: it bounds what the cache itself keeps.
//
// The same mutex also owns the lease count and the closed flag, so acquiring a
// lease and checking Close() are atomic: Close cannot return while a new
// lease is being taken.
type metaCache struct {
	mu        sync.Mutex
	cap       int
	maxBytes  int64 // 0 = no byte cap
	curBytes  int64 // estimated bytes of the live entries
	items     map[string]*list.Element
	order     *list.List // front = most recently used
	hits      uint64
	misses    uint64
	evictions uint64

	closed bool
	leases int        // outstanding leases across every entry, retired included
	cond   *sync.Cond // signalled when leases reaches zero
	// pending holds retired entries whose File is still open because a lease
	// is outstanding. release closes them as the last lease drops; a Close
	// timeout force-closes whatever remains.
	pending map[*cacheEntry]struct{}
}

func newMetaCache(capacity int) *metaCache {
	if capacity <= 0 {
		capacity = 64
	}
	c := &metaCache{
		cap:     capacity,
		items:   make(map[string]*list.Element),
		order:   list.New(),
		pending: make(map[*cacheEntry]struct{}),
	}
	c.cond = sync.NewCond(&c.mu)
	return c
}

func (c *metaCache) isClosed() bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.closed
}

// lookup returns the live entry for key (moving it to the front) without
// taking a lease. It is used by the single-flight leader to decide between a
// cold parse and a version re-check.
func (c *metaCache) lookup(key string) (*cacheEntry, bool) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if el, ok := c.items[key]; ok {
		c.order.MoveToFront(el)
		return el.Value.(*cacheEntry), true
	}
	return nil, false
}

// acquireFresh takes a lease on a cached entry only when it is not stale.
func (c *metaCache) acquireFresh(key string, interval time.Duration, now time.Time) (*cacheEntry, bool) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.closed {
		return nil, false
	}
	el, ok := c.items[key]
	if !ok {
		c.misses++
		return nil, false
	}
	ent := el.Value.(*cacheEntry)
	c.order.MoveToFront(el)
	if ent.stale(interval, now) {
		c.misses++
		return nil, false
	}
	ent.leases++
	c.leases++
	c.hits++
	return ent, true
}

// acquire takes a lease on a specific entry, unless it was retired (by
// eviction, Invalidate or replacement) or the cache is closed.
func (c *metaCache) acquire(ent *cacheEntry) bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.closed || ent.retired {
		return false
	}
	ent.leases++
	c.leases++
	return true
}

// release drops one lease; a retired entry's File closes with its last lease,
// never under a reader.
func (c *metaCache) release(ent *cacheEntry) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if ent.leases == 0 {
		return // defensive: release is idempotent at this layer
	}
	ent.leases--
	c.leases--
	if ent.retired && ent.leases == 0 {
		c.closeLocked(ent)
	}
	if c.leases == 0 {
		c.cond.Broadcast()
	}
}

// markChecked records a successful revalidation of ent. A retired or closed
// entry is left alone: the caller's lease acquire will fail and retry.
func (c *metaCache) markChecked(ent *cacheEntry, now time.Time) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.closed || ent.retired {
		return
	}
	ent.checkedAt = now
}

// insert publishes a freshly parsed entry, retiring any previous entry for the
// same key and evicting the LRU tail while the cache is over its entry cap or
// its byte cap. The entry just inserted is never evicted, so a single asset
// larger than maxBytes is still cached and served. It reports false (after
// closing the handle) when the cache is closed.
func (c *metaCache) insert(ent *cacheEntry) bool {
	ent.size = ent.asset.memBytes() // outside the lock: walks the cue tables
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.closed {
		c.closeLocked(ent)
		return false
	}
	if el, ok := c.items[ent.key]; ok {
		c.dropLocked(el)
	}
	c.items[ent.key] = c.order.PushFront(ent)
	c.curBytes += ent.size
	for c.overLocked() {
		back := c.order.Back()
		if back == nil || back.Value.(*cacheEntry) == ent {
			break
		}
		c.dropLocked(back)
		c.evictions++
	}
	return true
}

// overLocked reports whether the live cache exceeds its entry cap or, when a
// byte cap is set, its byte cap.
func (c *metaCache) overLocked() bool {
	return len(c.items) > c.cap || (c.maxBytes > 0 && c.curBytes > c.maxBytes)
}

// dropLocked removes el from the live cache, deducts its bytes and retires
// its entry (closing the File now unless a lease still holds it).
func (c *metaCache) dropLocked(el *list.Element) {
	ent := el.Value.(*cacheEntry)
	c.order.Remove(el)
	delete(c.items, ent.key)
	c.curBytes -= ent.size
	c.retireLocked(ent)
}

// invalidate retires key's entry. In-flight readers keep their handle.
func (c *metaCache) invalidate(key string) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if el, ok := c.items[key]; ok {
		c.dropLocked(el)
	}
}

// closeAll refuses new leases, retires every entry and waits for readers to
// release their leases.
func (c *metaCache) closeAll() {
	c.closeAllUntil(time.Time{})
}

// closeAllUntil is closeAll with a deadline: a zero deadline waits forever,
// otherwise it reports true when the deadline passed with leases outstanding
// and force-closed their Files.
func (c *metaCache) closeAllUntil(deadline time.Time) (timedOut bool) {
	c.mu.Lock()
	c.closed = true
	ents := make([]*cacheEntry, 0, len(c.items))
	for _, el := range c.items {
		ents = append(ents, el.Value.(*cacheEntry))
	}
	c.items = make(map[string]*list.Element)
	c.order.Init()
	c.curBytes = 0
	for _, ent := range ents {
		c.retireLocked(ent)
	}
	if c.leases == 0 {
		c.mu.Unlock()
		return false
	}
	if deadline.IsZero() {
		for c.leases > 0 {
			c.cond.Wait()
		}
		c.mu.Unlock()
		return false
	}

	timer := time.NewTimer(time.Until(deadline))
	defer timer.Stop()
	done := make(chan struct{})
	go func() {
		select {
		case <-timer.C:
			c.mu.Lock()
			timedOut = true
			for ent := range c.pending {
				c.closeLocked(ent)
			}
			c.cond.Broadcast()
			c.mu.Unlock()
		case <-done:
		}
	}()
	for c.leases > 0 && !timedOut {
		c.cond.Wait()
	}
	close(done)
	c.mu.Unlock()
	return timedOut
}

func (c *metaCache) retireLocked(ent *cacheEntry) {
	ent.retired = true
	if ent.leases == 0 {
		c.closeLocked(ent)
		return
	}
	c.pending[ent] = struct{}{}
}

func (c *metaCache) closeLocked(ent *cacheEntry) {
	delete(c.pending, ent)
	if ent.closed {
		return
	}
	ent.closed = true
	if ent.cancel != nil {
		ent.cancel()
	}
	if ent.file != nil {
		_ = ent.file.Close()
	}
}
