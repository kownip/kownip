package mkv

import (
	"encoding/binary"
	"errors"
	"fmt"

	"github.com/kownip/vod/internal/ebml"
	"github.com/kownip/vod/internal/media"
)

// Section indexes ports the SECTION_* enum (vod/mkv/mkv_format.c:207-215).
// SECTION_LAYOUT is virtual: it carries the base layout, not file bytes.
const (
	SectionInfo = iota
	SectionTracks
	SectionCues
	SectionLayout
	SectionCount

	sectionFileCount = SectionLayout // sections read from the file
)

// fileLayout ports mkv_file_layout_t (vod/mkv/mkv_format.c:242-246): the
// Segment base plus the SeekHead positions in file order.
type fileLayout struct {
	positionReference uint64 // file offset of the Segment payload
	segmentSize       uint64
	positions         []sectionPos // sorted by pos (mkv_format.c:551-555)
}

type sectionPos struct {
	id      uint32
	index   int    // SectionInfo/Tracks/Cues
	pos     uint64 // Segment-relative until resolved, then absolute
	present bool   // a SeekEntry named this section
}

// GetFileLayout is the whole-buffer form of GetFileLayoutSize: an unknown
// Segment size runs to the end of the supplied bytes.
func GetFileLayout(buf []byte) (*fileLayout, error) {
	return GetFileLayoutSize(buf, uint64(len(buf)))
}

// GetFileLayoutSize ports mkv_get_file_layout (vod/mkv/mkv_format.c:472-558):
// EBML header, Segment id + size, then the SeekHead entries for
// Info/Tracks/Cues, resolved against the Segment payload offset and sorted
// into file order.
//
// Deviation (backlog G6): an unknown (all-ones) Segment size is accepted and
// means "to end of file", using fileSize — the size the caller knows from the
// source. Files written through a pipe carry it and are otherwise normal
// Matroska; the reference rejected them (mkv_format.c:520-525) because the
// nginx input layer could not seek. A missing Cues seek entry is likewise
// accepted: the frame reader falls back to the cluster scan. Info and Tracks
// remain mandatory.
func GetFileLayoutSize(buf []byte, fileSize uint64) (*fileLayout, error) {
	c := &ebml.Cursor{Buf: buf, Pos: 0, End: len(buf)}
	if _, err := c.ParseHeader(); err != nil {
		return nil, fmt.Errorf("mkv_get_file_layout: ebml header: %w", err)
	}
	segID, _, err := c.ReadID()
	if err != nil {
		return nil, fmt.Errorf("mkv_get_file_layout: segment id: %w", err)
	}
	if segID != IDSegment {
		return nil, fmt.Errorf("mkv_get_file_layout: expected segment element: %w", ErrBadData)
	}
	segSize, sizeLen, err := c.ReadNum(8, true)
	if err != nil {
		return nil, fmt.Errorf("mkv_get_file_layout: segment size: %w", err)
	}
	layout := &fileLayout{}
	layout.positionReference = uint64(c.Pos)
	if ebml.IsUnknownSize(segSize, sizeLen) {
		if fileSize < layout.positionReference {
			return nil, fmt.Errorf("mkv_get_file_layout: file size %d is below the segment payload: %w",
				fileSize, ErrBadData)
		}
		segSize = fileSize - layout.positionReference
	}
	layout.segmentSize = segSize

	positions := make([]sectionPos, sectionFileCount)
	specs := seekHeadSpecs(positions)
	if err := c.ParseSingle(specs); err != nil {
		return nil, fmt.Errorf("mkv_get_file_layout: seekhead: %w", err)
	}
	layout.positions = make([]sectionPos, 0, sectionFileCount)
	for i := range positions {
		if !positions[i].present {
			if i == SectionInfo || i == SectionTracks {
				return nil, fmt.Errorf("mkv_get_file_layout: missing position for index %d: %w", i, ErrBadData)
			}
			continue // Cues are optional (G6: cluster-scan fallback)
		}
		positions[i].pos += layout.positionReference
		layout.positions = append(layout.positions, positions[i])
	}
	// port of the qsort at mkv_format.c:551-555: file order optimises reading
	for i := 1; i < len(layout.positions); i++ {
		for j := i; j > 0 && layout.positions[j].pos < layout.positions[j-1].pos; j-- {
			layout.positions[j], layout.positions[j-1] = layout.positions[j-1], layout.positions[j]
		}
	}
	return layout, nil
}

// seekHeadSpecs ports mkv_spec_segment + mkv_spec_seekhead +
// mkv_parse_seek_entry (vod/mkv/mkv_format.c:95-109, 410-451): one CUSTOM
// entry per SeekEntry recording (id → Segment-relative position) for the
// Info/Tracks/Cues sections.
func seekHeadSpecs(positions []sectionPos) []*ebml.Spec {
	parseEntry := func(c *ebml.Cursor, end int) error {
		var id, pos uint64
		entry := []*ebml.Spec{
			{ID: IDSeekID, Type: ebml.TypeUint, Set: func(v ebml.Value) { id = v.Uint }},
			{ID: IDSeekPosition, Type: ebml.TypeUint, Set: func(v ebml.Value) { pos = v.Uint }},
		}
		if err := c.ParseMaster(entry); err != nil {
			return err
		}
		index := -1
		switch id {
		case IDInfo:
			index = SectionInfo
		case IDTracks:
			index = SectionTracks
		case IDCues:
			index = SectionCues
		}
		if index >= 0 {
			positions[index] = sectionPos{id: uint32(id), index: index, pos: pos, present: true}
		}
		return nil
	}
	return []*ebml.Spec{
		{ID: IDSeekHead, Type: ebml.TypeMaster, Children: []*ebml.Spec{
			{ID: IDSeekEntry, Type: ebml.TypeCustom, Custom: parseEntry},
		}},
	}
}

// sectionData locates one top-level section ([pos, payloadEnd)) in the file:
// it validates the id and reads the size (unknown section sizes are rejected,
// mkv_format.c:643-648).
func sectionData(buf []byte, pos uint64, wantID uint32, sizeLimit uint64) (payload []byte, totalLen uint64, err error) {
	if pos >= uint64(len(buf)) {
		return nil, 0, fmt.Errorf("mkv section 0x%x: beyond buffer: %w", wantID, ErrBadData)
	}
	c := &ebml.Cursor{Buf: buf, Pos: int(pos), End: len(buf)}
	id, _, err := c.ReadID()
	if err != nil {
		return nil, 0, err
	}
	if id != wantID {
		return nil, 0, fmt.Errorf("mkv section: expected id 0x%x got 0x%x: %w", wantID, id, ErrBadData)
	}
	size, sizeLen, err := c.ReadNum(8, true)
	if err != nil {
		return nil, 0, err
	}
	if ebml.IsUnknownSize(size, sizeLen) {
		return nil, 0, fmt.Errorf("mkv section 0x%x has unknown size: %w", wantID, ErrBadData)
	}
	if size > sizeLimit {
		return nil, 0, fmt.Errorf("mkv section size exceeds the limit: %w", ErrBadData)
	}
	dataPos := uint64(c.Pos)
	if dataPos+size > uint64(len(buf)) {
		return nil, 0, fmt.Errorf("mkv section 0x%x truncated: %w", wantID, ErrBadData)
	}
	return buf[dataPos : dataPos+size], dataPos + size - pos, nil
}

// rawInfo ports mkv_info_t (vod/mkv/mkv_format.c:46-49).
type rawInfo struct {
	timescale uint64
	duration  float64
}

// rawTrack ports mkv_track_t (vod/mkv/mkv_format.c:62-75) plus the Probe-only
// flags: Matroska defaults TrackFlagDefault to 1 when the element is absent,
// and TrackName presence must be distinguishable from the language fallback
// that Tags.Label carries.
type rawTrack struct {
	num             uint64
	typ             uint64
	codecID         []byte
	codecPrivate    []byte
	language        []byte
	name            []byte
	nameSet         bool
	defaultFlag     bool
	forcedFlag      bool
	transferChar    uint64
	defaultDuration uint64
	codecDelay      uint64
	pixelWidth      uint64
	pixelHeight     uint64
	sampleRate      float64
	bitDepth        uint64
	channels        uint64
}

func parseInfo(payload []byte) (rawInfo, error) {
	var info rawInfo
	c := &ebml.Cursor{Buf: payload, Pos: 0, End: len(payload)}
	specs := []*ebml.Spec{
		{ID: IDTimecodeScale, Type: ebml.TypeUint, Set: func(v ebml.Value) { info.timescale = v.Uint }},
		{ID: IDDuration, Type: ebml.TypeFloat, Set: func(v ebml.Value) { info.duration = v.Float }},
	}
	if err := c.ParseMaster(specs); err != nil {
		return info, err
	}
	return info, nil
}

func parseTracks(payload []byte) ([]rawTrack, error) {
	var tracks []rawTrack
	entry := func(c *ebml.Cursor, end int) error {
		// Matroska's default for TrackFlagDefault is 1 (the element is absent
		// in files that want the default track). The default Language is
		// "eng". mkvmerge omits Language when it equals that default and
		// writes only LanguageIETF, so an absent element must not leave the
		// track with an empty label. An explicit Language overwrites this.
		t := rawTrack{defaultFlag: true, language: []byte("eng")}
		fields := []*ebml.Spec{
			{ID: IDTrackNumber, Type: ebml.TypeUint, Set: func(v ebml.Value) { t.num = v.Uint }},
			{ID: IDTrackType, Type: ebml.TypeUint, Set: func(v ebml.Value) { t.typ = v.Uint }},
			{ID: IDTrackCodecID, Type: ebml.TypeString, Set: func(v ebml.Value) { t.codecID = v.Str }},
			{ID: IDTrackCodecPrivate, Type: ebml.TypeBinary, Set: func(v ebml.Value) { t.codecPrivate = v.Str }},
			{ID: IDTrackDefaultDuration, Type: ebml.TypeUint, Set: func(v ebml.Value) { t.defaultDuration = v.Uint }},
			{ID: IDTrackCodecDelay, Type: ebml.TypeUint, Set: func(v ebml.Value) { t.codecDelay = v.Uint }},
			{ID: IDTrackLanguage, Type: ebml.TypeString, Set: func(v ebml.Value) { t.language = v.Str }},
			{ID: IDTrackName, Type: ebml.TypeString, Set: func(v ebml.Value) {
				t.name = v.Str
				t.nameSet = true
			}},
			{ID: IDTrackFlagDefault, Type: ebml.TypeUint, Set: func(v ebml.Value) { t.defaultFlag = v.Uint != 0 }},
			{ID: IDTrackFlagForced, Type: ebml.TypeUint, Set: func(v ebml.Value) { t.forcedFlag = v.Uint != 0 }},
			{ID: IDTrackVideo, Type: ebml.TypeMaster, Children: []*ebml.Spec{
				{ID: IDVideoPixelWidth, Type: ebml.TypeUint, Set: func(v ebml.Value) { t.pixelWidth = v.Uint }},
				{ID: IDVideoPixelHeight, Type: ebml.TypeUint, Set: func(v ebml.Value) { t.pixelHeight = v.Uint }},
				{ID: IDVideoColour, Type: ebml.TypeMaster, Children: []*ebml.Spec{
					{ID: IDVideoTransferCharacteristics, Type: ebml.TypeUint,
						Set: func(v ebml.Value) { t.transferChar = v.Uint }},
				}},
			}},
			{ID: IDTrackAudio, Type: ebml.TypeMaster, Children: []*ebml.Spec{
				{ID: IDAudioSamplingFreq, Type: ebml.TypeFloat, Set: func(v ebml.Value) { t.sampleRate = v.Float }},
				{ID: IDAudioBitDepth, Type: ebml.TypeUint, Set: func(v ebml.Value) { t.bitDepth = v.Uint }},
				{ID: IDAudioChannels, Type: ebml.TypeUint, Set: func(v ebml.Value) { t.channels = v.Uint }},
			}},
		}
		if err := c.ParseMaster(fields); err != nil {
			return err
		}
		tracks = append(tracks, t)
		return nil
	}
	// Parse TrackEntry elements one at a time so each gets a fresh rawTrack,
	// mirroring the C loop that memzeros track per entry (mkv_format.c:787).
	top := &ebml.Cursor{Buf: payload, Pos: 0, End: len(payload)}
	for top.Pos < top.End {
		id, _, err := top.ReadID()
		if err != nil {
			return nil, err
		}
		if id != IDTrackEntry {
			if err := top.ParseElement(nil); err != nil {
				return nil, err
			}
			continue
		}
		size, err := top.ReadSize(false)
		if err != nil {
			return nil, err
		}
		end := top.Pos + int(size)
		if end > top.End {
			return nil, fmt.Errorf("mkv track entry overflows scope: %w", ErrBadData)
		}
		sub := &ebml.Cursor{Buf: top.Buf, Pos: top.Pos, End: end}
		if err := entry(sub, end); err != nil {
			return nil, err
		}
		top.Pos = end
	}
	return tracks, nil
}

// cueEntry ports mkv_index_t (vod/mkv/mkv_format.c:77-82): one
// CueTrackPositions row — the track, its time, and the cluster position
// (Segment-relative) plus the position relative to the cluster.
type cueEntry struct {
	track       uint64
	time        uint64
	clusterPos  uint64
	relativePos uint64
}

// parseCues walks the Cues payload in file order (mkv_spec_index,
// mkv_format.c:152-168).
func parseCues(payload []byte) ([]cueEntry, error) {
	var cues []cueEntry
	c := &ebml.Cursor{Buf: payload, Pos: 0, End: len(payload)}
	// CuePoints may carry several CueTrackPositions; each becomes its own
	// index row (the C parses one mkv_index_t per CueTrackPositions master
	// via repeated ebml_parse_single calls on mkv_spec_index).
	point := func(c *ebml.Cursor, end int) error {
		var tm uint64
		var rows []cueEntry
		row := func(c *ebml.Cursor, end int) error {
			e := cueEntry{time: tm}
			sub := &ebml.Cursor{Buf: c.Buf, Pos: c.Pos, End: end}
			specs := []*ebml.Spec{
				{ID: IDCueTrack, Type: ebml.TypeUint, Set: func(v ebml.Value) { e.track = v.Uint }},
				{ID: IDCueClusterPosition, Type: ebml.TypeUint, Set: func(v ebml.Value) { e.clusterPos = v.Uint }},
				{ID: IDCueRelativePosition, Type: ebml.TypeUint, Set: func(v ebml.Value) { e.relativePos = v.Uint }},
			}
			if err := sub.ParseMaster(specs); err != nil {
				return err
			}
			rows = append(rows, e)
			return nil
		}
		specs := []*ebml.Spec{
			{ID: IDCueTime, Type: ebml.TypeUint, Set: func(v ebml.Value) { tm = v.Uint }},
			{ID: IDCueTrackPositions, Type: ebml.TypeCustom, Custom: row},
		}
		if err := c.ParseMaster(specs); err != nil {
			return err
		}
		cues = append(cues, rows...)
		return nil
	}
	top := []*ebml.Spec{
		{ID: IDCuePoint, Type: ebml.TypeCustom, Custom: point},
	}
	if err := c.ParseMaster(top); err != nil {
		return nil, err
	}
	return cues, nil
}

// languageID packs an ISO-639-2/3 code for storage in Tags.
//
// Deviation: the reference resolves the code through its full language table
// (lang_parse_iso639_3_code, language_code.c:106) into a table index and uses
// the native name as the label fallback. That table is not ported yet, so the
// low 15 bits of the packed 3-letter code stand in for the id; LangStr (the
// RFC 5646 string the manifests actually print) is unaffected.
func languageID(code []byte) media.LanguageID {
	if len(code) < 3 {
		return 0
	}
	var v uint32
	for i := 0; i < 3; i++ {
		c := code[i]
		if c >= 'A' && c <= 'Z' {
			c += 'a' - 'A'
		}
		if c < 'a' || c > 'z' {
			return 0
		}
		v = v*27 + uint32(c-'a'+1)
	}
	return media.LanguageID(v)
}

// sourceTags carries the optional sequence label/language override. The
// frozen media.ParseParams has no sequence field, so the Demuxer path passes
// zero values (no override); ParseAll exposes it for tests. When set, the
// label overrides the track name/language exactly as mkv_format.c:848-860
// describes (a sequence cannot have a language without a label).
type sourceTags struct {
	label   string
	langStr string
	langID  media.LanguageID
}

// buildTracks ports the track loop of mkv_metadata_parse
// (vod/mkv/mkv_format.c:784-1000): type → codec → codecs-mask → language →
// sequence override → per-media-type index (incremented BEFORE the
// required/language filters, so filtering never shifts indexes —
// mkv_format.c:863) → language mask → CodecPrivate requirement → media_info.
func buildTracks(raw []rawTrack, timescale uint32, duration uint64, p media.ParseParams, src sourceTags) ([]media.Track, error) {
	var tracks []media.Track
	var indexes [media.MediaTypeCount]uint32
	for i := range raw {
		t := &raw[i]
		var mediaType media.MediaType
		switch t.typ {
		case TrackTypeVideo:
			mediaType = media.MediaTypeVideo
		case TrackTypeAudio:
			mediaType = media.MediaTypeAudio
		case TrackTypeSubtitle:
			// Task B1a: subtitle tracks enter the track list with their
			// language/title/default/forced flags and (below) a per-block
			// table. They are not served until phase B1b.
			mediaType = media.MediaTypeSubtitle
		default:
			continue // non-AV track dropped (mkv_format.c:807-809)
		}
		codec := LookupCodec(t.codecID)
		if codec == nil {
			continue // unsupported format dropped (mkv_format.c:821-827)
		}
		if codecMediaType(codec.Codec) != mediaType {
			// A track whose declared type contradicts its CodecID (e.g.
			// TrackTypeVideo carrying S_TEXT/UTF8) has no usable media
			// description; drop it rather than build a track with the wrong
			// info struct.
			continue
		}
		if !media.CodecInMask(codec.Codec, p.CodecsMask) {
			continue // not supported for this request (mkv_format.c:829-835)
		}
		var langID media.LanguageID
		langStr := string(t.language)
		if len(t.language) >= 3 {
			langID = languageID(t.language)
		}
		name := t.name
		if src.label != "" {
			name = []byte(src.label)
			if src.langStr != "" {
				langStr = src.langStr
				langID = src.langID
			}
		}
		// The counter increments before the filters (mkv_format.c:863).
		trackIndex := indexes[mediaType]
		indexes[mediaType]++
		if p.RequiredTracksMask != nil &&
			!media.TrackMaskIsBitSet(&p.RequiredTracksMask[mediaType], trackIndex) {
			continue
		}
		if p.LangsMask != nil && mediaType == media.MediaTypeAudio &&
			(*p.LangsMask&(1<<langID)) == 0 {
			continue
		}
		if codec.ExtraDataRequired && len(t.codecPrivate) == 0 {
			if t.typ == TrackTypeVideo {
				// H.264/HEVC cannot be described without their decoder
				// configuration: the file stays unparseable, as before.
				return nil, fmt.Errorf("mkv_metadata_parse: no extra data for track: %w", ErrBadData)
			}
			// Task A3 fallback: an audio track that needs decoder config
			// but has none is dropped instead of failing the whole file.
			// DTS never reaches this branch (it derives its parameters from
			// the first core frame, see deriveDTS).
			continue
		}
		if media.TrackCountExceeded(len(tracks)) {
			return nil, fmt.Errorf("mkv_metadata_parse: track count exceeded: %w", ErrBadRequest)
		}
		var info media.MediaInfo
		switch t.typ {
		case TrackTypeVideo:
			minDur := media.RescaleTime(t.defaultDuration, NanosPerSec, timescale)
			if minDur == 0 {
				return nil, fmt.Errorf("mkv_metadata_parse: min frame duration is zero: %w", ErrBadData)
			}
			info.MinFrameDuration = uint32(minDur)
			info.Video = &media.VideoInfo{
				Width:          uint16(t.pixelWidth),
				Height:         uint16(t.pixelHeight),
				ColourTransfer: uint8(t.transferChar),
			}
		case TrackTypeAudio:
			info.Audio = &media.AudioInfo{
				BitsPerSample: uint16(t.bitDepth),
				Channels:      uint16(t.channels),
				SampleRate:    uint32(t.sampleRate),
			}
			switch codec.Codec {
			case media.CodecAAC:
				info.Audio.ObjectTypeID = 0x40
				// The C parses the ASC here
				// (codec_config_mp4a_config_parse, mkv_format.c:924-931)
				// to refine channels/rate; that parser belongs to the
				// codec workstream, so the MKV-declared values stand.
			case media.CodecMP3:
				if info.Audio.SampleRate > 24000 {
					info.Audio.ObjectTypeID = 0x6B
				} else {
					info.Audio.ObjectTypeID = 0x69
				}
			case media.CodecDTS:
				// The MP4 sample entry the writer synthesises is the same
				// one ffmpeg writes for DTS-in-MP4: an mp4a entry whose esds
				// declares object type 0xA9 and carries no DecSpecificInfo.
				info.Audio.ObjectTypeID = 0xA9
			}
		case TrackTypeSubtitle:
			// Subtitle blocks carry their own timing (see frames.go); there
			// is no Video/Audio info struct to fill.
		}
		info.Tags.LangStr = langStr
		info.Tags.Language = langID
		info.Tags.IsDefault = t.defaultFlag
		if t.nameSet {
			// Title is the container's own TrackName; Label below keeps its
			// manifest behaviour (including the language fallback).
			info.Tags.Title = string(name)
		}
		switch {
		case len(name) > 0:
			info.Tags.Label = string(name)
		case langID > 0:
			info.Tags.Label = nativeName(langID, langStr)
		default:
			info.Tags.Label = langStr
		}
		info.MediaType = mediaType
		info.CodecID = codec.Codec
		info.Format = codec.Format
		info.TrackID = uint32(t.num)
		info.Timescale = timescale
		info.FramesTimescale = timescale
		info.CodecDelay = t.codecDelay
		// All tracks share the file duration: there is no efficient way to
		// get a per-track duration (mkv_format.c:965-969).
		info.Duration = duration
		info.FullDuration = duration
		info.DurationMillis = uint32(media.RescaleTime(duration, timescale, 1000))
		if len(t.codecPrivate) > 0 {
			info.ExtraData = append([]byte(nil), t.codecPrivate...)
		}
		// Synthesised extra_data, flagged as a hack in the source
		// (mkv_format.c:333-344, 972-988): these override unconditionally.
		switch codec.Codec {
		case media.CodecAC3:
			info.ExtraData = []byte{0x50, 0x11, 0xe0}
		case media.CodecEAC3:
			info.ExtraData = []byte{0x07, 0x00, 0x20, 0x0f, 0x00, 0x00}
		case media.CodecOpus:
			info.ExtraData = []byte{0x00, 0x02, 0x01, 0x38, 0x00, 0x00, 0xbb, 0x80, 0x00, 0x00, 0x00}
		}
		tracks = append(tracks, media.Track{
			MediaInfo:      info,
			Index:          trackIndex,
			ContainerIndex: i,
			Forced:         t.forcedFlag,
		})
	}
	return tracks, nil
}

// codecMediaType reports which media type a codec belongs to, so a track whose
// declared TrackType contradicts its CodecID is dropped instead of producing a
// track with the wrong info struct.
func codecMediaType(c media.CodecID) media.MediaType {
	switch c {
	case media.CodecAVC, media.CodecHEVC, media.CodecVP8, media.CodecVP9, media.CodecAV1:
		return media.MediaTypeVideo
	case media.CodecAAC, media.CodecAC3, media.CodecEAC3, media.CodecMP3,
		media.CodecDTS, media.CodecVorbis, media.CodecOpus, media.CodecFLAC,
		media.CodecTrueHD, media.CodecPCM, media.CodecALAC, media.CodecMP2:
		return media.MediaTypeAudio
	case media.CodecWebVTT, media.CodecSRT, media.CodecASS, media.CodecSSA,
		media.CodecMovText, media.CodecPGS, media.CodecVobSub, media.CodecDVBSub:
		return media.MediaTypeSubtitle
	}
	return media.MediaTypeNone
}

// nativeName is the label fallback (lang_get_native_name). Only a handful of
// codes are known; anything else falls back to the code itself, exactly like
// the empty-label branch of mkv_format.c:947-954 does when the table misses.
func nativeName(id media.LanguageID, langStr string) string {
	if langStr == "eng" {
		return "English"
	}
	return langStr
}

// baseMetadata ports mkv_base_metadata_t (vod/mkv/mkv_format.c:253-258): the
// parsed tracks plus the Cues index and the frame-window state carried across
// the read-frames AGAIN boundary.
type baseMetadata struct {
	tracks    []media.Track
	timescale uint32
	duration  uint64 // track-timescale ticks
	// durationUnknown records that Info carried no usable Duration
	// (backlog G6): the reader then plans a full-segment frame window and
	// derives the duration from the parsed frames.
	durationUnknown bool
	cues            []cueEntry
	layout          fileLayout
	defaultDurs     []uint64 // per track, rescaled to timescale; D1 fallback

	startTime     uint64
	endTime       uint64
	maxFrameCount uint32
	parseFrames   bool
	readOffset    uint64
	// frameWindow is the frameData window the tables were parsed from,
	// retained for test-only containment checks (Frame.Offset values are
	// absolute file positions since C1 stage 2 and must fall inside
	// [readOffset, readOffset+len(frameWindow))). The server never retains
	// or serves it: cached tables are served by ReadAt from the file.
	frameWindow []byte
}

// FrameData returns the parsed frame-data window backing the tables (test
// only; the server serves absolute-offset frames by ReadAt). The window
// covers [readOffset, readOffset+len(window)).
func (m *baseMetadata) FrameData() []byte { return m.frameWindow }

func (m *baseMetadata) Tracks() []media.Track { return m.tracks }
func (m *baseMetadata) DurationAndTimescale() (uint64, uint32) {
	return m.duration, m.timescale
}

// ParseMetadata turns the metadata parts into tracks. Parts order is the
// contract of metadataReader.ReadMetadata: [info, tracks, cues, layout16].
func ParseMetadata(p media.ParseParams, parts [][]byte) (*baseMetadata, error) {
	return parseMetadata(p, parts, sourceTags{})
}

func parseMetadata(p media.ParseParams, parts [][]byte, src sourceTags) (*baseMetadata, error) {
	if len(parts) != SectionCount {
		return nil, fmt.Errorf("mkv_metadata_parse: %d parts, want %d: %w", len(parts), SectionCount, ErrBadData)
	}
	info, err := parseInfo(parts[SectionInfo])
	if err != nil {
		return nil, fmt.Errorf("mkv_metadata_parse: info: %w", err)
	}
	// mkv_format.c:729-743: timescale==0 is rejected (no Matroska default of
	// 1,000,000ns is applied), and info.timescale must divide 1e9 exactly.
	if info.timescale == 0 {
		return nil, fmt.Errorf("mkv_metadata_parse: timescale is zero: %w", ErrBadData)
	}
	timescale := uint32(NanosPerSec / info.timescale)
	if uint64(timescale)*info.timescale != NanosPerSec {
		return nil, fmt.Errorf("mkv_metadata_parse: timescale does not divide 1e9: %w", ErrBadData)
	}
	if info.duration == 0 {
		// Backlog G6: a pipe-written MKV omits the Segment Duration. The
		// frames carry the timeline, so the duration is derived after the
		// cluster scan instead of rejecting the file.
	} else if info.duration > float64(uint64(media.MaxDurationSec)*uint64(timescale)) {
		return nil, fmt.Errorf("mkv_metadata_parse: duration too big: %w", ErrBadData)
	}
	raw, err := parseTracks(parts[SectionTracks])
	if err != nil {
		return nil, fmt.Errorf("mkv_metadata_parse: tracks: %w", err)
	}
	// The C forces EXTRA_DATA when SAVE_RAW_ATOMS is set (mkv_format.c:776);
	// extra_data is always retained here, which is a superset.
	tracks, err := buildTracks(raw, timescale, uint64(info.duration), p, src)
	if err != nil {
		return nil, err
	}
	cues, err := parseCues(parts[SectionCues])
	if err != nil {
		return nil, fmt.Errorf("mkv_metadata_parse: cues: %w", err)
	}
	var layout fileLayout
	if len(parts[SectionLayout]) == 16 {
		layout.positionReference = binary.LittleEndian.Uint64(parts[SectionLayout][:8])
		layout.segmentSize = binary.LittleEndian.Uint64(parts[SectionLayout][8:])
	}
	md := &baseMetadata{
		tracks:          tracks,
		timescale:       timescale,
		duration:        uint64(info.duration),
		durationUnknown: info.duration == 0,
		cues:            cues,
		layout:          layout,
	}
	for i := range raw {
		_ = i
	}
	// Per-track default durations in track timescale, for the D1 tail rule.
	md.defaultDurs = make([]uint64, len(tracks))
	trackIdx := map[uint32]int{}
	for i := range tracks {
		trackIdx[tracks[i].MediaInfo.TrackID] = i
	}
	for _, t := range raw {
		if j, ok := trackIdx[uint32(t.num)]; ok {
			md.defaultDurs[j] = media.RescaleTime(t.defaultDuration, NanosPerSec, timescale)
		}
	}
	return md, nil
}

// encodeLayout serialises the base layout for the parts vector (the C passes
// a raw mkv_base_layout_t pointer as SECTION_LAYOUT, mkv_format.c:683-684).
func encodeLayout(l *fileLayout) []byte {
	buf := make([]byte, 16)
	binary.LittleEndian.PutUint64(buf[:8], l.positionReference)
	binary.LittleEndian.PutUint64(buf[8:], l.segmentSize)
	return buf
}

// metadataReader ports the mkv metadata reader
// (mkv_metadata_reader_init/read, mkv_format.c:364-407, 561-690): it resolves
// the layout from the file head, then issues one read per section —
// Info/Tracks/Cues in sorted file order — returning views once all are
// present. Sections are copied into reader-owned storage since later reads
// reuse the caller's buffer.
type metadataReader struct {
	maxSize   uint64
	layout    *fileLayout
	section   int
	sections  [SectionCount][]byte
	sizeLimit uint64
	// fileSize is the source's total size when the caller knows it (the
	// engine's ReadAt path). It resolves an unknown Segment size to the end
	// of the file (backlog G6). Zero means "use the supplied buffer's end",
	// which is right for the whole-file parse.
	fileSize uint64
	// docType is the EBML DocType ("matroska" or "webm"). Retained so a Probe
	// can report the container honestly instead of collapsing both to
	// "matroska" (the header parse used to discard it).
	docType string
}

// InitMetadataReader ports mkv_metadata_reader_init: the EBML header must
// parse and the doctype must be matroska|webm, else the file is not ours
// (VOD_NOT_FOUND → media.ErrNotThisFormat, so the caller tries the next
// demuxer — ngx_http_vod_identify_format).
func InitMetadataReader(buf []byte, maxMetadataSize uint64) (*metadataReader, error) {
	c := &ebml.Cursor{Buf: buf, Pos: 0, End: len(buf)}
	h, err := c.ParseHeader()
	if err != nil {
		return nil, media.ErrNotThisFormat
	}
	if string(h.DocType) != "matroska" && string(h.DocType) != "webm" {
		return nil, media.ErrNotThisFormat
	}
	return &metadataReader{
		maxSize:   maxMetadataSize,
		sizeLimit: maxMetadataSize,
		docType:   string(h.DocType),
	}, nil
}

// DocType reports the EBML DocType the reader identified ("matroska" or
// "webm"). The engine copies it onto the asset for Probe.
func (r *metadataReader) DocType() string { return r.docType }

// SetFileSize supplies the source's total size, used to resolve an unknown
// Segment size (backlog G6). The engine's ReadAt path calls it before the
// first ReadMetadata; the whole-file path leaves it zero.
func (r *metadataReader) SetFileSize(size int64) {
	if size > 0 {
		r.fileSize = uint64(size)
	}
}

// ReadMetadata implements media.MetadataReader. Offset is an absolute file
// offset; buf holds file[offset:offset+len(buf)).
func (r *metadataReader) ReadMetadata(offset uint64, buf []byte) ([][]byte, media.ReadRequest, error) {
	if r.layout == nil {
		if offset != 0 {
			return nil, media.ReadRequest{}, fmt.Errorf("mkv reader: first read must start at 0: %w", ErrBadData)
		}
		fileSize := r.fileSize
		if fileSize == 0 {
			fileSize = uint64(len(buf))
		}
		layout, err := GetFileLayoutSize(buf, fileSize)
		if err != nil {
			if errors.Is(err, ebml.ErrBadData) && uint64(len(buf)) < r.maxSize {
				// Possibly just a short head buffer; ask for more before
				// calling it corrupt.
				return nil, media.ReadRequest{Offset: 0, Size: 65536}, media.ErrAgain
			}
			return nil, media.ReadRequest{}, err
		}
		r.layout = layout
	}
	for r.section < len(r.layout.positions) {
		sp := r.layout.positions[r.section]
		want := [...]uint32{IDInfo, IDTracks, IDCues}[sp.index]
		// Pause unless the whole section (id+size+payload) is present.
		payload, total, err := sectionDataAt(offset, buf, sp.pos, want, r.sizeLimit)
		if err != nil {
			if errors.Is(err, errShort) {
				return nil, media.ReadRequest{Offset: sp.pos, Size: 65536}, media.ErrAgain
			}
			return nil, media.ReadRequest{}, err
		}
		r.sections[sp.index] = append([]byte(nil), payload...)
		r.sizeLimit -= uint64(len(payload))
		_ = total
		r.section++
	}
	r.sections[SectionLayout] = encodeLayout(r.layout)
	parts := make([][]byte, SectionCount)
	copy(parts, r.sections[:])
	return parts, media.ReadRequest{}, nil
}

var errShort = errors.New("mkv: short buffer")

// sectionDataAt resolves a section against the caller's window, reporting
// errShort (→ ErrAgain) instead of corruption when the window simply ends.
func sectionDataAt(offset uint64, buf []byte, pos uint64, wantID uint32, sizeLimit uint64) ([]byte, uint64, error) {
	if pos < offset || pos+16 > offset+uint64(len(buf)) {
		return nil, 0, errShort
	}
	rel := buf[pos-offset:]
	c := &ebml.Cursor{Buf: rel, Pos: 0, End: len(rel)}
	id, _, err := c.ReadID()
	if err != nil {
		return nil, 0, errShort
	}
	if id != wantID {
		return nil, 0, fmt.Errorf("mkv section: expected 0x%x got 0x%x: %w", wantID, id, ErrBadData)
	}
	size, sizeLen, err := c.ReadNum(8, true)
	if err != nil {
		return nil, 0, errShort
	}
	if ebml.IsUnknownSize(size, sizeLen) {
		return nil, 0, fmt.Errorf("mkv section 0x%x has unknown size: %w", wantID, ErrBadData)
	}
	if size > sizeLimit {
		return nil, 0, fmt.Errorf("mkv section size exceeds the limit: %w", ErrBadData)
	}
	if uint64(c.Pos)+size > uint64(len(rel)) {
		return nil, 0, errShort
	}
	return rel[c.Pos : c.Pos+int(size)], uint64(c.Pos) + size, nil
}
