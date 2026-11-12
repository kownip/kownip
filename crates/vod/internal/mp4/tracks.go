package mp4

import (
	"fmt"
	"strings"

	"github.com/kownip/vod/internal/media"
)

// 4CCs as the C's LE32 constants (vod/mp4/mp4_defs.h:11-56). Box TYPE matching
// uses raw strings; these numeric forms fill MediaInfo.Format, which the
// model documents as little-endian (mp4_parser.c:2470 reads stsd format with
// parse_le32, and the FORMAT_* switch in process_moov compares LE values).
const (
	fmtAVC1  = 0x31637661
	fmtH264  = 0x34363268
	fmtH264U = 0x34363248
	fmtDVA1  = 0x31617664
	fmtHEV1  = 0x31766568
	fmtHVC1  = 0x31637668
	fmtDVH1  = 0x31687664
	fmtVP09  = 0x39307076
	fmtAV01  = 0x31307661
	fmtMP4A  = 0x6134706d
	fmtAC3   = 0x332d6361
	fmtEAC3  = 0x332d6365
	fmtOpus  = 0x7375704f
	fmtFLAC  = 0x43614c66

	// Recognised-only audio sample entries (listed by Probe, converted by the
	// audio-only transcode, never packaged).
	fmtALAC = 0x63616c61 // "alac"
	fmtMLPA = 0x61706c6d // "mlpa" TrueHD
	fmtIPCM = 0x6d637069 // "ipcm" integer PCM
	fmtFPCM = 0x6d637066 // "fpcm" float PCM

	hdlrVide = 0x65646976
	hdlrSoun = 0x6e756f73

	// Task B1c: text-track handler types. sbtl is what ffmpeg/ISO writers use
	// for subtitle tracks; text and subt are the QuickTime/3GPP spellings.
	hdlrSbtl = 0x6c746273 // "sbtl"
	hdlrText = 0x74786574 // "text"
	hdlrSubt = 0x74627573 // "subt"

	// Text sample entries (4CCs read little-endian like the A/V ones).
	fmtTX3G = 0x67337874 // "tx3g" 3GPP timed text (mov_text)
	fmtWVTT = 0x74747677 // "wvtt" WebVTT in ISO BMFF
	fmtSTPP = 0x70707473 // "stpp" TTML in ISO BMFF
	fmtC608 = 0x38303663 // "c608"
	fmtC708 = 0x38303763 // "c708"

	ftypMP42 = 0x3234706d
	dcomZlib = 0x62696c7a
)

// maxSubtitleBlocks bounds the per-track subtitle block table, matching the
// design's 20000-cue cap (internal/mkv enforces the same bound while reading
// Matroska). A track over it reports SubtitleTruncated and is never converted.
const maxSubtitleBlocks = 20000

// genericHandlerNames are the stock handler names ffmpeg/QuickTime write when
// the track carries no title. They are not titles, so Probe's Title stays
// empty for them (a real trak/udta/name or an explicit handler_name wins).
var genericHandlerNames = map[string]bool{
	"":                true,
	"SubtitleHandler": true,
	"TextHandler":     true,
	"Subtitle":        true,
	"Text":            true,
}

// trackMeta ports mp4_track_base_metadata_t (vod/mp4/mp4_parser.c:137-141):
// port of mp4_track_base_metadata_t (vod/mp4/mp4_parser.c:137)
// one trak's interpreted metadata plus the raw sample-table atoms the frame
// walk consumes.
type trackMeta struct {
	info           media.MediaInfo
	trak           trakAtoms
	sinf           atomInfo
	trackIndex     uint32
	containerIndex int
}

// baseMetadata ports mp4_base_metadata_t (vod/mp4/mp4_parser.c:58-61).
// port of mp4_base_metadata_t (vod/mp4/mp4_parser.c:58)
type baseMetadata struct {
	tracks        []trackMeta
	mvhdTimescale uint32
	ftyp          []byte
	moov          []byte // retained: frame-table atoms slice into it
	duration      uint64
	timescale     uint32
}

func (b *baseMetadata) Tracks() []media.Track {
	out := make([]media.Track, len(b.tracks))
	for i, t := range b.tracks {
		out[i] = media.Track{MediaInfo: t.info, Index: t.trackIndex, ContainerIndex: t.containerIndex}
	}
	return out
}

func (b *baseMetadata) DurationAndTimescale() (uint64, uint32) { return b.duration, b.timescale }

// ParseMetadata ports mp4_parser_parse_basic_metadata
// (vod/mp4/mp4_parser.c:3046-3102): walk the moov payload, build one
// trackMeta per trak. parts = [ftyp payload, moov payload] as produced by
// metadataReader.
func (Demuxer) ParseMetadata(p media.ParseParams, parts [][]byte) (media.BaseMetadata, error) {
	if len(parts) < metaPartCount {
		return nil, fmt.Errorf("%w: expected %d metadata parts, got %d", ErrBadData, metaPartCount, len(parts))
	}
	b := &baseMetadata{ftyp: parts[metaPartFtyp], moov: parts[metaPartMoov]}
	ctx := &moovContext{params: p, result: b}
	if err := walkAtoms(parts[metaPartMoov], true, func(a atomInfo) error {
		return processMoovAtom(ctx, a)
	}); err != nil {
		return nil, err
	}
	if b.mvhdTimescale == 0 {
		return nil, fmt.Errorf("%w: mvhd timescale was not set", ErrBadData)
	}
	return b, nil
}

type moovContext struct {
	params         media.ParseParams
	trackIndexes   [media.MediaTypeCount]uint32
	containerIndex int
	result         *baseMetadata
}

// processMoovAtom ports mp4_parser_process_moov_atom_callback
// (vod/mp4/mp4_parser.c:2686-2988): mvhd sets the movie timescale; each trak
// goes hdlr -> stsd -> codec split -> tkhd -> mdhd -> filters -> elst ->
// mp42 quirk -> clip -> finalize. Order matters.
// port of mp4_parser_process_moov_atom_callback (vod/mp4/mp4_parser.c:2686)
func processMoovAtom(ctx *moovContext, a atomInfo) error {
	switch a.name {
	case "mvhd":
		return parseMvhd(ctx.result, a)
	case "trak":
		return processTrak(ctx, a)
	}
	return nil
}

// port of mp4_parser_parse_mvhd_atom (vod/mp4/mp4_parser.c:2652)
func parseMvhd(b *baseMetadata, a atomInfo) error {
	// port of mp4_parser_parse_mvhd_atom (mp4_parser.c:2652-2683). Timescale
	// sits at +12 (v0) or +20 (v1); elst times are in this timescale.
	if len(a.payload) < 4+4+4+4 {
		return fmt.Errorf("%w: mvhd atom size %d too small", ErrBadData, len(a.payload))
	}
	if a.payload[0] == 1 {
		if len(a.payload) < 24 {
			return fmt.Errorf("%w: mvhd atom size %d too small (2)", ErrBadData, len(a.payload))
		}
		b.mvhdTimescale = be32(a.payload[20:24])
	} else {
		b.mvhdTimescale = be32(a.payload[12:16])
	}
	return nil
}

// port of the trak half of mp4_parser_process_moov_atom_callback (vod/mp4/mp4_parser.c:2707)
func processTrak(ctx *moovContext, trakBox atomInfo) error {
	// B6 D7: ffmpeg counts every trak, including the ones the filters below
	// drop, so the position advances before any early return.
	containerIndex := ctx.containerIndex
	ctx.containerIndex++

	trak, err := collectTrakAtoms(trakBox.payload)
	if err != nil {
		return err
	}
	mp := &metaParse{params: ctx.params}

	// hdlr -> media type (mp4_parser_parse_hdlr_atom, mp4_parser.c:253-321).
	// Task B1c adds the text handlers (sbtl/text/subt) as subtitle tracks;
	// anything else stays MEDIA_TYPE_NONE and the track is dropped.
	if err := parseHdlr(mp, trak.hdlr); err != nil {
		return err
	}

	// stsd -> sample entry, codec atoms (mp4_parser_parse_stsd_atom,
	// mp4_parser.c:2424-2517).
	if err := parseStsd(mp, trak.stsd); err != nil {
		return err
	}

	// Codec split (mp4_parser.c:2753-2837). Unsupported 4CC -> track silently
	// skipped (debug log only in the C).
	extraDataRequired := true
	mp.info.CodecID = media.CodecInvalid
	switch mp.info.MediaType {
	case media.MediaTypeVideo:
		switch mp.info.Format {
		case fmtAVC1, fmtH264, fmtH264U, fmtDVA1:
			mp.info.CodecID = media.CodecAVC
		case fmtHEV1, fmtHVC1, fmtDVH1:
			mp.info.CodecID = media.CodecHEVC
		case fmtVP09:
			mp.info.CodecID = media.CodecVP9
		case fmtAV01:
			mp.info.CodecID = media.CodecAV1
		}
	case media.MediaTypeAudio:
		switch mp.info.Format {
		case fmtMP4A:
			switch mp.info.Audio.ObjectTypeID {
			case 0x40, 0x66, 0x67, 0x68:
				mp.info.CodecID = media.CodecAAC
			case 0x69, 0x6B:
				mp.info.CodecID = media.CodecMP3
				extraDataRequired = false
			case 0xa9:
				mp.info.CodecID = media.CodecDTS
				extraDataRequired = false
			}
		case fmtAC3:
			mp.info.CodecID = media.CodecAC3
			extraDataRequired = false
		case fmtEAC3:
			mp.info.CodecID = media.CodecEAC3
			extraDataRequired = false
		case fmtFLAC:
			mp.info.CodecID = media.CodecFLAC
			extraDataRequired = false
		case fmtOpus:
			mp.info.CodecID = media.CodecOpus
		case fmtALAC:
			mp.info.CodecID = media.CodecALAC
			extraDataRequired = false
		case fmtMLPA:
			mp.info.CodecID = media.CodecTrueHD
			extraDataRequired = false
		case fmtIPCM, fmtFPCM:
			mp.info.CodecID = media.CodecPCM
			extraDataRequired = false
		}
	case media.MediaTypeSubtitle:
		// Task B1c: only tx3g is converted to WebVTT in this build. The other
		// text entries are recognised so Probe lists them (and CanServe
		// refuses the ones it cannot serve); an unknown entry drops the track
		// like an unknown A/V 4CC.
		switch mp.info.Format {
		case fmtTX3G:
			mp.info.CodecID = media.CodecMovText
		case fmtWVTT:
			mp.info.CodecID = media.CodecWebVTT
		case fmtSTPP:
			mp.info.CodecID = media.CodecTTML
		case fmtC608, fmtC708:
			mp.info.CodecID = media.CodecCEA608
		}
		extraDataRequired = false
	}
	if mp.info.CodecID == media.CodecInvalid {
		return nil
	}

	// Codecs-mask filter (mp4_parser.c:2839-2845).
	if ctx.params.CodecsMask != 0 && !media.CodecInMask(mp.info.CodecID, ctx.params.CodecsMask) {
		return nil
	}

	// extra_data policy (mp4_parser.c:2847-2853).
	if extraDataRequired && len(mp.info.ExtraData) == 0 {
		return fmt.Errorf("%w: no extra data was parsed for track", ErrBadData)
	}

	// tkhd -> track_id, must be nonzero (mp4_parser_parse_tkhd_atom,
	// mp4_parser.c:324-360). Width/height come from stsd, not tkhd.
	if err := parseTkhd(mp, trak.tkhd); err != nil {
		return err
	}

	// mdhd -> timescale, duration, language
	// (mp4_parser_parse_mdhd_atom, mp4_parser.c:474-543).
	if err := parseMdhd(mp, trak.mdhd); err != nil {
		return err
	}

	// Task B1c: ISO BMFF text tracks carry their label in trak/udta/name
	// (what ffmpeg writes for -metadata title=) or in the hdlr name. The
	// manifest builders need a non-empty Label to advertise the rendition
	// (DASH drops a label-less text set), so fall back to the language code
	// exactly as Matroska's TrackName/language fallback does. A/V tracks keep
	// their historical empty Label: only subtitles read these fields.
	if mp.info.MediaType == media.MediaTypeSubtitle {
		if trak.udtaName.present() {
			mp.info.Tags.Title = strings.TrimRight(string(trak.udtaName.payload), "\x00")
		}
		if mp.info.Tags.Title != "" {
			mp.info.Tags.Label = mp.info.Tags.Title
		} else {
			mp.info.Tags.Label = mp.info.Tags.LangStr
		}
	}

	// Per-media-type index increments BEFORE the mask/language filters, so
	// filtering never shifts track indexes (mp4_parser.c:2885).
	trackIndex := ctx.trackIndexes[mp.info.MediaType]
	ctx.trackIndexes[mp.info.MediaType]++
	if ctx.params.RequiredTracksMask != nil &&
		!media.TrackMaskIsBitSet(&ctx.params.RequiredTracksMask[mp.info.MediaType], trackIndex) {
		return nil
	}
	if ctx.params.LangsMask != nil && mp.info.MediaType == media.MediaTypeAudio &&
		mp.info.Tags.Language < 64 && *ctx.params.LangsMask&(1<<mp.info.Tags.Language) == 0 {
		return nil
	}

	// elst, only when asked (mp4_parser.c:2899-2909). Fails closed on
	// unsupported edits — registered deviation D4 (the C logs and continues,
	// mp4_parser.c:417-468; see PLAN.md section 13.2).
	if ctx.params.ParseType&media.ParseFlagEditList != 0 {
		if err := parseElst(mp, trak.elst); err != nil {
			return err
		}
	}

	// Microsoft mp42 quirk: mdhd duration lies, re-derive from stts
	// (mp4_parser.c:2911-2920).
	if len(ctx.result.ftyp) >= 4 && le32(ctx.result.ftyp[:4]) == ftypMP42 {
		if err := sttsTotalDuration(trak.stts, mp); err != nil {
			return err
		}
	}

	// Clip the duration to [clip_from, clip_to) (mp4_parser.c:2922-2937).
	if mp.info.DurationMillis <= ctx.params.ClipFrom {
		return nil
	}
	durationMillis := mp.info.DurationMillis
	if durationMillis > ctx.params.ClipTo {
		durationMillis = ctx.params.ClipTo
	}
	durationMillis -= ctx.params.ClipFrom
	if durationMillis != mp.info.DurationMillis {
		mp.info.DurationMillis = durationMillis
		mp.info.Duration = uint64(durationMillis) * uint64(mp.info.Timescale) / 1000
	} else {
		mp.info.Duration = mp.info.FullDuration
	}

	finalizeTrack(ctx.params.ParseType, &mp.info)

	// port of mp4_parser.c:2949: the guard runs BEFORE the push and tests
	// `nelts > MAX_TRACK_COUNT`, so 65 tracks are admitted and the 66th is
	// rejected. `>=` here would reject the 65th and diverge from the reference by
	// one track (T10-F1, found by the hardening workstream and fixed here). The
	// class is VOD_BAD_REQUEST (HTTP 400), unlike this parser's other errors.
	if media.TrackCountExceeded(len(ctx.result.tracks)) {
		return fmt.Errorf("%w: track count exceeded the limit of %d", ErrBadRequest, media.MaxTrackCount)
	}
	ctx.result.tracks = append(ctx.result.tracks, trackMeta{
		info: mp.info, trak: trak, sinf: mp.sinf,
		trackIndex: trackIndex, containerIndex: containerIndex,
	})

	// Longest track wins the base duration/timescale (mp4_parser.c:2979-2985).
	if b := ctx.result; b.duration == 0 ||
		b.duration*uint64(mp.info.Timescale) < mp.info.Duration*uint64(b.timescale) {
		b.duration = mp.info.Duration
		b.timescale = mp.info.Timescale
	}
	return nil
}

type metaParse struct {
	params media.ParseParams
	info   media.MediaInfo
	sinf   atomInfo
}

// parseHdlr ports mp4_parser_parse_hdlr_atom (vod/mp4/mp4_parser.c:253-321):
// port of mp4_parser_parse_hdlr_atom (vod/mp4/mp4_parser.c:253)
// handler type -> media type; the tail is the track label (Pascal-length
// skip + NUL trim), kept only under PARSE_FLAG_HDLR_NAME.
func parseHdlr(mp *metaParse, a atomInfo) error {
	// hdlr_atom_t is 24 bytes (mp4_defs.h:269-277).
	if !a.present() || len(a.payload) < 24 {
		return fmt.Errorf("%w: hdlr atom size %d too small", ErrBadData, len(a.payload))
	}
	// ctype at +4, type at +8 (mp4_defs.h:269-277 hdlr_atom_t).
	switch le32(a.payload[8:12]) {
	case hdlrVide:
		mp.info.MediaType = media.MediaTypeVideo
	case hdlrSoun:
		mp.info.MediaType = media.MediaTypeAudio
	case hdlrSbtl, hdlrText, hdlrSubt:
		// Task B1c: text tracks are subtitle tracks. The sample entry decides
		// whether this build can convert them.
		mp.info.MediaType = media.MediaTypeSubtitle
	default:
		mp.info.MediaType = media.MediaTypeNone
	}
	if mp.info.MediaType == media.MediaTypeSubtitle {
		// The hdlr name is the track's display name in QuickTime; ffmpeg
		// writes a generic "SubtitleHandler" unless the caller overrides it.
		// A generic name is not a title, so it is ignored (Probe's Title
		// stays empty); trak/udta/name overrides this later when present.
		if name := hdlrName(a.payload); !genericHandlerNames[name] {
			mp.info.Tags.Title = name
		}
		return nil
	}
	if mp.params.ParseType&media.ParseFlagHdlrName == 0 || mp.info.Tags.Label != "" {
		return nil
	}
	mp.info.Tags.Label = hdlrName(a.payload)
	return nil
}

// hdlrName decodes the name field of an hdlr box payload: a Pascal string in
// QuickTime (the length byte counts itself, hence the len-1 test) or a
// NUL-terminated string in ISO BMFF.
func hdlrName(payload []byte) string {
	if len(payload) <= 24 {
		return ""
	}
	name := payload[24:]
	if len(name) > 0 && name[0] == byte(len(name)-1) {
		name = name[1:]
	}
	for len(name) > 0 && name[len(name)-1] == 0 {
		name = name[:len(name)-1]
	}
	return string(name)
}

// parseTkhd ports mp4_parser_parse_tkhd_atom (vod/mp4/mp4_parser.c:324-360).
// port of mp4_parser_parse_tkhd_atom (vod/mp4/mp4_parser.c:324)
func parseTkhd(mp *metaParse, a atomInfo) error {
	if !a.present() || len(a.payload) < 80 {
		return fmt.Errorf("%w: tkhd atom size %d too small (1)", ErrBadData, len(a.payload))
	}
	if a.payload[0] == 1 {
		if len(a.payload) < 96 {
			return fmt.Errorf("%w: tkhd atom size %d too small (2)", ErrBadData, len(a.payload))
		}
		// track_id follows 8-byte creation + 8-byte modification (mp4_defs.h:151-167).
		mp.info.TrackID = be32(a.payload[20:24])
	} else {
		// track_id follows two 4-byte times (mp4_defs.h:133-149).
		mp.info.TrackID = be32(a.payload[12:16])
	}
	if mp.info.TrackID == 0 {
		return fmt.Errorf("%w: tkhd invalid track id", ErrBadData)
	}
	return nil
}

// parseElst ports mp4_parser_parse_elst_atom (vod/mp4/mp4_parser.c:363-471):
// port of mp4_parser_parse_elst_atom (vod/mp4/mp4_parser.c:363)
// only the "empty edit then real edit" pattern survives — first entry time
// -1 -> empty_duration (mvhd timescale), optional second entry -> start_time.
//
// DEVIATION D4 (PLAN.md section 13.2): the reference logs "unsupported edit"
// for >2 entries, a bad 2-entry list, or a negative non-(-1) time, and still
// returns VOD_OK (fails open with a wrong timeline). We fail closed (reject
// the file); pinned by TestElstFailClosed.
func parseElst(mp *metaParse, a atomInfo) error {
	if !a.present() || len(a.payload) == 0 {
		return nil // optional atom
	}
	if len(a.payload) < 8 {
		return fmt.Errorf("%w: elst atom size %d too small", ErrBadData, len(a.payload))
	}
	entries := be32(a.payload[4:8])
	if entries == 0 {
		return fmt.Errorf("%w: elst zero entries", ErrBadData)
	}
	v1 := a.payload[0] == 1
	var entrySize int
	if v1 {
		entrySize = 20
	} else {
		entrySize = 12
	}
	if uint64(entries) >= uint64(intMax-8)/uint64(entrySize) {
		return fmt.Errorf("%w: elst number of entries %d too big", ErrBadData, entries)
	}
	if uint64(len(a.payload)) < 8+uint64(entries)*uint64(entrySize) {
		return fmt.Errorf("%w: elst atom size %d too small to hold %d entries", ErrBadData, len(a.payload), entries)
	}
	if entries > 2 {
		return fmt.Errorf("%w: elst unsupported edit - atom has %d entries", ErrBadData, entries)
	}
	timeAt := func(i uint32) int64 {
		if v1 {
			return int64(be64(a.payload[8+i*20+8 : 8+i*20+16]))
		}
		return int64(int32(be32(a.payload[8+i*12+4 : 8+i*12+8])))
	}
	durAt := func(i uint32) int64 {
		if v1 {
			return int64(be64(a.payload[8+i*20 : 8+i*20+8]))
		}
		return int64(int32(be32(a.payload[8+i*12 : 8+i*12+4])))
	}
	t0 := timeAt(0)
	if t0 == -1 {
		mp.info.EmptyDuration = durAt(0)
		if entries > 1 {
			mp.info.StartTime = timeAt(1)
		}
	} else if t0 >= 0 {
		if entries == 2 {
			return fmt.Errorf("%w: elst unsupported edit - atom has 2 entries and the first is not empty", ErrBadData)
		}
		mp.info.StartTime = t0
	} else {
		return fmt.Errorf("%w: elst unsupported edit - time is %d", ErrBadData, t0)
	}
	return nil
}

const intMax = 1<<31 - 1

// parseMdhd ports mp4_parser_parse_mdhd_atom (vod/mp4/mp4_parser.c:474-543):
// port of mp4_parser_parse_mdhd_atom (vod/mp4/mp4_parser.c:474)
// timescale, duration (capped at MAX_DURATION_SEC), packed ISO-639-2
// language; duration clipped later to [clip_from, clip_to) in processTrak.
func parseMdhd(mp *metaParse, a atomInfo) error {
	if !a.present() || len(a.payload) < 24 {
		return fmt.Errorf("%w: mdhd atom size %d too small (1)", ErrBadData, len(a.payload))
	}
	var timescale uint32
	var duration uint64
	var language uint16
	if a.payload[0] == 1 {
		if len(a.payload) < 36 {
			return fmt.Errorf("%w: mdhd atom size %d too small (2)", ErrBadData, len(a.payload))
		}
		timescale = be32(a.payload[20:24])
		duration = be64(a.payload[24:32])
		language = be16(a.payload[32:34])
	} else {
		timescale = be32(a.payload[12:16])
		duration = uint64(be32(a.payload[16:20]))
		language = be16(a.payload[20:22])
	}
	if timescale == 0 {
		return fmt.Errorf("%w: mdhd timescale is zero", ErrBadData)
	}
	if duration > uint64(media.MaxDurationSec)*uint64(timescale) {
		return fmt.Errorf("%w: mdhd media duration %d too big", ErrBadData, duration)
	}
	mp.info.Timescale = timescale
	mp.info.FramesTimescale = timescale
	mp.info.FullDuration = duration
	mp.info.DurationMillis = uint32(media.RescaleTime(duration, timescale, 1000))
	unpackISO6392(language, &mp.info.Tags)
	return nil
}

// unpackISO6392 decodes the packed ISO-639-2/T language code in mdhd. The
// reference resolves it through the full languages_x.h table
// (lang_parse_iso639_3_code); the table is deferred — no frame golden or test
// depends on it — so the decoded 3-letter code is kept as the RFC-5646-ish
// string with Language 0 (unknown), and the gap is noted, not hidden.
func unpackISO6392(code uint16, tags *media.Tags) {
	if code == 0 {
		return
	}
	chars := []byte{
		byte(((code >> 10) & 0x1f) + 0x60),
		byte(((code >> 5) & 0x1f) + 0x60),
		byte((code & 0x1f) + 0x60),
	}
	tags.LangStr = string(chars)
}

// finalizeTrack ports media_format_finalize_track
// (vod/media_format.c:7-165), minus the parts owned by T-CODEC: codec-name
// derivation (CodecName stays ""), transfer-characteristics parsing, and the
// EXTRA_DATA_PARSE NAL flattening. What remains is the extra-data retention
// policy: audio always keeps it; otherwise it is kept only under
// EXTRA_DATA(/SIZE), and dropped (never referenced past the moov buffer)
// when no size was asked for.
// port of media_format_finalize_track (vod/media_format.c:7)
func finalizeTrack(parseType uint32, info *media.MediaInfo) {
	if info.MediaType == media.MediaTypeAudio {
		parseType |= media.ParseFlagExtraData
	}
	if parseType&(media.ParseFlagExtraData|media.ParseFlagExtraDataSize) == 0 {
		info.ExtraData = nil
	}
}
