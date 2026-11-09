// Probe: an uncached parse for the public MediaInfo DTO (stage 4).
//
// The serving load path (loadEntry) does three things: open the Source, parse
// the file, and publish a cache entry with a lease on the held File. Probe
// needs the middle step only. It reuses parseFile (the parse half, which
// already applies fullParseType and fillBitrate) on a File it opens and then
// closes, and never touches the metadata cache: no insert, no eviction, no
// lease, and no load counter. A library scan at ingest therefore cannot evict
// a hot asset (docs/plans/test-plan.md #4).

package httpx

import (
	"context"
	"errors"
	"io"
	"sort"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/mkv"
	"github.com/kownip/vod/internal/source"
)

// docTypeReader is implemented by demuxers whose container has an EBML
// DocType (Matroska). It is optional so media.MetadataReader stays frozen.
type docTypeReader interface {
	DocType() string
}

// metadataDocType returns the demuxer's DocType, or "" when it has none.
func metadataDocType(mr media.MetadataReader) string {
	if d, ok := mr.(docTypeReader); ok {
		return d.DocType()
	}
	return ""
}

// ProbeAsset parses id without going through the serving cache. It opens the
// Source once, parses with fullParseType, fills any missing track bitrates,
// and closes the File before returning. The non-empty version is the held
// File's Version(), i.e. the exact content the DTO describes.
//
// The returned Asset is an ordinary parse result (Tracks in source timescale,
// unfiltered and unrescaled); callers must not serve it or retain it. Errors
// are mapped like a request's, but an ErrChanged never invalidates a cache
// entry: Probe has no entry to retire.
func (e *Engine) ProbeAsset(ctx context.Context, id string) (*Asset, string, error) {
	asset, version, _, err := e.probeAsset(ctx, id, false)
	return asset, version, err
}

// ProbeAssetExtra is ProbeAsset plus the Matroska extras (task B1), read from
// the same open File. The extras are nil for a container without them (MP4,
// WebVTT); for a Matroska or WebM file they are never nil. Nothing here is
// cached or stored: the extras exist for Probe alone.
func (e *Engine) ProbeAssetExtra(ctx context.Context, id string) (*Asset, string, *mkv.Extra, error) {
	return e.probeAsset(ctx, id, true)
}

func (e *Engine) probeAsset(ctx context.Context, id string, withExtra bool) (*Asset, string, *mkv.Extra, error) {
	f, cancel, err := e.openSource(ctx, id)
	if err != nil {
		if errors.Is(err, source.ErrChanged) {
			return nil, "", nil, Unavailable("source changed while reading %q", id)
		}
		return nil, "", nil, NotFound("failed to open %q", id)
	}
	defer func() {
		cancel()
		_ = f.Close()
	}()

	version := f.Version()
	// parseFile reads a 64 KiB identification head and then re-reads ranges
	// that overlap it (the MKV frame window starts inside the head) plus the
	// metadata sections (the Cues index often sits inside the window). The
	// memoising File keeps Probe's total read at or below the file size
	// (test-plan #11) without changing the streaming parse path.
	pf := source.File(&probeContextFile{File: f, ctx: ctx})
	if headLen := min(int64(mp4HeadSize), f.Size()); headLen > 0 {
		head := make([]byte, headLen)
		n, rerr := pf.ReadAt(head, 0)
		if rerr != nil && n == 0 {
			if ctx.Err() != nil {
				return nil, "", nil, ctx.Err()
			}
			if errors.Is(rerr, source.ErrChanged) {
				return nil, "", nil, Unavailable("source changed while reading %q", id)
			}
			return nil, "", nil, NotFound("failed to open %q", id)
		}
		if n > 0 {
			pf = &headCachedFile{File: pf, ranges: []cachedRange{{off: 0, data: head[:n]}}}
		}
	}

	asset, _, err := e.parseOrLoadIndex(ctx, pf, id)
	if ctx.Err() != nil {
		return nil, "", nil, ctx.Err()
	}
	if err != nil {
		if errors.Is(err, source.ErrChanged) {
			// No cache entry to retire; Probe just reports the retryable
			// condition without touching the serving cache.
			return nil, "", nil, Unavailable("source changed while reading %q", id)
		}
		return nil, "", nil, mapDemuxerError(err)
	}
	for i := range asset.Tracks {
		fillBitrate(&asset.Tracks[i])
	}
	var extra *mkv.Extra
	if withExtra && asset.Format == media.FormatIDMKV {
		// ReadExtra never fails: a corrupt section just contributes nothing.
		extra = mkv.ReadExtra(pf, f.Size())
	}
	if ctx.Err() != nil {
		return nil, "", nil, ctx.Err()
	}
	return asset, version, extra, nil
}

// Probe does not retain the source file in the serving cache. Stop its
// sequential reads when the caller cancels; a read already in the operating
// system may still need to return first.
type probeContextFile struct {
	source.File
	ctx context.Context
}

func (f *probeContextFile) ReadAt(p []byte, off int64) (int, error) {
	if err := f.ctx.Err(); err != nil {
		return 0, err
	}
	return f.File.ReadAt(p, off)
}

// ReadAttachment opens the payload of attachment index of id, the position in
// Probe's Extra.Attachments, and reads it straight from the source File. The
// payload is never cached. The caller must close the reader. An unknown id or
// an index out of range is ErrNotFound.
func (e *Engine) ReadAttachment(ctx context.Context, id string, index int) (io.ReadCloser, error) {
	f, cancel, err := e.openSource(ctx, id)
	if err != nil {
		if errors.Is(err, source.ErrChanged) {
			return nil, Unavailable("source changed while reading %q", id)
		}
		return nil, NotFound("failed to open %q", id)
	}
	extra := mkv.ReadExtra(f, f.Size())
	if index < 0 || index >= len(extra.Attachments) {
		cancel()
		_ = f.Close()
		return nil, NotFound("attachment %d of %q", index, id)
	}
	a := extra.Attachments[index]
	return &attachmentReader{
		SectionReader: io.NewSectionReader(f, a.Offset, a.SizeBytes),
		close: func() error {
			cancel()
			return f.Close()
		},
	}, nil
}

// attachmentReader reads one attachment payload and releases the File on Close.
type attachmentReader struct {
	*io.SectionReader
	close func() error
}

func (r *attachmentReader) Close() error { return r.close() }

// maxCachedRead bounds the ranges Probe memoises: the 64 KiB identification
// head and Matroska metadata sections (Info/Tracks/Cues). The frame window is
// deliberately not cached — it is already a single large read.
const maxCachedRead = 1 << 20

// cachedRange is one memoised, non-overlapping byte range.
type cachedRange struct {
	off  int64
	data []byte
}

// headCachedFile serves reads covered by memoised ranges from memory and the
// gaps from the File, so a range read twice by the parse path (the head, then
// the frame window that contains it) crosses the wire once. Probe uses it
// sequentially, so it needs no locking.
type headCachedFile struct {
	source.File
	ranges []cachedRange // sorted by off, non-overlapping
}

// rangeAt returns the memoised range containing pos, if any.
func (f *headCachedFile) rangeAt(pos int64) *cachedRange {
	for i := range f.ranges {
		r := &f.ranges[i]
		if r.off <= pos && pos < r.off+int64(len(r.data)) {
			return r
		}
	}
	return nil
}

// addRange memoises data read at off when it is small enough and does not
// overlap an existing range (kept sorted).
func (f *headCachedFile) addRange(off int64, data []byte) {
	if len(data) == 0 || len(data) > maxCachedRead {
		return
	}
	end := off + int64(len(data))
	for _, r := range f.ranges {
		if off < r.off+int64(len(r.data)) && r.off < end {
			return
		}
	}
	idx := sort.Search(len(f.ranges), func(i int) bool { return f.ranges[i].off >= off })
	f.ranges = append(f.ranges, cachedRange{})
	copy(f.ranges[idx+1:], f.ranges[idx:])
	f.ranges[idx] = cachedRange{off: off, data: append([]byte(nil), data...)}
}

func (f *headCachedFile) ReadAt(p []byte, off int64) (int, error) {
	if len(p) == 0 {
		return 0, nil
	}
	end := off + int64(len(p))
	// Fast path: one cached range covers the whole request.
	if r := f.rangeAt(off); r != nil && end <= r.off+int64(len(r.data)) {
		copy(p, r.data[off-r.off:end-r.off])
		return len(p), nil
	}
	pos := off
	for pos < end {
		if r := f.rangeAt(pos); r != nil {
			take := min(r.off+int64(len(r.data))-pos, end-pos)
			copy(p[pos-off:], r.data[pos-r.off:pos-r.off+take])
			pos += take
			continue
		}
		// Read the gap up to the next cached range (or the request end).
		next := end
		for _, r := range f.ranges {
			if r.off > pos && r.off < next {
				next = r.off
			}
		}
		n, err := f.File.ReadAt(p[pos-off:next-off], pos)
		if n > 0 {
			f.addRange(pos, p[pos-off:pos-off+int64(n)])
		}
		pos += int64(n)
		if err != nil {
			return int(pos - off), err
		}
		if n == 0 {
			return int(pos - off), io.EOF
		}
	}
	return len(p), nil
}
