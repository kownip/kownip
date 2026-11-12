// Index blob: the serialised result of one full MKV parse (stage 4b step 2,
// docs/plans/implementation-plan.md "Stage 4b", backlog B2).
//
// A blob is the whole Asset a cold parse produces, minus the retained source
// bytes and the held File (an MKV asset retains neither). The stage-4b store
// keys it by ID + File.Version, so a warm request can rebuild the exact asset
// and serve byte-identical manifests, segments and Probe output without reading
// a cluster.
//
// Wire shape:
//
//	header (20 bytes, little endian)
//	  magic           [8]byte  "VODIDX\r\n"
//	  format version  uint16   IndexFormatVersion
//	  parser version  uint16   IndexParserVersion
//	  payload length  uint32   compressed payload byte count
//	  payload CRC32   uint32   IEEE CRC of the compressed payload
//	payload: zlib-compressed field stream
//
// Every version, length, checksum, truncation or trailing-byte mismatch is a
// miss (ErrIndexMiss), never a partial asset and never a panic. Frame tables
// are delta-coded: offset is a signed varint delta from the previous frame's
// end, so a contiguous table costs one byte of offset per frame before zlib.
package httpx

import (
	"bytes"
	"compress/zlib"
	"encoding/binary"
	"errors"
	"hash/crc32"
	"io"
	"sort"
	"time"

	"github.com/kownip/vod/internal/media"
	"github.com/kownip/vod/internal/subtitles"
)

// IndexFormatVersion is the blob layout version. Bump it when a field changes
// meaning, is added, or is removed.
//
// 2 (B6 T8): media.Track.ContainerIndex.
const IndexFormatVersion uint16 = 2

// IndexParserVersion identifies the output of the MKV reader (internal/mkv):
// bump it whenever a change there changes what a cold parse produces (a new
// parsed field, a different duration rule, ...), so already-stored blobs for
// the same file version are treated as misses instead of serving stale
// metadata. It is independent of IndexFormatVersion.
//
// 2 (B6 T8): tracks carry ContainerIndex (docs/plans/b6-transcoding.md D7).
// 3: recover missing HEVC parameter sets from Matroska samples.
const IndexParserVersion uint16 = 3

var indexMagic = [8]byte{'V', 'O', 'D', 'I', 'D', 'X', '\r', '\n'}

const indexHeaderSize = 20

// ErrIndexMiss reports a blob that cannot be decoded: bad magic, unknown
// format or parser version, CRC mismatch, truncation, trailing bytes, or a
// malformed field stream. Callers fall back to a cold parse; it is never a
// request error.
var ErrIndexMiss = errors.New("httpx: index blob miss")

// ErrIndexUnsupported reports an asset EncodeIndex cannot serialise. Only MKV
// assets have an index (MP4 reloads its moov cheaply; WebVTT parses whole).
var ErrIndexUnsupported = errors.New("httpx: index blob supports MKV assets only")

// EncodeIndex serialises an MKV Asset. The asset is not modified and its
// frame tables are read, not copied.
func EncodeIndex(asset *Asset) ([]byte, error) {
	if asset == nil || asset.Format != media.FormatIDMKV {
		return nil, ErrIndexUnsupported
	}
	w := &indexWriter{}
	w.str(asset.ID)
	w.varint(asset.FileSize)
	w.u32(uint32(asset.Format))
	w.str(asset.DocType)
	w.bool(asset.Tracks != nil)
	w.uvarint(uint64(len(asset.Tracks)))
	for i := range asset.Tracks {
		w.track(&asset.Tracks[i])
	}
	w.u64(asset.DurationMillis)
	w.time(asset.ModTime)
	w.docs(asset.SubDocs)

	var comp bytes.Buffer
	zw := zlib.NewWriter(&comp)
	if _, err := zw.Write(w.buf); err != nil {
		return nil, err
	}
	if err := zw.Close(); err != nil {
		return nil, err
	}

	out := make([]byte, indexHeaderSize+comp.Len())
	copy(out[:8], indexMagic[:])
	binary.LittleEndian.PutUint16(out[8:], IndexFormatVersion)
	binary.LittleEndian.PutUint16(out[10:], IndexParserVersion)
	binary.LittleEndian.PutUint32(out[12:], uint32(comp.Len()))
	binary.LittleEndian.PutUint32(out[16:], crc32.ChecksumIEEE(comp.Bytes()))
	copy(out[indexHeaderSize:], comp.Bytes())
	return out, nil
}

// DecodeIndex rebuilds the Asset EncodeIndex encoded. Any defect yields
// ErrIndexMiss and a nil asset.
func DecodeIndex(blob []byte) (*Asset, error) {
	if len(blob) < indexHeaderSize {
		return nil, ErrIndexMiss
	}
	if !bytes.Equal(blob[:8], indexMagic[:]) {
		return nil, ErrIndexMiss
	}
	if binary.LittleEndian.Uint16(blob[8:]) != IndexFormatVersion {
		return nil, ErrIndexMiss
	}
	if binary.LittleEndian.Uint16(blob[10:]) != IndexParserVersion {
		return nil, ErrIndexMiss
	}
	if int64(binary.LittleEndian.Uint32(blob[12:])) != int64(len(blob)-indexHeaderSize) {
		// Covers both truncation and trailing junk: the payload length must
		// account for every byte after the header.
		return nil, ErrIndexMiss
	}
	payload := blob[indexHeaderSize:]
	if crc32.ChecksumIEEE(payload) != binary.LittleEndian.Uint32(blob[16:]) {
		return nil, ErrIndexMiss
	}

	zr, err := zlib.NewReader(bytes.NewReader(payload))
	if err != nil {
		return nil, ErrIndexMiss
	}
	raw, err := io.ReadAll(zr)
	if err != nil {
		_ = zr.Close()
		return nil, ErrIndexMiss
	}
	if err := zr.Close(); err != nil {
		return nil, ErrIndexMiss
	}

	r := &indexReader{buf: raw}
	asset, err := r.asset()
	if err != nil || r.off != len(raw) {
		// A well-formed blob consumes its payload exactly; a leftover byte
		// means the stream was not produced by this version.
		return nil, ErrIndexMiss
	}
	return asset, nil
}

// indexWriter appends the field stream. Every integer is little-endian and
// varint-coded unless a fixed width is needed for the checksum-free scalar
// fields (fixed widths keep the stream simple to audit; zlib removes the
// redundancy).
type indexWriter struct{ buf []byte }

func (w *indexWriter) uvarint(v uint64) { w.buf = binary.AppendUvarint(w.buf, v) }
func (w *indexWriter) varint(v int64)   { w.buf = binary.AppendVarint(w.buf, v) }

func (w *indexWriter) u8(v uint8) { w.buf = append(w.buf, v) }
func (w *indexWriter) bool(v bool) {
	if v {
		w.buf = append(w.buf, 1)
	} else {
		w.buf = append(w.buf, 0)
	}
}

func (w *indexWriter) u16(v uint16) { w.buf = binary.LittleEndian.AppendUint16(w.buf, v) }
func (w *indexWriter) u32(v uint32) { w.buf = binary.LittleEndian.AppendUint32(w.buf, v) }
func (w *indexWriter) u64(v uint64) { w.buf = binary.LittleEndian.AppendUint64(w.buf, v) }

func (w *indexWriter) bytes(b []byte) {
	w.uvarint(uint64(len(b)))
	w.buf = append(w.buf, b...)
}

// optBytes preserves nil vs empty: a parsed asset can carry either, and
// reflect.DeepEqual (the round-trip contract) distinguishes them.
func (w *indexWriter) optBytes(b []byte) {
	if b == nil {
		w.bool(false)
		return
	}
	w.bool(true)
	w.bytes(b)
}

func (w *indexWriter) str(s string) {
	w.uvarint(uint64(len(s)))
	w.buf = append(w.buf, s...)
}

// time stores Unix nanoseconds. A zero time keeps its zero value; a real
// ModTime decodes through time.Unix, which uses time.Local like
// os.FileInfo.ModTime does, so a DirSource round trip is DeepEqual.
func (w *indexWriter) time(t time.Time) {
	if t.IsZero() {
		w.bool(false)
		return
	}
	w.bool(true)
	w.varint(t.UnixNano())
}

func (w *indexWriter) mediaInfo(m *media.MediaInfo) {
	w.u32(uint32(m.MediaType))
	w.u32(m.Format)
	w.u32(m.TrackID)
	w.u32(m.Timescale)
	w.u32(m.FramesTimescale)
	w.u64(m.FullDuration)
	w.u64(m.Duration)
	w.u32(m.DurationMillis)
	w.u32(m.Bitrate)
	w.u32(m.AvgBitrate)
	w.u32(m.MinFrameDuration)
	w.u32(uint32(m.CodecID))
	w.str(m.CodecName)
	w.optBytes(m.ExtraData)
	w.varint(m.EmptyDuration)
	w.varint(m.StartTime)
	w.u64(m.CodecDelay)

	w.u32(uint32(m.Tags.Language))
	w.str(m.Tags.LangStr)
	w.str(m.Tags.Label)
	w.bool(m.Tags.IsDefault)
	w.str(m.Tags.Title)

	if m.Video == nil {
		w.bool(false)
	} else {
		w.bool(true)
		v := m.Video
		w.u16(v.Width)
		w.u16(v.Height)
		w.u32(v.NALPacketSizeLength)
		w.u32(v.InitialPTSDelay)
		w.u32(v.KeyFrameBitrate)
		w.u8(v.TransferChr)
		w.u8(v.DoviProfile)
		w.u8(v.DoviLevel)
		w.u8(v.ColourTransfer)
	}
	if m.Audio == nil {
		w.bool(false)
	} else {
		w.bool(true)
		a := m.Audio
		w.u8(a.ObjectTypeID)
		w.u16(a.Channels)
		w.u64(a.ChannelLayout)
		w.u16(a.BitsPerSample)
		w.u16(a.PacketSize)
		w.u32(a.SampleRate)
	}
}

func (w *indexWriter) track(t *media.Track) {
	w.mediaInfo(&t.MediaInfo)
	w.str(t.URI)
	w.u32(t.Index)
	w.u32(uint32(t.ContainerIndex))
	w.bool(t.Forced)

	w.bool(t.Frames != nil)
	w.uvarint(uint64(len(t.Frames)))
	prevEnd := int64(0)
	for i := range t.Frames {
		f := &t.Frames[i]
		w.varint(int64(f.Offset) - prevEnd)
		w.uvarint(uint64(f.Size))
		w.uvarint(uint64(f.Duration))
		w.uvarint(uint64(f.PTSDelay))
		w.bool(f.KeyFrame != 0)
		prevEnd = int64(f.Offset) + int64(f.Size)
	}

	w.u32(t.FrameCount)
	w.u32(t.KeyFrameCount)
	w.u64(t.TotalFramesSize)
	w.u64(t.TotalFramesDuration)
	w.u32(t.FirstFrameIndex)
	w.u64(t.FirstFrameTimeOffset)
	w.varint(t.ClipStartTime)
	w.varint(t.OriginalClipTime)
	w.varint(int64(t.ClipFromFrameOffset))
	w.u32(t.ClipTo)
	w.optBytes(t.RawStsd)

	// Task B1a: the per-block subtitle table (empty for A/V tracks).
	w.bool(t.SubtitleTruncated)
	w.bool(t.SubtitleBlocks != nil)
	w.uvarint(uint64(len(t.SubtitleBlocks)))
	blockEnd := int64(0)
	for i := range t.SubtitleBlocks {
		b := &t.SubtitleBlocks[i]
		w.varint(int64(b.Offset) - blockEnd)
		w.uvarint(uint64(b.Size))
		w.uvarint(uint64(b.StartMS))
		w.uvarint(uint64(b.DurationMS))
		blockEnd = int64(b.Offset) + int64(b.Size)
	}
}

// docs writes the converted subtitle documents, keyed by track index in
// ascending order so the blob is deterministic.
func (w *indexWriter) docs(docs map[int]*subtitles.Doc) {
	w.uvarint(uint64(len(docs)))
	if len(docs) == 0 {
		return
	}
	keys := make([]int, 0, len(docs))
	for k := range docs {
		keys = append(keys, k)
	}
	sort.Ints(keys)
	for _, k := range keys {
		w.varint(int64(k))
		w.doc(docs[k])
	}
}

func (w *indexWriter) doc(d *subtitles.Doc) {
	w.str(d.Header)
	w.uvarint(d.DurationMs)
	w.uvarint(uint64(len(d.Cues)))
	for i := range d.Cues {
		c := &d.Cues[i]
		w.str(c.ID)
		w.varint(c.StartMs)
		w.varint(c.EndMs)
		w.str(c.Tail)
	}
}

// indexReader consumes the field stream. Every read is bounds-checked and
// returns indexTruncated; DecodeIndex maps any error to ErrIndexMiss.
type indexReader struct {
	buf []byte
	off int
}

var indexTruncated = errors.New("index: truncated")

func (r *indexReader) remaining() int { return len(r.buf) - r.off }

func (r *indexReader) u8() (uint8, error) {
	if r.off >= len(r.buf) {
		return 0, indexTruncated
	}
	v := r.buf[r.off]
	r.off++
	return v, nil
}

func (r *indexReader) bool() (bool, error) {
	v, err := r.u8()
	return v != 0, err
}

func (r *indexReader) u16() (uint16, error) {
	if r.remaining() < 2 {
		return 0, indexTruncated
	}
	v := binary.LittleEndian.Uint16(r.buf[r.off:])
	r.off += 2
	return v, nil
}

func (r *indexReader) u32() (uint32, error) {
	if r.remaining() < 4 {
		return 0, indexTruncated
	}
	v := binary.LittleEndian.Uint32(r.buf[r.off:])
	r.off += 4
	return v, nil
}

func (r *indexReader) u64() (uint64, error) {
	if r.remaining() < 8 {
		return 0, indexTruncated
	}
	v := binary.LittleEndian.Uint64(r.buf[r.off:])
	r.off += 8
	return v, nil
}

func (r *indexReader) uvarint() (uint64, error) {
	v, n := binary.Uvarint(r.buf[r.off:])
	if n <= 0 {
		return 0, indexTruncated
	}
	r.off += n
	return v, nil
}

func (r *indexReader) varint() (int64, error) {
	v, n := binary.Varint(r.buf[r.off:])
	if n <= 0 {
		return 0, indexTruncated
	}
	r.off += n
	return v, nil
}

// bytes returns a subslice of the decompressed payload, which the decoded
// asset owns for its lifetime.
func (r *indexReader) bytes() ([]byte, error) {
	n, err := r.uvarint()
	if err != nil {
		return nil, err
	}
	if n > uint64(r.remaining()) {
		return nil, indexTruncated
	}
	b := r.buf[r.off : r.off+int(n)]
	r.off += int(n)
	return b, nil
}

// optBytes mirrors indexWriter.optBytes and preserves nil vs empty.
func (r *indexReader) optBytes() ([]byte, error) {
	present, err := r.bool()
	if err != nil {
		return nil, err
	}
	if !present {
		return nil, nil
	}
	return r.bytes()
}

func (r *indexReader) str() (string, error) {
	b, err := r.bytes()
	if err != nil {
		return "", err
	}
	return string(b), nil
}

func (r *indexReader) time() (time.Time, error) {
	present, err := r.bool()
	if err != nil {
		return time.Time{}, err
	}
	if !present {
		return time.Time{}, nil
	}
	n, err := r.varint()
	if err != nil {
		return time.Time{}, err
	}
	return time.Unix(0, n), nil
}

func (r *indexReader) asset() (*Asset, error) {
	a := &Asset{}
	var err error
	if a.ID, err = r.str(); err != nil {
		return nil, err
	}
	if a.FileSize, err = r.varint(); err != nil {
		return nil, err
	}
	format, err := r.u32()
	if err != nil {
		return nil, err
	}
	a.Format = media.FormatID(format)
	if a.DocType, err = r.str(); err != nil {
		return nil, err
	}
	tracksPresent, err := r.bool()
	if err != nil {
		return nil, err
	}
	n, err := r.uvarint()
	if err != nil {
		return nil, err
	}
	if n > uint64(r.remaining()) {
		return nil, indexTruncated
	}
	if tracksPresent {
		a.Tracks = make([]media.Track, n)
	}
	for i := range a.Tracks {
		if err := r.track(&a.Tracks[i]); err != nil {
			return nil, err
		}
	}
	if a.DurationMillis, err = r.u64(); err != nil {
		return nil, err
	}
	if a.ModTime, err = r.time(); err != nil {
		return nil, err
	}
	if a.SubDocs, err = r.docs(); err != nil {
		return nil, err
	}
	if a.Format != media.FormatIDMKV {
		return nil, ErrIndexMiss
	}
	return a, nil
}

func (r *indexReader) mediaInfo(m *media.MediaInfo) error {
	var err error
	var u32 uint32
	readU32 := func(dst *uint32) error {
		v, err := r.u32()
		if err != nil {
			return err
		}
		*dst = v
		return nil
	}
	if err = readU32(&u32); err != nil {
		return err
	}
	m.MediaType = media.MediaType(u32)
	if err = readU32(&m.Format); err != nil {
		return err
	}
	if err = readU32(&m.TrackID); err != nil {
		return err
	}
	if err = readU32(&m.Timescale); err != nil {
		return err
	}
	if err = readU32(&m.FramesTimescale); err != nil {
		return err
	}
	if m.FullDuration, err = r.u64(); err != nil {
		return err
	}
	if m.Duration, err = r.u64(); err != nil {
		return err
	}
	if err = readU32(&m.DurationMillis); err != nil {
		return err
	}
	if err = readU32(&m.Bitrate); err != nil {
		return err
	}
	if err = readU32(&m.AvgBitrate); err != nil {
		return err
	}
	if err = readU32(&m.MinFrameDuration); err != nil {
		return err
	}
	if err = readU32(&u32); err != nil {
		return err
	}
	m.CodecID = media.CodecID(u32)
	if m.CodecName, err = r.str(); err != nil {
		return err
	}
	if m.ExtraData, err = r.optBytes(); err != nil {
		return err
	}
	if m.EmptyDuration, err = r.varint(); err != nil {
		return err
	}
	if m.StartTime, err = r.varint(); err != nil {
		return err
	}
	if m.CodecDelay, err = r.u64(); err != nil {
		return err
	}

	var lang uint32
	if err = readU32(&lang); err != nil {
		return err
	}
	m.Tags.Language = media.LanguageID(lang)
	if m.Tags.LangStr, err = r.str(); err != nil {
		return err
	}
	if m.Tags.Label, err = r.str(); err != nil {
		return err
	}
	if m.Tags.IsDefault, err = r.bool(); err != nil {
		return err
	}
	if m.Tags.Title, err = r.str(); err != nil {
		return err
	}

	hasVideo, err := r.bool()
	if err != nil {
		return err
	}
	if hasVideo {
		v := &media.VideoInfo{}
		if v.Width, err = r.u16(); err != nil {
			return err
		}
		if v.Height, err = r.u16(); err != nil {
			return err
		}
		if v.NALPacketSizeLength, err = r.u32(); err != nil {
			return err
		}
		if v.InitialPTSDelay, err = r.u32(); err != nil {
			return err
		}
		if v.KeyFrameBitrate, err = r.u32(); err != nil {
			return err
		}
		if v.TransferChr, err = r.u8(); err != nil {
			return err
		}
		if v.DoviProfile, err = r.u8(); err != nil {
			return err
		}
		if v.DoviLevel, err = r.u8(); err != nil {
			return err
		}
		if v.ColourTransfer, err = r.u8(); err != nil {
			return err
		}
		m.Video = v
	}

	hasAudio, err := r.bool()
	if err != nil {
		return err
	}
	if hasAudio {
		a := &media.AudioInfo{}
		if a.ObjectTypeID, err = r.u8(); err != nil {
			return err
		}
		if a.Channels, err = r.u16(); err != nil {
			return err
		}
		if a.ChannelLayout, err = r.u64(); err != nil {
			return err
		}
		if a.BitsPerSample, err = r.u16(); err != nil {
			return err
		}
		if a.PacketSize, err = r.u16(); err != nil {
			return err
		}
		if a.SampleRate, err = r.u32(); err != nil {
			return err
		}
		m.Audio = a
	}
	return nil
}

func (r *indexReader) track(t *media.Track) error {
	var err error
	if err := r.mediaInfo(&t.MediaInfo); err != nil {
		return err
	}
	if t.URI, err = r.str(); err != nil {
		return err
	}
	if t.Index, err = r.u32(); err != nil {
		return err
	}
	containerIndex, err := r.u32()
	if err != nil {
		return err
	}
	t.ContainerIndex = int(containerIndex)
	if t.Forced, err = r.bool(); err != nil {
		return err
	}

	framesPresent, err := r.bool()
	if err != nil {
		return err
	}
	n, err := r.uvarint()
	if err != nil {
		return err
	}
	if !framesPresent && n != 0 {
		return indexTruncated
	}
	// Each frame costs at least five bytes (four one-byte varints plus the
	// key flag), which bounds the allocation a corrupt count can request.
	if n > uint64(r.remaining()/5) {
		return indexTruncated
	}
	if framesPresent {
		t.Frames = make([]media.Frame, n)
	}
	prevEnd := int64(0)
	for i := range t.Frames {
		f := &t.Frames[i]
		delta, err := r.varint()
		if err != nil {
			return err
		}
		off := prevEnd + delta
		if off < 0 {
			return indexTruncated
		}
		f.Offset = uint64(off)
		size, err := r.uvarint()
		if err != nil {
			return err
		}
		f.Size = uint32(size)
		dur, err := r.uvarint()
		if err != nil {
			return err
		}
		f.Duration = uint32(dur)
		delay, err := r.uvarint()
		if err != nil {
			return err
		}
		f.PTSDelay = uint32(delay)
		key, err := r.bool()
		if err != nil {
			return err
		}
		if key {
			f.KeyFrame = 1
		}
		prevEnd = off + int64(f.Size)
	}

	if t.FrameCount, err = r.u32(); err != nil {
		return err
	}
	if t.KeyFrameCount, err = r.u32(); err != nil {
		return err
	}
	if t.TotalFramesSize, err = r.u64(); err != nil {
		return err
	}
	if t.TotalFramesDuration, err = r.u64(); err != nil {
		return err
	}
	if t.FirstFrameIndex, err = r.u32(); err != nil {
		return err
	}
	if t.FirstFrameTimeOffset, err = r.u64(); err != nil {
		return err
	}
	if t.ClipStartTime, err = r.varint(); err != nil {
		return err
	}
	if t.OriginalClipTime, err = r.varint(); err != nil {
		return err
	}
	clipFrom, err := r.varint()
	if err != nil {
		return err
	}
	t.ClipFromFrameOffset = int32(clipFrom)
	if t.ClipTo, err = r.u32(); err != nil {
		return err
	}
	if t.RawStsd, err = r.optBytes(); err != nil {
		return err
	}
	if t.SubtitleTruncated, err = r.bool(); err != nil {
		return err
	}
	blocksPresent, err := r.bool()
	if err != nil {
		return err
	}
	blockCount, err := r.uvarint()
	if err != nil {
		return err
	}
	if !blocksPresent && blockCount != 0 {
		return indexTruncated
	}
	// Every block costs at least four bytes (three one-byte varints plus the
	// size), which bounds a corrupt count.
	if blockCount > uint64(r.remaining()/4) {
		return indexTruncated
	}
	if blocksPresent {
		t.SubtitleBlocks = make([]media.SubtitleBlock, blockCount)
	}
	blockEnd := int64(0)
	for i := range t.SubtitleBlocks {
		b := &t.SubtitleBlocks[i]
		blockDelta, err := r.varint()
		if err != nil {
			return err
		}
		off := blockEnd + blockDelta
		if off < 0 {
			return indexTruncated
		}
		b.Offset = uint64(off)
		size, err := r.uvarint()
		if err != nil {
			return err
		}
		b.Size = uint32(size)
		start, err := r.uvarint()
		if err != nil {
			return err
		}
		b.StartMS = uint32(start)
		dur, err := r.uvarint()
		if err != nil {
			return err
		}
		b.DurationMS = uint32(dur)
		blockEnd = off + int64(b.Size)
	}
	return nil
}

// docs reads the converted subtitle documents written by indexWriter.docs.
func (r *indexReader) docs() (map[int]*subtitles.Doc, error) {
	n, err := r.uvarint()
	if err != nil {
		return nil, err
	}
	if n == 0 {
		return nil, nil
	}
	if n > uint64(r.remaining()/2) {
		return nil, indexTruncated
	}
	docs := make(map[int]*subtitles.Doc, n)
	for i := uint64(0); i < n; i++ {
		key, err := r.varint()
		if err != nil {
			return nil, err
		}
		doc, err := r.doc()
		if err != nil {
			return nil, err
		}
		docs[int(key)] = doc
	}
	return docs, nil
}

func (r *indexReader) doc() (*subtitles.Doc, error) {
	header, err := r.str()
	if err != nil {
		return nil, err
	}
	duration, err := r.uvarint()
	if err != nil {
		return nil, err
	}
	n, err := r.uvarint()
	if err != nil {
		return nil, err
	}
	// Each cue costs at least four bytes (three one-byte varints and the
	// tail length), bounding a corrupt count.
	if n > uint64(r.remaining()/4) {
		return nil, indexTruncated
	}
	doc := &subtitles.Doc{Header: header, DurationMs: duration, Cues: make([]subtitles.Cue, n)}
	for i := range doc.Cues {
		c := &doc.Cues[i]
		if c.ID, err = r.str(); err != nil {
			return nil, err
		}
		if c.StartMs, err = r.varint(); err != nil {
			return nil, err
		}
		if c.EndMs, err = r.varint(); err != nil {
			return nil, err
		}
		if c.Tail, err = r.str(); err != nil {
			return nil, err
		}
	}
	return doc, nil
}
