// Package codec parses decoder configuration records and derives RFC 6381 codec
// names. Port of vod/codec_config.c (645 LOC) plus the transfer-characteristics
// helpers in vod/avc_parser.c / vod/hevc_parser.c and the esds/dOps walk in
// vod/mp4/mp4_parser.c:2042-2213.
//
// Why it is its own package: both demuxers need it and neither owns it. The MP4
// reader extracts avcC/hvcC/esds out of stsd (mp4_parser.c:2000-2313), the MKV
// reader passes CodecPrivate through (or synthesises dac3/dec3/dOps), and both
// must produce the same codec_id + extra_data bytes for the same source, or the
// init segment and the m3u8 CODECS string diverge from the reference.
package codec

import (
	"errors"
	"fmt"
	"sort"

	"github.com/kownip/vod/internal/media"
)

// ErrBadData is the Go spelling of VOD_BAD_DATA: the configuration record is
// truncated or structurally invalid.
var ErrBadData = errors.New("codec: bad data")

// AVCDecoderConfig is the parsed avcC record (codec_config.c:AVCDecoderConfigurationRecord).
type AVCDecoderConfig struct {
	Profile, Level          uint8
	ProfileCompat           uint8
	NALPacketSizeLength     uint32 // (nula_length_size & 3) + 1
	SPS, PPS                [][]byte
	TransferCharacteristics uint8
}

// HVCNDecoderConfig is the parsed hvcC record (bit-reader port of GPAC's
// gf_odf_hevc_cfg_read_bs; see CONTEXT.md §2.2 for the field order).
type HVCNDecoderConfig struct {
	GeneralProfileSpace, GeneralProfileIDC uint8
	GeneralTierFlag                        bool
	GeneralCompatFlags                     uint32
	ProgressiveSource                      bool
	InterlacedSource                       bool
	NonPackedConstraint                    bool
	FrameOnlyConstraint                    bool
	ConstraintIndicatorFlags               uint64 // only the lowest 44 bits used
	LevelIDC                               uint8
	NALPacketSizeLength                    uint32
	Arrays                                 map[uint8][][]byte // by NAL unit type

	// Order is the sequence in which the NAL arrays appeared in the hvcC box.
	// Go map iteration is randomised, and the reference writes these arrays in
	// box order (hevc_parser.c walks them in order), so anything that
	// concatenates NAL units - Annex-B extra data, the TS path's inlined
	// parameter sets - must iterate Order, not the map, or the output bytes
	// change from run to run. Keeping the map as well serves lookups by type.
	Order []uint8
}

// AudioSpecificConfig is the parsed esds DecSpecificDescr (codec_config.c).
//
// ObjectType is the ASC audioObjectType with the 31-escape resolved
// (codec_config_mp4a_config_parse, codec_config.c:605). ObjectTypeID is NOT
// set by ParseAudioSpecificConfig: in the C it lives in a different struct
// (media_info_t.u.audio.object_type_id) and comes from the esds DecConfig
// descriptor (0x40 for AAC, mp4_parser.c:2094) or is fixed by the MKV reader
// (0x40 for A_AAC, 0x69/0x6B for MP3, mkv_format.c:922-935). The demuxer
// assigns it after the esds walk.
type AudioSpecificConfig struct {
	ObjectTypeID uint8 // from the esds DecConfig descriptor, set by the demuxer
	ObjectType   uint8 // ASC audioObjectType, 31 => escape, 32+next 6 bits
	SampleRate   uint32
	Channels     uint16
}

// aacSampleRates is the MPEG-4 Audio sampling-frequency table indexed by the
// 4-bit sample_rate_index. Index 15 means the rate follows explicitly in 24
// bits; 13 and 14 are reserved.
var aacSampleRates = [13]uint32{
	96000, 88200, 64000, 48000, 44100, 32000,
	24000, 22050, 16000, 12000, 11025, 8000, 7350,
}

// aacChannelCounts and aacChannelLayouts are indexed by the 4-bit
// channel_configuration (codec_config.c:14-34).
var aacChannelCounts = [8]uint16{0, 1, 2, 3, 4, 5, 6, 8}

var aacChannelLayouts = [8]uint64{
	0,
	ChLayoutMono,
	ChLayoutStereo,
	ChLayoutSurround,
	ChLayout4Point0,
	ChLayout5Point0Back,
	ChLayout5Point1Back,
	ChLayout7Point1WideBack,
}

// Channel layout bits, aligned with ffmpeg AV_CH_* (vod/media_format.h:86-119).
const (
	ChFrontLeft           uint64 = 0x00000001
	ChFrontRight          uint64 = 0x00000002
	ChFrontCenter         uint64 = 0x00000004
	ChLowFrequency        uint64 = 0x00000008
	ChBackLeft            uint64 = 0x00000010
	ChBackRight           uint64 = 0x00000020
	ChFrontLeftOfCenter   uint64 = 0x00000040
	ChFrontRightOfCenter  uint64 = 0x00000080
	ChBackCenter          uint64 = 0x00000100
	ChSideLeft            uint64 = 0x00000200
	ChSideRight           uint64 = 0x00000400
	ChTopCenter           uint64 = 0x00000800
	ChTopFrontLeft        uint64 = 0x00001000
	ChTopFrontCenter      uint64 = 0x00002000
	ChTopFrontRight       uint64 = 0x00004000
	ChTopBackLeft         uint64 = 0x00008000
	ChTopBackCenter       uint64 = 0x00010000
	ChTopBackRight        uint64 = 0x00020000
	ChWideLeft            uint64 = 0x0000000080000000
	ChWideRight           uint64 = 0x0000000100000000
	ChSurroundDirectLeft  uint64 = 0x0000000200000000
	ChSurroundDirectRight uint64 = 0x0000000400000000
	ChLowFrequency2       uint64 = 0x0000000800000000
)

// Channel layout composites (vod/media_format.h:110-119).
const (
	ChLayoutMono            = ChFrontCenter
	ChLayoutStereo          = ChFrontLeft | ChFrontRight
	ChLayoutSurround        = ChLayoutStereo | ChFrontCenter
	ChLayout2_1             = ChLayoutStereo | ChBackCenter
	ChLayout4Point0         = ChLayoutSurround | ChBackCenter
	ChLayout2_2             = ChLayoutStereo | ChSideLeft | ChSideRight
	ChLayout5Point0         = ChLayoutSurround | ChSideLeft | ChSideRight
	ChLayout5Point0Back     = ChLayoutSurround | ChBackLeft | ChBackRight
	ChLayout5Point1Back     = ChLayout5Point0Back | ChLowFrequency
	ChLayout7Point1WideBack = ChLayout5Point1Back | ChFrontLeftOfCenter | ChFrontRightOfCenter
)

// ChannelLayoutName names a channel-layout bitmask the way ffprobe does
// ("mono", "stereo", "5.1", ...). It returns "" for a zero or unknown mask, so
// callers can fall back to the channel count.
func ChannelLayoutName(layout uint64) string {
	switch layout {
	case ChLayoutMono:
		return "mono"
	case ChLayoutStereo:
		return "stereo"
	case ChLayoutSurround:
		return "3.0"
	case ChLayout2_1:
		return "2.1"
	case ChLayout4Point0:
		return "4.0"
	case ChLayout2_2:
		return "quad(side)"
	case ChLayout5Point0:
		return "5.0"
	case ChLayout5Point0Back:
		return "5.0(back)"
	case ChLayout5Point1Back:
		return "5.1"
	case ChLayout7Point1WideBack:
		return "7.1"
	}
	return ""
}

// AACChannels maps an ASC channel_configuration to count and layout.
// Configurations >= 8 leave both zero, matching the C which only assigns when
// channel_config < 8 (codec_config.c:634).
func AACChannels(channelConfig uint8) (count uint16, layout uint64) {
	if channelConfig < 8 {
		return aacChannelCounts[channelConfig], aacChannelLayouts[channelConfig]
	}
	return 0, 0
}

// acmodChannelLayouts maps the (acmod, lfeon) pair plus dependent-substream
// channel locations to a layout bitmask
// (mp4_parser_get_ac3_channel_layout, mp4_parser.c:2124).
func acmodChannelLayout(acmod, lfeon uint8, chanLoc uint16) uint64 {
	acmodTable := [8]uint64{
		ChLayoutStereo,
		ChLayoutMono,
		ChLayoutStereo,
		ChLayoutSurround,
		ChLayout2_1,
		ChLayout4Point0,
		ChLayout2_2,
		ChLayout5Point0,
	}
	lfeTable := [2]uint64{0, ChLowFrequency}
	chanLocTable := [9]uint64{
		ChFrontLeftOfCenter | ChFrontRightOfCenter,
		ChBackLeft | ChBackRight,
		ChBackCenter,
		ChTopCenter,
		ChSurroundDirectLeft | ChSurroundDirectRight,
		ChWideLeft | ChWideRight,
		ChTopFrontLeft | ChTopFrontRight,
		ChTopFrontCenter,
		ChLowFrequency2,
	}
	var result uint64
	if acmod < 8 {
		result = acmodTable[acmod]
	}
	if lfeon < 2 {
		result |= lfeTable[lfeon]
	}
	for i := range chanLocTable {
		if chanLoc&(1<<uint(i)) != 0 {
			result |= chanLocTable[i]
		}
	}
	return result
}

// popcount64 ports vod_get_number_of_set_bits64 (vod/common.c).
func popcount64(v uint64) uint16 {
	var n uint16
	for ; v != 0; v &= v - 1 {
		n++
	}
	return n
}

// ChannelsFromDAC3 derives channel count and layout from a dac3 box payload
// (mp4_parser_parse_audio_atoms, mp4_parser.c:2238-2251). A payload of 1 byte
// or less leaves both zero: the C returns VOD_OK without assigning anything.
func ChannelsFromDAC3(payload []byte) (channels uint16, layout uint64) {
	if len(payload) <= 1 {
		return 0, 0
	}
	acmod := (payload[1] >> 3) & 0x7
	lfeon := (payload[1] >> 2) & 0x1
	layout = acmodChannelLayout(acmod, lfeon, 0)
	return popcount64(layout), layout
}

// ChannelsFromDEC3 derives channel count and layout from a dec3 box payload
// (mp4_parser.c:2253-2280). A payload of 3 bytes or less leaves both zero.
func ChannelsFromDEC3(payload []byte) (channels uint16, layout uint64) {
	if len(payload) <= 3 {
		return 0, 0
	}
	acmod := (payload[3] >> 1) & 0x7
	lfeon := payload[3] & 0x1
	var chanLoc uint16
	if len(payload) > 5 && (payload[4]>>1)&0xf != 0 { // num_dep_sub
		chanLoc = uint16(payload[4]&0x1)<<8 | uint16(payload[5])
	}
	layout = acmodChannelLayout(acmod, lfeon, chanLoc)
	return popcount64(layout), layout
}

// bitReader is a port of bit_reader_state_t (vod/bit_read_stream.h:8-12).
// Reads past the end set eof and return zero bits, exactly like
// read_stream_get_byte (vod/read_stream.h:27-36).
type bitReader struct {
	data     []byte
	pos      int // next byte to load
	cur      byte
	bitsLeft int // bits remaining in cur; <=0 means load a new byte
	eof      bool
}

func newBitReader(data []byte) *bitReader {
	return &bitReader{data: data}
}

func (r *bitReader) getOne() uint32 {
	if r.bitsLeft <= 0 {
		if r.pos >= len(r.data) {
			r.eof = true
			r.cur = 0
		} else {
			r.cur = r.data[r.pos]
			r.pos++
		}
		r.bitsLeft = 8
	}
	r.bitsLeft--
	return uint32((r.cur >> uint(r.bitsLeft)) & 1)
}

// get reads count bits, MSB first (bit_read_stream_get, bit_read_stream.h:58).
func (r *bitReader) get(count int) uint32 {
	var result uint32
	for ; count > 0; count-- {
		result = (result << 1) | r.getOne()
	}
	return result
}

// getLong reads count bits into a uint64
// (bit_read_stream_get_long, bit_read_stream.h:77).
func (r *bitReader) getLong(count int) uint64 {
	var result uint64
	for ; count > 0; count-- {
		result = (result << 1) | uint64(r.getOne())
	}
	return result
}

// skip advances count bits (bit_read_stream_skip, bit_read_stream.h:42).
func (r *bitReader) skip(count int) {
	for ; count > 0; count-- {
		r.getOne()
	}
}

// getUE reads an unsigned Exp-Golomb code
// (bit_read_stream_get_unsigned_exp, vod/avc_hevc_parser.h:32).
func (r *bitReader) getUE() uint32 {
	var zeros int
	for r.getOne() == 0 && !r.eof {
		zeros++
	}
	return (1 << uint(zeros)) - 1 + r.get(zeros)
}

// skipUE skips an unsigned Exp-Golomb code.
func (r *bitReader) skipUE() {
	var zeros int
	for r.getOne() == 0 && !r.eof {
		zeros++
	}
	r.skip(zeros)
}

// getSE reads a signed Exp-Golomb code
// (bit_read_stream_get_signed_exp, vod/avc_hevc_parser.h:42).
func (r *bitReader) getSE() int32 {
	v := int32(r.getUE())
	if v > 0 {
		if v&1 != 0 {
			v = (v + 1) / 2
		} else {
			v = -(v / 2)
		}
	}
	return v
}

// skipSE skips a signed Exp-Golomb code.
func (r *bitReader) skipSE() {
	r.getSE()
}

// bytePos returns the offset of the first unread byte: if bits remain in the
// current byte, that byte is only partially consumed, so the caller's
// end-of-header lands one byte back. This mirrors
// `*end_pos = reader.stream.cur_pos + (reader.cur_bit >= 0 ? 1 : 0)`
// (codec_config.c:204-207): cur_pos there already points past the loaded
// byte, so end = pos when byte-aligned.
func (r *bitReader) bytePos() int {
	return r.pos
}

// emulationPreventionDecode strips 0x03 emulation-prevention bytes, port of
// avc_hevc_parser_emulation_prevention_decode (vod/avc_hevc_parser.c:92).
// When the buffer needs no stripping the input is used as-is (zero copy,
// same as the C which inits the reader directly on the buffer).
func emulationPreventionDecode(buf []byte) []byte {
	limit := len(buf) - 2
	needsStrip := false
	for i := 0; i < limit; i++ {
		if buf[i] == 0 && buf[i+1] == 0 && buf[i+2] == 3 {
			needsStrip = true
			break
		}
	}
	if !needsStrip {
		return buf
	}
	out := make([]byte, 0, len(buf))
	i := 0
	for i < limit {
		if buf[i] == 0 && buf[i+1] == 0 && buf[i+2] == 3 {
			out = append(out, 0, 0)
			i += 3
		} else {
			out = append(out, buf[i])
			i++
		}
	}
	out = append(out, buf[i:]...)
	return out
}

// rbspTrailingBits ports avc_hevc_parser_rbsp_trailing_bits
// (vod/avc_hevc_parser.c:3): a one bit followed by zero bits to end of data.
func rbspTrailingBits(r *bitReader) bool {
	if r.eof {
		return false
	}
	if r.getOne() != 1 {
		return false
	}
	for !r.eof {
		if r.getOne() != 0 {
			return false
		}
	}
	return true
}

// ParseAVCC parses an avcC record (codec_config_avcc_get_nal_units,
// vod/codec_config.c:37). data is the avcC box payload: a 5-byte header
// (version, profile, compatibility, level, nula_length_size) followed by the
// SPS array then the PPS array, each a count byte (low 5 bits) of BE16-sized
// units.
func ParseAVCC(data []byte) (*AVCDecoderConfig, error) {
	if len(data) < 5 { // sizeof(avcc_config_t), codec_config.c:54
		return nil, fmt.Errorf("%w: avcC size %d too small", ErrBadData, len(data))
	}
	cfg := &AVCDecoderConfig{
		Profile:             data[1],
		ProfileCompat:       data[2],
		Level:               data[3],
		NALPacketSizeLength: uint32(data[4]&0x3) + 1,
	}
	cur := data[5:]
	for i := 0; i < 2; i++ { // once for SPS, once for PPS
		if len(cur) < 1 {
			return nil, fmt.Errorf("%w: avcC overflow while reading unit count", ErrBadData)
		}
		count := int(cur[0] & 0x1f)
		cur = cur[1:]
		for ; count > 0; count-- {
			if len(cur) < 2 {
				return nil, fmt.Errorf("%w: avcC overflow while reading unit size", ErrBadData)
			}
			size := int(cur[0])<<8 | int(cur[1])
			cur = cur[2:]
			if len(cur) < size {
				return nil, fmt.Errorf("%w: avcC unit size %d overflows buffer", ErrBadData, size)
			}
			unit := append([]byte(nil), cur[:size]...)
			cur = cur[size:]
			if i == 0 {
				cfg.SPS = append(cfg.SPS, unit)
			} else {
				cfg.PPS = append(cfg.PPS, unit)
			}
		}
	}
	return cfg, nil
}

// ParseHVCC parses an hvcC record: the fixed bit-reader header (port of
// codec_config_hevc_config_parse, codec_config.c:146, itself from GPAC's
// gf_odf_hevc_cfg_read_bs) followed by the NAL-unit arrays
// (codec_config_hevc_get_nal_units, codec_config.c:213).
// data is the hvcC box payload. The bit order is MSB-first; the header is
// exactly 22 bytes (176 bits), so the arrays start byte-aligned.
func ParseHVCC(data []byte) (*HVCNDecoderConfig, error) {
	r := newBitReader(data)
	cfg := &HVCNDecoderConfig{}
	_ = r.get(8) // configurationVersion
	cfg.GeneralProfileSpace = uint8(r.get(2))
	tier := r.getOne()
	cfg.GeneralTierFlag = tier != 0
	cfg.GeneralProfileIDC = uint8(r.get(5))
	cfg.GeneralCompatFlags = r.get(32)
	cfg.ProgressiveSource = r.getOne() != 0
	cfg.InterlacedSource = r.getOne() != 0
	cfg.NonPackedConstraint = r.getOne() != 0
	cfg.FrameOnlyConstraint = r.getOne() != 0
	cfg.ConstraintIndicatorFlags = r.getLong(44) // only lowest 44 bits used
	cfg.LevelIDC = uint8(r.get(8))
	r.skip(4)
	_ = r.get(12) // min_spatial_segmentation_idc
	r.skip(6)
	_ = r.get(2) // parallelismType
	r.skip(6)
	_ = r.get(2) // chromaFormat
	r.skip(5)
	_ = r.get(3) // luma_bit_depth_minus8
	r.skip(5)
	_ = r.get(3)   // chroma_bit_depth_minus8
	_ = r.get(16)  // avgFrameRate
	_ = r.get(2)   // constantFrameRate
	_ = r.get(3)   // numTemporalLayers
	_ = r.getOne() // temporalIdNested
	cfg.NALPacketSizeLength = r.get(2) + 1

	if r.eof {
		return nil, fmt.Errorf("%w: hvcC overflow while parsing config", ErrBadData)
	}
	start := r.bytePos()

	if start >= len(data) {
		return nil, fmt.Errorf("%w: hvcC overflow while reading type count", ErrBadData)
	}
	cfg.Arrays = make(map[uint8][][]byte)
	cur := data[start:]
	typeCount := int(cur[0])
	cur = cur[1:]
	for ; typeCount > 0; typeCount-- {
		if len(cur) < 3 {
			return nil, fmt.Errorf("%w: hvcC overflow while reading type header", ErrBadData)
		}
		// Array header byte: 1 bit array_completeness, 1 bit reserved, 6 bit
		// NAL_unit_type. (The (b>>1)&0x3f mask in hevc_parser.c applies to
		// the NAL unit's own 2-byte header, read later; here the type sits
		// in the low 6 bits.)
		nalType := cur[0] & 0x3f
		cfg.Order = append(cfg.Order, nalType)
		count := int(cur[1])<<8 | int(cur[2])
		cur = cur[3:]
		for ; count > 0; count-- {
			if len(cur) < 2 {
				return nil, fmt.Errorf("%w: hvcC overflow while reading unit size", ErrBadData)
			}
			size := int(cur[0])<<8 | int(cur[1])
			cur = cur[2:]
			if len(cur) < size {
				return nil, fmt.Errorf("%w: hvcC unit overflows buffer", ErrBadData)
			}
			cfg.Arrays[nalType] = append(cfg.Arrays[nalType], append([]byte(nil), cur[:size]...))
			cur = cur[size:]
		}
	}
	return cfg, nil
}

// NALUnitsToAnnexB flattens the avcC SPS/PPS arrays into a single
// 4-byte-length-prefixed stream, which is what the reference uses as
// extra_data when PARSE_FLAG_EXTRA_DATA_PARSE is set
// (codec_config_avcc_get_nal_units, codec_config.c:37).
//
// Byte-order note: the C writes `*((uint32_t*)p) = 0x01000000`, which on a
// little-endian host emits the bytes 00 00 00 01.
func NALUnitsToAnnexB(cfg *AVCDecoderConfig) []byte {
	var out []byte
	for _, arr := range [][][]byte{cfg.SPS, cfg.PPS} {
		for _, unit := range arr {
			out = append(out, 0x00, 0x00, 0x00, 0x01)
			out = append(out, unit...)
		}
	}
	return out
}

// HVCCNALUnits flattens the hvcC NAL arrays the same way
// (codec_config_hevc_get_nal_units, codec_config.c:213). Map iteration order
// is randomised in Go; callers that need deterministic output must sort the
// keys. The reference walks the arrays in box order.
func HVCCNALUnits(cfg *HVCNDecoderConfig) []byte {
	var out []byte
	for _, nalType := range hvccOrder(cfg) {
		for _, unit := range cfg.Arrays[nalType] {
			out = append(out, 0x00, 0x00, 0x00, 0x01)
			out = append(out, unit...)
		}
	}
	return out
}

// hvccOrder returns the NAL array types in a deterministic order: box order when
// the parser recorded it, otherwise sorted keys (synthetic configs built by
// tests). Never map order — that is randomised per iteration.
func hvccOrder(cfg *HVCNDecoderConfig) []uint8 {
	if len(cfg.Order) > 0 {
		return cfg.Order
	}
	keys := make([]int, 0, len(cfg.Arrays))
	for k := range cfg.Arrays {
		keys = append(keys, int(k))
	}
	sort.Ints(keys)
	out := make([]uint8, 0, len(keys))
	for _, k := range keys {
		out = append(out, uint8(k))
	}
	return out
}

// ParseAudioSpecificConfig parses an AudioSpecificConfig blob
// (codec_config_mp4a_config_parse, codec_config.c:605): 5-bit object type
// (31 => escape, 32 + next 6 bits), 4-bit sample-rate index (15 => explicit
// 24-bit rate), 4-bit channel configuration.
func ParseAudioSpecificConfig(data []byte) (*AudioSpecificConfig, error) {
	r := newBitReader(data)
	cfg := &AudioSpecificConfig{}
	cfg.ObjectType = uint8(r.get(5))
	if cfg.ObjectType == 31 { // AOT_ESCAPE, codec_config.c:12
		cfg.ObjectType = uint8(32 + r.get(6))
	}
	sampleRateIndex := r.get(4)
	if sampleRateIndex == 0x0f {
		cfg.SampleRate = r.get(24)
	} else if sampleRateIndex < uint32(len(aacSampleRates)) {
		cfg.SampleRate = aacSampleRates[sampleRateIndex]
	} else {
		return nil, fmt.Errorf("%w: reserved sample rate index %d", ErrBadData, sampleRateIndex)
	}
	channelConfig := uint8(r.get(4))
	if r.eof {
		return nil, fmt.Errorf("%w: truncated AudioSpecificConfig", ErrBadData)
	}
	if channelConfig < uint8(len(aacChannelCounts)) {
		cfg.Channels = aacChannelCounts[channelConfig]
	}
	return cfg, nil
}

// esds descriptor tags (ffmpeg names, vod/mp4/mp4_defs.h:95-100).
const (
	esDescrTag          = 0x03
	decConfigDescrTag   = 0x04
	decSpecificDescrTag = 0x05
)

// esdsReader is the Go spelling of simple_read_stream_t
// (vod/read_stream.h:20): reads return zeros past the end, but unlike the C
// this walker treats truncation as an error (fail closed).
type esdsReader struct {
	data []byte
	pos  int
}

func (s *esdsReader) byte() (byte, error) {
	if s.pos >= len(s.data) {
		return 0, fmt.Errorf("%w: esds truncated", ErrBadData)
	}
	b := s.data[s.pos]
	s.pos++
	return b, nil
}

func (s *esdsReader) skip(n int) error {
	if s.pos+n > len(s.data) {
		s.pos = len(s.data)
		return fmt.Errorf("%w: esds truncated", ErrBadData)
	}
	s.pos += n
	return nil
}

// readDescriptorLength ports mp4_parser_read_descriptor_length
// (mp4_parser.c:2042, from ffmpeg's ff_mp4_read_descr_len): up to 4 bytes,
// 7 payload bits each, high bit means continue.
func (s *esdsReader) readDescriptorLength() (int, error) {
	length := 0
	for count := 4; count > 0; count-- {
		c, err := s.byte()
		if err != nil {
			return 0, err
		}
		length = (length << 7) | int(c&0x7f)
		if c&0x80 == 0 {
			break
		}
	}
	return length, nil
}

// readDescriptor ports mp4_parser_read_descriptor (mp4_parser.c:2059, from
// ffmpeg's ff_mp4_read_descr): one tag byte followed by the varint length.
func (s *esdsReader) readDescriptor() (tag int, length int, err error) {
	var c byte
	if c, err = s.byte(); err != nil {
		return 0, 0, err
	}
	tag = int(c)
	if length, err = s.readDescriptorLength(); err != nil {
		return 0, 0, err
	}
	return tag, length, nil
}

// ParseESDS walks an esds box payload (mp4_parser_parse_audio_atoms,
// mp4_parser.c:2235-2311, itself from ffmpeg's ff_mp4_read_dec_config_descr):
// skip version/flags, optional ES descriptor (tag 3, with its
// stream-dependence/URL/OCR flags), DecoderConfig descriptor (tag 4, carrying
// the object_type_id and bitrate), and DecSpecific descriptor (tag 5, the
// AudioSpecificConfig bytes).
//
// data is the full esds box payload including the 4-byte version/flags.
// It returns the object_type_id, the raw AudioSpecificConfig bytes (nil when
// the box carries no DecSpecific descriptor), and the average bitrate.
// A truncated box is an error.
func ParseESDS(data []byte) (objectTypeID uint8, asc []byte, bitrate uint32, err error) {
	s := &esdsReader{data: data}
	if err = s.skip(4); err != nil { // version + flags
		return 0, nil, 0, err
	}
	var tag int
	if tag, _, err = s.readDescriptor(); err != nil {
		return 0, nil, 0, err
	}
	if tag == esDescrTag {
		// mp4_parser_parse_es_descriptor, mp4_parser.c:2066
		if err = s.skip(2); err != nil { // ES_ID
			return 0, nil, 0, err
		}
		var flags byte
		if flags, err = s.byte(); err != nil {
			return 0, nil, 0, err
		}
		if flags&0x80 != 0 { // streamDependenceFlag
			if err = s.skip(2); err != nil {
				return 0, nil, 0, err
			}
		}
		if flags&0x40 != 0 { // URL_Flag
			var urlLen byte
			if urlLen, err = s.byte(); err != nil {
				return 0, nil, 0, err
			}
			if err = s.skip(int(urlLen)); err != nil {
				return 0, nil, 0, err
			}
		}
		if flags&0x20 != 0 { // OCRstreamFlag
			if err = s.skip(2); err != nil {
				return 0, nil, 0, err
			}
		}
	} else {
		if err = s.skip(2); err != nil { // ID
			return 0, nil, 0, err
		}
	}
	if tag, _, err = s.readDescriptor(); err != nil {
		return 0, nil, 0, err
	}
	if tag != decConfigDescrTag {
		return 0, nil, 0, nil
	}
	// mp4_parser_read_config_descriptor, mp4_parser.c:2088
	var ot byte
	if ot, err = s.byte(); err != nil {
		return 0, nil, 0, err
	}
	objectTypeID = ot
	// stream_type(1) + buffer_size(3) + max_bitrate(4)
	if err = s.skip(1 + 3 + 4); err != nil {
		return 0, nil, 0, err
	}
	if s.pos+4 > len(s.data) {
		return 0, nil, 0, fmt.Errorf("%w: esds truncated", ErrBadData)
	}
	bitrate = uint32(s.data[s.pos])<<24 | uint32(s.data[s.pos+1])<<16 |
		uint32(s.data[s.pos+2])<<8 | uint32(s.data[s.pos+3])
	s.pos += 4
	var specificLen int
	if tag, specificLen, err = s.readDescriptor(); err != nil {
		return 0, nil, 0, err
	}
	if tag == decSpecificDescrTag {
		if specificLen > len(s.data)-s.pos {
			return 0, nil, 0, fmt.Errorf("%w: esds DecSpecific length %d too big", ErrBadData, specificLen)
		}
		asc = append([]byte(nil), s.data[s.pos:s.pos+specificLen]...)
	}
	return objectTypeID, asc, bitrate, nil
}

// OpusHeadFromDOps converts an MP4 dOps box payload into the OpusHead blob
// the MKV path uses (mp4_parser_parse_dops_atom, mp4_parser.c:2171-2213),
// and returns the codec delay in nanoseconds:
// initial_padding * 1e9 / 48000.
//
// Byte order matters: the dOps fields are big-endian in the file; the
// OpusHead fields are little-endian, so each field is byte-swapped
// (write_swap16/32, mp4_parser.c:35-47), not copied. The OpusHead version is
// hardcoded to 1, not taken from the box. data is the dOps payload without
// any version/flags header (dOps is not a full box).
func OpusHeadFromDOps(dops []byte) (head []byte, codecDelay uint64, err error) {
	if len(dops) < 11 {
		return nil, 0, fmt.Errorf("%w: dOps size %d too small", ErrBadData, len(dops))
	}
	version, channels := dops[0], dops[1]
	initialPadding, sampleRate, gain, mappingFamily := dops[2:4], dops[4:8], dops[8:10], dops[10]
	head = make([]byte, 0, 19) // sizeof(opus_extra_data_t), mp4_parser.c:143-151
	head = append(head, 'O', 'p', 'u', 's', 'H', 'e', 'a', 'd')
	head = append(head, 1) // version, hardcoded (mp4_parser.c:2193)
	head = append(head, channels)
	head = append(head, initialPadding[1], initialPadding[0])                       // write_swap16
	head = append(head, sampleRate[3], sampleRate[2], sampleRate[1], sampleRate[0]) // write_swap32
	head = append(head, gain[1], gain[0])                                           // write_swap16
	head = append(head, 0)
	if len(head) != 19 {
		return nil, 0, fmt.Errorf("%w: invalid OpusHead length %d", ErrBadData, len(head))
	}
	_ = version
	_ = mappingFamily
	codecDelay = uint64(uint16(initialPadding[0])<<8|uint16(initialPadding[1])) * 1000000000 / 48000
	return head, codecDelay, nil
}

// format4CC renders a media_info.format word as its 4 ASCII bytes. The MP4
// 4CC is read little-endian (mp4_parser.c:2470 parse_le32), so the first
// character sits in the low byte; the C prints the word with %*s which emits
// the bytes in memory order.
func format4CC(format uint32) string {
	return string([]byte{byte(format), byte(format >> 8), byte(format >> 16), byte(format >> 24)})
}

// flipBits32 ports codec_config_flip_bits_32 (codec_config.c:366): reverses
// the bit order of the hvcC general_profile_compatibility_flags for the
// RFC 6381 name.
func flipBits32(n uint32) uint32 {
	var res uint32
	for i := 0; i < 32; i++ {
		res <<= 1
		res |= n & 1
		n >>= 1
	}
	return res
}

// hevcCodecName builds the hvc1 RFC 6381 name from a parsed hvcC header
// (codec_config_get_hevc_codec_name, codec_config.c:380):
// hvc1.[A]P.C.H.L.C[.C...] — profile space letter, decimal profile,
// hex compatibility (bit-flipped), tier letter + decimal level, then the
// constraint bytes: one byte holding progressive/interlaced/non-packed/
// frame-only plus the top 4 constraint bits, followed by the remaining
// constraint bytes high-to-low, trailing all-zero bytes omitted.
func hevcCodecName(format uint32, cfg *HVCNDecoderConfig) string {
	profileSpace := ""
	if cfg.GeneralProfileSpace > 0 {
		profileSpace = string([]byte{'A' + cfg.GeneralProfileSpace - 1})
	}
	tier := 'L'
	if cfg.GeneralTierFlag {
		tier = 'H'
	}
	c := cfg.ConstraintIndicatorFlags >> 40
	var cb byte
	if cfg.ProgressiveSource {
		cb |= 1 << 7
	}
	if cfg.InterlacedSource {
		cb |= 1 << 6
	}
	if cfg.NonPackedConstraint {
		cb |= 1 << 5
	}
	if cfg.FrameOnlyConstraint {
		cb |= 1 << 4
	}
	cb |= byte(c)
	name := fmt.Sprintf("%s.%s%d.%x.%c%d.%02x",
		format4CC(format), profileSpace, cfg.GeneralProfileIDC,
		flipBits32(cfg.GeneralCompatFlags), tier, cfg.LevelIDC, cb)
	for shift := 32; shift >= 0; shift -= 8 {
		if cfg.ConstraintIndicatorFlags&((uint64(1)<<uint(shift+8))-1) == 0 {
			break
		}
		name += fmt.Sprintf(".%02x", byte(cfg.ConstraintIndicatorFlags>>uint(shift))&0xff)
	}
	return name
}

// avcCodecName ports codec_config_get_avc_codec_name (codec_config.c:339):
// avc1.PPCCLL with profile, compatibility and level in lowercase hex.
func avcCodecName(format uint32, profile, compat, level uint8) string {
	return fmt.Sprintf("%s.%02x%02x%02x", format4CC(format), profile, compat, level)
}

// av1CodecName ports codec_config_get_av1_codec_name (codec_config.c:431):
// av01.P.LL{T}.BB from the av1C payload (marker 1 bit must be 1, version 7
// bits must be 1).
func av1CodecName(format uint32, extraData []byte) (string, error) {
	r := newBitReader(extraData)
	if r.get(1) != 1 {
		return "", fmt.Errorf("%w: av1C invalid marker", ErrBadData)
	}
	if r.get(7) != 1 {
		return "", fmt.Errorf("%w: av1C invalid version", ErrBadData)
	}
	profile := r.get(3)
	level := r.get(5)
	tier := r.getOne()
	highBitdepth := r.getOne()
	twelveBit := r.getOne()
	if r.eof {
		return "", fmt.Errorf("%w: av1C truncated", ErrBadData)
	}
	var bitDepth uint32 = 8
	if twelveBit != 0 {
		bitDepth = 12
	} else if highBitdepth != 0 {
		bitDepth = 10
	}
	tierChar := 'M'
	if tier != 0 {
		tierChar = 'H'
	}
	return fmt.Sprintf("%s.%d.%02d%c.%02d", format4CC(format), profile, level, tierChar, bitDepth), nil
}

// doviCodecName ports codec_config_get_dovi_codec_name (codec_config.c:492):
// e.g. dvh1.05.09 with decimal profile and level.
func doviCodecName(format uint32, profile, level uint8) string {
	return fmt.Sprintf("%s.%02d.%02d", format4CC(format), profile, level)
}

// mp4aCodecName ports codec_config_get_mp4a_codec_name (codec_config.c:549):
// mp4a.40.<srIdx> when AudioSpecificConfig bytes are present (the index is
// the top 5 bits of the first ASC byte), else mp4a.40.
func mp4aCodecName(format uint32, objectTypeID uint8, extraData []byte) string {
	if len(extraData) > 0 {
		return fmt.Sprintf("%s.%02x.%d", format4CC(format), objectTypeID, (extraData[0]&0xF8)>>3)
	}
	return fmt.Sprintf("%s.%02x", format4CC(format), objectTypeID)
}

// CodecName returns the RFC 6381 name used in CODECS="..." and codecs="...",
// e.g. "avc1.64001f", "hvc1.1.6.L93.B0", "mp4a.40.2", "ac-3", "opus".
// See CONTEXT.md §2.2 and codec_config_get_video/audio_codec_name
// (codec_config.c:512-602).
//
// cfg carries a pre-parsed config to avoid re-parsing: *AVCDecoderConfig for
// AVC, *HVCNDecoderConfig for HEVC. When nil (or of unexpected type) the name
// is derived from info.ExtraData, which must then hold the raw avcC/hvcC
// bytes — exactly what the C reads (it never uses the flattened NAL form for
// names; media_format_finalize_track computes the name before EXTRA_DATA_PARSE
// flattening, media_format.c:76-137).
func CodecName(info *media.MediaInfo, cfg any) string {
	switch info.MediaType {
	case media.MediaTypeVideo:
		switch info.CodecID {
		case media.CodecAVC:
			if info.Format == formatDVA1 {
				return doviCodecName(info.Format, info.Video.DoviProfile, info.Video.DoviLevel)
			}
			if c, ok := cfg.(*AVCDecoderConfig); ok && c != nil {
				return avcCodecName(info.Format, c.Profile, c.ProfileCompat, c.Level)
			}
			if len(info.ExtraData) < 5 {
				return ""
			}
			return avcCodecName(info.Format, info.ExtraData[1], info.ExtraData[2], info.ExtraData[3])
		case media.CodecHEVC:
			if info.Format == formatDVH1 {
				return doviCodecName(info.Format, info.Video.DoviProfile, info.Video.DoviLevel)
			}
			if c, ok := cfg.(*HVCNDecoderConfig); ok && c != nil {
				return hevcCodecName(info.Format, c)
			}
			parsed, err := ParseHVCC(info.ExtraData)
			if err != nil {
				return ""
			}
			return hevcCodecName(info.Format, parsed)
		case media.CodecVP8:
			return "vp8"
		case media.CodecVP9:
			return "vp9"
		case media.CodecAV1:
			name, err := av1CodecName(info.Format, info.ExtraData)
			if err != nil {
				return ""
			}
			return name
		}
	case media.MediaTypeAudio:
		switch info.CodecID {
		case media.CodecVorbis:
			return "vorbis"
		case media.CodecOpus:
			return "opus"
		case media.CodecAC3:
			return "ac-3"
		case media.CodecEAC3:
			return "ec-3"
		case media.CodecFLAC:
			return "fLaC"
		default:
			var objectTypeID uint8
			if info.Audio != nil {
				objectTypeID = info.Audio.ObjectTypeID
			}
			return mp4aCodecName(info.Format, objectTypeID, info.ExtraData)
		}
	}
	return ""
}

// TrackName is the short codec name ffprobe reports ("h264", "aac", "hevc"),
// which the public Probe DTO calls CodecName. It is deliberately separate
// from CodecName above: that returns the RFC 6381 string ("avc1.42c01e",
// "mp4a.40.2") whose internal media.MediaInfo field is confusingly also named
// CodecName.
func TrackName(id media.CodecID) string {
	switch id {
	case media.CodecAVC:
		return "h264"
	case media.CodecHEVC:
		return "hevc"
	case media.CodecVP8:
		return "vp8"
	case media.CodecVP9:
		return "vp9"
	case media.CodecAV1:
		return "av1"
	case media.CodecAAC:
		return "aac"
	case media.CodecAC3:
		return "ac3"
	case media.CodecEAC3:
		return "eac3"
	case media.CodecMP3:
		return "mp3"
	case media.CodecDTS:
		return "dts"
	case media.CodecVorbis:
		return "vorbis"
	case media.CodecOpus:
		return "opus"
	case media.CodecFLAC:
		return "flac"
	case media.CodecTrueHD:
		return "truehd"
	case media.CodecPCM:
		return "pcm"
	case media.CodecALAC:
		return "alac"
	case media.CodecMP2:
		return "mp2"
	case media.CodecWebVTT:
		return "webvtt"
	// Subtitle formats (task B1a). S_TEXT/SSA shares ffmpeg's ass decoder,
	// so ffprobe reports "ass" for it too; the image formats keep ffprobe's
	// long names. The DTO's friendly names ("srt", "ssa", "pgs", ...) live
	// in Probe's SubtitleFormat field, not here.
	case media.CodecSRT:
		return "subrip"
	case media.CodecASS, media.CodecSSA:
		return "ass"
	case media.CodecMovText:
		return "mov_text"
	case media.CodecPGS:
		return "hdmv_pgs_subtitle"
	case media.CodecVobSub:
		return "dvd_subtitle"
	case media.CodecDVBSub:
		return "dvb_subtitle"
	case media.CodecTTML:
		return "ttml"
	case media.CodecCEA608:
		return "cea608"
	}
	return ""
}

// MP4 4CCs read little-endian (mp4_parser.c:2470 parse_le32;
// vod/mp4/mp4_defs.h:66-88).
const (
	formatAVC1 = 0x31637661
	formatDVA1 = 0x31617664
	formatHEV1 = 0x31766568
	formatHVC1 = 0x31637668
	formatDVH1 = 0x31687664
	formatVP09 = 0x39307076
	formatAV01 = 0x31307661
	formatMP4A = 0x6134706d
	formatAC3  = 0x332d6361
	formatEAC3 = 0x332d6365
	formatOpus = 0x7375704f
	formatFLAC = 0x43614c66
)

// avcSPS holds the one parsed value TransferCharacteristics needs. The full
// sequence-parameter-set parse is ported (field order and skips match
// avc_parser_seq_parameter_set_rbsp, vod/avc_parser.c:172-314) but only the
// VUI transfer_characteristics is retained.
type avcSPS struct {
	transferCharacteristics uint8
}

func avcSkipScalingList(r *bitReader, size int) {
	last, next := 8, 8
	for j := 0; j < size; j++ {
		if next != 0 {
			delta := r.getSE()
			next = (last + int(delta)) & 0xff
		}
		if next == 0 {
			// last stays
		} else {
			last = next
		}
	}
}

// avcParseVUI ports avc_parser_parse_vui_parameters (vod/avc_parser.c:70-150).
func avcParseVUI(sps *avcSPS, r *bitReader) {
	if r.getOne() != 0 { // aspect_ratio_info_present_flag
		if r.get(8) == 255 { // EXTENDED_SAR, avc_hevc_parser.h:9
			r.skip(16) // sar_width
			r.skip(16) // sar_height
		}
	}
	if r.getOne() != 0 { // overscan_info_present_flag
		r.getOne() // overscan_appropriate_flag
	}
	if r.getOne() != 0 { // video_signal_type_present_flag
		r.skip(3)            // video_format
		r.getOne()           // video_full_range_flag
		if r.getOne() != 0 { // colour_description_present_flag
			r.skip(8) // colour_primaries
			sps.transferCharacteristics = uint8(r.get(8))
			r.skip(8) // matrix_coefficients
		}
	}
	if r.getOne() != 0 { // chroma_loc_info_present_flag
		r.skipUE() // chroma_sample_loc_type_top_field
		r.skipUE() // chroma_sample_loc_type_bottom_field
	}
	if r.getOne() != 0 { // timing_info_present_flag
		r.skip(32) // num_units_in_tick
		r.skip(32) // time_scale
		r.getOne() // fixed_frame_rate_flag
	}
	nalHRD := r.getOne()
	vclHRD := r.getOne()
	if nalHRD != 0 || vclHRD != 0 {
		r.getOne() // low_delay_hrd_flag
	}
	r.getOne()           // pic_struct_present_flag
	if r.getOne() != 0 { // bitstream_restriction_flag
		r.getOne() // motion_vectors_over_pic_boundaries_flag
		r.skipUE() // max_bytes_per_pic_denom
		r.skipUE() // max_bits_per_mb_denom
		r.skipUE() // log2_max_mv_length_horizontal
		r.skipUE() // log2_max_mv_length_vertical
		r.skipUE() // num_reorder_frames
		r.skipUE() // max_dec_frame_buffering
	}
}

// avcSkipHRD ports avc_parser_skip_hrd_parameters (vod/avc_parser.c:49-67).
func avcSkipHRD(r *bitReader) {
	cpbCnt := r.getUE() // cpb_cnt_minus1
	r.skip(4)           // bit_rate_scale
	r.skip(4)           // cpb_size_scale
	for i := uint32(0); i <= cpbCnt && !r.eof; i++ {
		r.skipUE() // bit_rate_value_minus1
		r.skipUE() // cpb_size_value_minus1
		r.getOne() // cbr_flag
	}
	r.skip(5) // initial_cpb_removal_delay_length_minus1
	r.skip(5) // cpb_removal_delay_length_minus1
	r.skip(5) // dpb_output_delay_length_minus1
	r.skip(5) // time_offset_length
}

// avcParseSPS ports avc_parser_seq_parameter_set_rbsp
// (vod/avc_parser.c:172-314): full field walk, keeping only the transfer
// characteristics. NAL header byte already stripped; data is the RBSP
// (emulation prevention already decoded by the caller).
func avcParseSPS(data []byte) (*avcSPS, error) {
	r := newBitReader(data)
	sps := &avcSPS{}
	profileIDC := r.get(8)
	r.getOne()           // constraint_set0_flag
	r.getOne()           // constraint_set1_flag
	r.getOne()           // constraint_set2_flag
	r.skip(5)            // reserved_zero_5bits
	r.skip(8)            // level_idc
	if r.getUE() >= 32 { // seq_parameter_set_id, MAX_SPS_COUNT
		return nil, fmt.Errorf("%w: invalid AVC sps id", ErrBadData)
	}
	switch profileIDC {
	case 100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135:
		chromaFormatIDC := r.getUE()
		if chromaFormatIDC == 3 {
			r.getOne() // separate_colour_plane_flag
		}
		r.skipUE()           // bit_depth_luma_minus8
		r.skipUE()           // bit_depth_chroma_minus8
		r.getOne()           // qpprime_y_zero_transform_bypass_flag
		if r.getOne() != 0 { // seq_scaling_matrix_present_flag
			var limit uint32 = 8
			if chromaFormatIDC == 3 {
				limit = 12
			}
			for i := uint32(0); i < limit; i++ {
				if r.getOne() != 0 { // seq_scaling_list_present_flag
					if i < 6 {
						avcSkipScalingList(r, 16)
					} else {
						avcSkipScalingList(r, 64)
					}
				}
			}
		}
	}
	r.skipUE() // log2_max_frame_num_minus4
	picOrderCntType := r.getUE()
	switch picOrderCntType {
	case 0:
		r.skipUE() // log2_max_pic_order_cnt_lsb_minus4
	case 1:
		r.getOne()     // delta_pic_order_always_zero_flag
		r.skipSE()     // offset_for_non_ref_pic
		r.skipSE()     // offset_for_top_to_bottom_field
		n := r.getUE() // num_ref_frames_in_pic_order_cnt_cycle
		for i := uint32(0); i < n && !r.eof; i++ {
			r.skipSE() // offset_for_ref_frame[i]
		}
	}
	r.skipUE()           // num_ref_frames
	r.getOne()           // gaps_in_frame_num_value_allowed_flag
	r.skipUE()           // pic_width_in_mbs_minus1
	r.skipUE()           // pic_height_in_map_units_minus1
	if r.getOne() == 0 { // frame_mbs_only_flag
		r.getOne() // mb_adaptive_frame_field_flag
	}
	r.getOne()           // direct_8x8_inference_flag
	if r.getOne() != 0 { // frame_cropping_flag
		r.skipUE() // frame_crop_left_offset
		r.skipUE() // frame_crop_right_offset
		r.skipUE() // frame_crop_top_offset
		r.skipUE() // frame_crop_bottom_offset
	}
	if r.getOne() != 0 { // vui_parameters_present_flag
		avcParseVUI(sps, r)
	}
	if r.eof {
		return nil, fmt.Errorf("%w: truncated AVC SPS", ErrBadData)
	}
	if !rbspTrailingBits(r) {
		return nil, fmt.Errorf("%w: invalid AVC SPS trailing bits", ErrBadData)
	}
	return sps, nil
}

// hevcSPS holds the one parsed value TransferCharacteristics needs, plus the
// short-term reference picture sets required to walk inter-predicted RPS
// entries (port of hevc_sps_t, vod/hevc_parser.c:24-45, reduced).
type hevcSTrps struct {
	numDeltaPocs int
	deltaPoc     [32]int32
	used         [32]uint8
}

type hevcSPS struct {
	transferCharacteristics uint8
	chromaFormatIDC         uint32
	bitDepthLuma            uint32
	bitDepthChroma          uint32
	maxSubLayersMinus1      uint32
	log2MaxPicOrderCntLsb   uint32
	numShortTermRPS         uint32
	stRPS                   []hevcSTrps
}

// hevcSkipProfileTierLevel ports hevc_parser_skip_profile_tier_level
// (vod/hevc_parser.c:350-409).
func hevcSkipProfileTierLevel(r *bitReader, profilePresent bool, maxSubLayersMinus1 uint32) {
	if profilePresent {
		r.skip(2)  // general_profile_space
		r.getOne() // general_tier_flag
		r.skip(5)  // general_profile_idc
		r.skip(32) // general_profile_compatibility_flag
		r.getOne() // general_progressive_source_flag
		r.getOne() // general_interlaced_source_flag
		r.getOne() // general_non_packed_constraint_flag
		r.getOne() // general_frame_only_constraint_flag
		r.skip(43) // general_reserved_zero_43bits
		r.getOne() // general_reserved_zero_bit
	}
	r.skip(8) // general_level_idc
	var subProfile, subLevel uint32
	for i := uint32(0); i < maxSubLayersMinus1 && !r.eof; i++ {
		subProfile |= r.getOne() << i
		subLevel |= r.getOne() << i
	}
	if maxSubLayersMinus1 > 0 {
		for i := maxSubLayersMinus1; i < 8; i++ {
			r.skip(2) // reserved_zero_2bits[i]
		}
	}
	for i := uint32(0); i < maxSubLayersMinus1 && !r.eof; i++ {
		if (subProfile>>i)&1 != 0 {
			r.skip(2)
			r.getOne()
			r.skip(5)
			r.skip(32)
			r.getOne()
			r.getOne()
			r.getOne()
			r.getOne()
			r.skip(43)
			r.getOne()
		}
		if (subLevel>>i)&1 != 0 {
			r.skip(8) // sub_layer_level_idc[i]
		}
	}
}

// hevcSkipScalingListData ports hevc_parser_skip_scaling_list_data
// (vod/hevc_parser.c:412-445).
func hevcSkipScalingListData(r *bitReader) {
	for sizeID := uint32(0); sizeID < 4; sizeID++ {
		inc := uint32(1)
		if sizeID == 3 {
			inc = 3
		}
		for matrixID := uint32(0); matrixID < 6; matrixID += inc {
			if r.getOne() == 0 { // scaling_list_pred_mode_flag
				r.skipUE() // scaling_list_pred_matrix_id_delta
			} else {
				coefNum := uint32(64)
				if c := 1 << (4 + (sizeID << 1)); c < 64 {
					coefNum = uint32(c)
				}
				if sizeID > 1 {
					r.skipSE() // scaling_list_dc_coef_minus8
				}
				for i := uint32(0); i < coefNum && !r.eof; i++ {
					r.skipSE() // scaling_list_delta_coef
				}
			}
		}
	}
}

// hevcSkipSTRPS ports hevc_parser_skip_st_ref_pic_set
// (vod/hevc_parser.c:449-607, based on ffmpeg's ff_hevc_decode_short_term_rps).
func hevcSkipSTRPS(r *bitReader, sps *hevcSPS, idx uint32, rps *hevcSTrps) error {
	var interPred bool
	if idx != 0 {
		interPred = r.getOne() != 0
	}
	if interPred {
		deltaIdx := uint32(1)
		if idx == sps.numShortTermRPS {
			deltaIdx = r.getUE() + 1
			if deltaIdx > idx {
				return fmt.Errorf("%w: invalid HEVC delta_idx", ErrBadData)
			}
		}
		ref := &sps.stRPS[idx-deltaIdx]
		deltaSign := r.getOne()
		absDelta := r.getUE() + 1
		if absDelta < 1 || absDelta > 32768 {
			return fmt.Errorf("%w: invalid HEVC abs_delta_rps %d", ErrBadData, absDelta)
		}
		deltaRPS := int32(absDelta)
		if deltaSign != 0 {
			deltaRPS = -deltaRPS
		}
		var numNeg int
		k := 0
		for i := 0; i <= len(ref.deltaPoc) && !r.eof; i++ {
			used := r.getOne()
			rps.used[k] = uint8(used)
			useDelta := uint32(1)
			if used == 0 {
				useDelta = r.getOne()
			}
			if used != 0 || useDelta != 0 {
				var deltaPoc int32
				if i < len(ref.deltaPoc) {
					deltaPoc = deltaRPS + ref.deltaPoc[i]
				} else {
					deltaPoc = deltaRPS
				}
				rps.deltaPoc[k] = deltaPoc
				if deltaPoc < 0 {
					numNeg++
				}
				k++
			}
			if i == len(ref.deltaPoc) {
				break
			}
		}
		rps.numDeltaPocs = k
		// sort increasing (C insertion pass, hevc_parser.c:543-557)
		for i := 1; i < rps.numDeltaPocs; i++ {
			deltaPoc := rps.deltaPoc[i]
			used := rps.used[i]
			for k := i - 1; k >= 0; k-- {
				tmp := rps.deltaPoc[k]
				if deltaPoc < tmp {
					rps.deltaPoc[k+1] = tmp
					rps.used[k+1] = rps.used[k]
					rps.deltaPoc[k] = deltaPoc
					rps.used[k] = used
				}
			}
		}
		// flip negatives to largest-first (hevc_parser.c:560-570)
		for i, k := 0, numNeg-1; i < numNeg>>1; i, k = i+1, k-1 {
			rps.deltaPoc[i], rps.deltaPoc[k] = rps.deltaPoc[k], rps.deltaPoc[i]
			rps.used[i], rps.used[k] = rps.used[k], rps.used[i]
		}
	} else {
		numNeg := r.getUE()
		numPos := r.getUE()
		if numNeg >= 16 || numPos >= 16 { // HEVC_MAX_REFS
			return fmt.Errorf("%w: too many HEVC refs", ErrBadData)
		}
		rps.numDeltaPocs = int(numNeg + numPos)
		prev := int32(0)
		i := 0
		for ; uint32(i) < numNeg && !r.eof; i++ {
			prev -= int32(r.getUE() + 1) // delta_poc_s0_minus1[i]
			rps.deltaPoc[i] = prev
			rps.used[i] = uint8(r.getOne())
		}
		prev = 0
		for ; i < rps.numDeltaPocs && !r.eof; i++ {
			prev += int32(r.getUE() + 1) // delta_poc_s1_minus1[i]
			rps.deltaPoc[i] = prev
			rps.used[i] = uint8(r.getOne())
		}
	}
	return nil
}

// hevcParseVUI ports hevc_parser_skip_vui_parameters
// (vod/hevc_parser.c:169-258), keeping the transfer characteristics.
func hevcParseVUI(r *bitReader, sps *hevcSPS) {
	if r.getOne() != 0 { // aspect_ratio_info_present_flag
		if r.get(8) == 255 { // EXTENDED_SAR
			r.skip(16) // sar_width
			r.skip(16) // sar_height
		}
	}
	if r.getOne() != 0 { // overscan_info_present_flag
		r.getOne() // overscan_appropriate_flag
	}
	if r.getOne() != 0 { // video_signal_type_present_flag
		r.skip(3)            // video_format
		r.getOne()           // video_full_range_flag
		if r.getOne() != 0 { // colour_description_present_flag
			r.skip(8) // colour_primaries
			sps.transferCharacteristics = uint8(r.get(8))
			r.skip(8) // matrix_coeffs
		}
	}
	if r.getOne() != 0 { // chroma_loc_info_present_flag
		r.skipUE()
		r.skipUE()
	}
	r.getOne()           // neutral_chroma_indication_flag
	r.getOne()           // field_seq_flag
	r.getOne()           // frame_field_info_present_flag
	if r.getOne() != 0 { // default_display_window_flag
		r.skipUE()
		r.skipUE()
		r.skipUE()
		r.skipUE()
	}
	if r.getOne() != 0 { // vui_timing_info_present_flag
		r.skip(32)           // vui_num_units_in_tick
		r.skip(32)           // vui_time_scale
		if r.getOne() != 0 { // vui_poc_proportional_to_timing_flag
			r.skipUE() // vui_num_ticks_poc_diff_one_minus1
		}
		if r.getOne() != 0 { // vui_hrd_parameters_present_flag
			hevcSkipHRD(r, true, sps.maxSubLayersMinus1)
		}
	}
	if r.getOne() != 0 { // bitstream_restriction_flag
		r.getOne() // tiles_fixed_structure_flag
		r.getOne() // motion_vectors_over_pic_boundaries_flag
		r.getOne() // restricted_ref_pic_lists_flag
		r.skipUE() // min_spatial_segmentation_idc
		r.skipUE() // max_bytes_per_pic_denom
		r.skipUE() // max_bits_per_min_cu_denom
		r.skipUE() // log2_max_mv_length_horizontal
		r.skipUE() // log2_max_mv_length_vertical
	}
}

// hevcSkipHRD ports hevc_parser_hrd_parameters (vod/hevc_parser.c:93-166).
func hevcSkipHRD(r *bitReader, commonInf bool, maxSubLayersMinus1 uint32) {
	var nalHRD, vclHRD, subPicHRD uint32
	var cpbCntMinus1 uint32
	if commonInf {
		nalHRD = r.getOne()
		vclHRD = r.getOne()
		if nalHRD != 0 || vclHRD != 0 {
			subPicHRD = r.getOne()
			if subPicHRD != 0 {
				r.skip(8)  // tick_divisor_minus2
				r.skip(5)  // du_cpb_removal_delay_increment_length_minus1
				r.getOne() // sub_pic_cpb_params_in_pic_timing_sei_flag
				r.skip(5)  // dpb_output_delay_du_length_minus1
			}
			r.skip(4) // bit_rate_scale
			r.skip(4) // cpb_size_scale
			if subPicHRD != 0 {
				r.skip(4) // cpb_size_du_scale
			}
			r.skip(5) // initial_cpb_removal_delay_length_minus1
			r.skip(5) // au_cpb_removal_delay_length_minus1
			r.skip(5) // dpb_output_delay_length_minus1
		}
	}
	for i := uint32(0); i <= maxSubLayersMinus1 && !r.eof; i++ {
		fixedGeneral := r.getOne()
		var fixedWithin uint32 = 1
		if fixedGeneral == 0 {
			fixedWithin = r.getOne()
		}
		var lowDelay uint32
		if fixedWithin != 0 {
			r.skipUE() // elemental_duration_in_tc_minus1[i]
		} else {
			lowDelay = r.getOne()
		}
		if lowDelay == 0 {
			cpbCntMinus1 = r.getUE()
		}
		if nalHRD != 0 {
			hevcSkipSubLayerHRD(r, cpbCntMinus1, subPicHRD)
		}
		if vclHRD != 0 {
			hevcSkipSubLayerHRD(r, cpbCntMinus1, subPicHRD)
		}
	}
}

// hevcSkipSubLayerHRD ports hevc_parser_sub_layer_hrd_parameters
// (vod/hevc_parser.c:72-90).
func hevcSkipSubLayerHRD(r *bitReader, cpbCntMinus1, subPicHRD uint32) {
	for i := uint32(0); i <= cpbCntMinus1 && !r.eof; i++ {
		r.skipUE() // bit_rate_value_minus1[i]
		r.skipUE() // cpb_size_value_minus1[i]
		if subPicHRD != 0 {
			r.skipUE() // cpb_size_du_value_minus1[i]
			r.skipUE() // bit_rate_du_value_minus1[i]
		}
		r.getOne() // cbr_flag[i]
	}
}

// hevcSkipSPSRangeExtension ports hevc_parser_skip_sps_range_extension
// callers need only the bit consumption; the body is inlined from the range
// extension skip (vod/hevc_parser.c:261-273).
func hevcSkipSPSRangeExtension(r *bitReader) {
	r.getOne() // transform_skip_rotation_enabled_flag
	r.getOne() // transform_skip_context_enabled_flag
	r.getOne() // implicit_rdpcm_enabled_flag
	r.getOne() // explicit_rdpcm_enabled_flag
	r.getOne() // extended_precision_processing_flag
	r.getOne() // intra_smoothing_disabled_flag
	r.getOne() // high_precision_offsets_enabled_flag
	r.getOne() // persistent_rice_adaptation_enabled_flag
	r.getOne() // cabac_bypass_alignment_enabled_flag
}

// hevcSkipSPSMultilayerExtension ports hevc_parser_skip_sps_multilayer_extension
// (vod/hevc_parser.c:312-316, Annex F).
func hevcSkipSPSMultilayerExtension(r *bitReader) {
	r.getOne() // inter_view_mv_vert_constraint_flag
}

// hevcSkipSPS3DExtension ports hevc_parser_skip_sps_3d_extension
// (vod/hevc_parser.c:319-347, Annex I).
func hevcSkipSPS3DExtension(r *bitReader) {
	for d := 0; d <= 1; d++ {
		r.getOne() // iv_di_mc_enabled_flag[d]
		r.getOne() // iv_mv_scal_enabled_flag[d]
		if d == 0 {
			r.skipUE() // log2_ivmc_sub_pb_size_minus3[d]
			r.getOne() // iv_res_pred_enabled_flag[d]
			r.getOne() // depth_ref_enabled_flag[d]
			r.getOne() // vsp_mc_enabled_flag[d]
			r.getOne() // dbbp_enabled_flag[d]
		} else {
			r.getOne() // tex_mc_enabled_flag[d]
			r.skipUE() // log2_texmc_sub_pb_size_minus3[d]
			r.getOne() // intra_contour_enabled_flag[d]
			r.getOne() // intra_dc_only_wedge_enabled_flag[d]
			r.getOne() // cqt_cu_part_pred_enabled_flag[d]
			r.getOne() // inter_dc_only_enabled_flag[d]
			r.getOne() // skip_intra_enabled_flag[d]
		}
	}
}

// ceilLog2 ports avc_hevc_parser_ceil_log2 (vod/avc_hevc_parser.c:158).
func ceilLog2(val uint32) uint32 {
	var result uint32
	val--
	for val != 0 {
		val >>= 1
		result++
	}
	return result
}

// hevcSkipSPSSCCExtension ports hevc_parser_parse_sps_scc_extension
// (vod/hevc_parser.c:276-309).
func hevcSkipSPSSCCExtension(r *bitReader, sps *hevcSPS) {
	r.getOne()           // sps_curr_pic_ref_enabled_flag
	if r.getOne() != 0 { // palette_mode_enabled_flag
		r.skipUE()           // palette_max_size
		r.skipUE()           // delta_palette_max_predictor_size
		if r.getOne() != 0 { // sps_palette_predictor_initializer_present_flag
			numInit := int(r.getUE())
			numComps := 3
			if sps.chromaFormatIDC == 0 {
				numComps = 1
			}
			for comp := 0; comp < numComps; comp++ {
				depth := sps.bitDepthLuma
				if comp != 0 {
					depth = sps.bitDepthChroma
				}
				for i := 0; i <= numInit && !r.eof; i++ {
					r.skip(int(depth))
				}
			}
		}
	}
	_ = r.get(2) // motion_vector_resolution_control_idc
	r.getOne()   // intra_boundary_filtering_disabled_flag
}

// hevcParseSPS ports hevc_parser_seq_parameter_set_rbsp
// (vod/hevc_parser.c:610-802): full field walk, keeping the transfer
// characteristics and the short-term RPS sets. The 2-byte NAL header is
// already stripped; data is the RBSP.
func hevcParseSPS(data []byte) (*hevcSPS, error) {
	r := newBitReader(data)
	sps := &hevcSPS{}
	r.skip(4) // sps_video_parameter_set_id
	sps.maxSubLayersMinus1 = r.get(3)
	r.getOne() // sps_temporal_id_nesting_flag
	hevcSkipProfileTierLevel(r, true, sps.maxSubLayersMinus1)
	if id := r.getUE(); id >= 32 { // sps_seq_parameter_set_id, MAX_SPS_COUNT
		return nil, fmt.Errorf("%w: invalid HEVC sps id %d", ErrBadData, id)
	}
	sps.chromaFormatIDC = r.getUE()
	if sps.chromaFormatIDC == 3 {
		r.getOne() // separate_colour_plane_flag
	}
	r.skipUE()           // pic_width_in_luma_samples
	r.skipUE()           // pic_height_in_luma_samples
	if r.getOne() != 0 { // conformance_window_flag
		r.skipUE()
		r.skipUE()
		r.skipUE()
		r.skipUE()
	}
	sps.bitDepthLuma = r.getUE() + 8
	sps.bitDepthChroma = r.getUE() + 8
	sps.log2MaxPicOrderCntLsb = r.getUE() + 4
	subLayerOrderingInfo := r.getOne()
	start := uint32(0)
	if !subLayerOrderingInfoFlag(subLayerOrderingInfo) {
		start = sps.maxSubLayersMinus1
	}
	for i := start; i <= sps.maxSubLayersMinus1 && !r.eof; i++ {
		r.skipUE() // sps_max_dec_pic_buffering_minus1[i]
		r.skipUE() // sps_max_num_reorder_pics[i]
		r.skipUE() // sps_max_latency_increase_plus1[i]
	}
	r.skipUE()           // log2_min_luma_coding_block_size_minus3
	r.skipUE()           // log2_diff_max_min_luma_coding_block_size
	r.skipUE()           // log2_min_luma_transform_block_size_minus2
	r.skipUE()           // log2_diff_max_min_luma_transform_block_size
	r.skipUE()           // max_transform_hierarchy_depth_inter
	r.skipUE()           // max_transform_hierarchy_depth_intra
	if r.getOne() != 0 { // scaling_list_enabled_flag
		if r.getOne() != 0 { // sps_scaling_list_data_present_flag
			hevcSkipScalingListData(r)
		}
	}
	r.getOne()           // amp_enabled_flag
	r.getOne()           // sample_adaptive_offset_enabled_flag
	if r.getOne() != 0 { // pcm_enabled_flag
		r.skip(4)  // pcm_sample_bit_depth_luma_minus1
		r.skip(4)  // pcm_sample_bit_depth_chroma_minus1
		r.skipUE() // log2_min_pcm_luma_coding_block_size_minus3
		r.skipUE() // log2_diff_max_min_pcm_luma_coding_block_size
		r.getOne() // pcm_loop_filter_disabled_flag
	}
	sps.numShortTermRPS = r.getUE()
	if sps.numShortTermRPS > 64 { // HEVC_MAX_SHORT_TERM_RPS_COUNT
		return nil, fmt.Errorf("%w: invalid num_short_term_ref_pic_sets %d", ErrBadData, sps.numShortTermRPS)
	}
	sps.stRPS = make([]hevcSTrps, sps.numShortTermRPS)
	for i := uint32(0); i < sps.numShortTermRPS && !r.eof; i++ {
		if err := hevcSkipSTRPS(r, sps, i, &sps.stRPS[i]); err != nil {
			return nil, err
		}
	}
	if r.getOne() != 0 { // long_term_ref_pics_present_flag
		numLTRPS := r.getUE()
		if numLTRPS > 32 { // HEVC_MAX_LONG_TERM_RPS_COUNT
			return nil, fmt.Errorf("%w: invalid num_long_term_ref_pics_sps %d", ErrBadData, numLTRPS)
		}
		for i := uint32(0); i < numLTRPS && !r.eof; i++ {
			r.skip(int(sps.log2MaxPicOrderCntLsb)) // lt_ref_pic_poc_lsb_sps[i]
			r.getOne()                             // used_by_curr_pic_lt_sps_flag[i]
		}
	}
	r.getOne()           // sps_temporal_mvp_enabled_flag
	r.getOne()           // strong_intra_smoothing_enabled_flag
	if r.getOne() != 0 { // vui_parameters_present_flag
		hevcParseVUI(r, sps)
	}
	if r.getOne() != 0 { // sps_extension_present_flag
		rangeExt := r.getOne()
		multilayerExt := r.getOne()
		d3Ext := r.getOne()
		sccExt := r.getOne()
		ext4bits := r.get(4)
		if rangeExt != 0 {
			hevcSkipSPSRangeExtension(r)
		}
		if multilayerExt != 0 {
			hevcSkipSPSMultilayerExtension(r)
		}
		if d3Ext != 0 {
			hevcSkipSPS3DExtension(r)
		}
		if sccExt != 0 {
			hevcSkipSPSSCCExtension(r, sps)
		}
		if ext4bits != 0 {
			if r.eof {
				return nil, fmt.Errorf("%w: truncated HEVC SPS extension", ErrBadData)
			}
			return sps, nil
		}
	}
	if r.eof {
		return nil, fmt.Errorf("%w: truncated HEVC SPS", ErrBadData)
	}
	if !rbspTrailingBits(r) {
		return nil, fmt.Errorf("%w: invalid HEVC SPS trailing bits", ErrBadData)
	}
	return sps, nil
}

func subLayerOrderingInfoFlag(v uint32) bool { return v != 0 }

// TransferCharacteristics extracts the SPS/VPS transfer characteristics byte
// (avc_parser_get_transfer_characteristics, vod/avc_parser.c:1024, and the
// HEVC equivalent, vod/hevc_parser.c:1938): the first non-zero VUI
// transfer_characteristics across the SPS NALs in the decoder config,
// defaulting to 0 when no VUI colour description is present.
//
// extraData is the raw avcC/hvcC box payload. Only AVC and HEVC need it —
// this mirrors media_format_finalize_track, which only parses transfer
// characteristics for those two codecs and only when
// PARSE_FLAG_CODEC_TRANSFER_CHAR is set (vod/media_format.c:23-33).
//
// Deviation: PPS NALs are not validated. The C parses them too
// (avc_parser_parse_extra_data walks both arrays), but a PPS carries no VUI
// and cannot change the result; skipping its validation keeps this a pure
// SPS-attribute reader.
func TransferCharacteristics(codec media.CodecID, extraData []byte) (uint8, error) {
	switch codec {
	case media.CodecAVC:
		cfg, err := ParseAVCC(extraData)
		if err != nil {
			return 0, err
		}
		for _, unit := range cfg.SPS {
			if len(unit) < 1 {
				continue
			}
			if unit[0]&0x1f != 7 { // AVC_NAL_SPS, vod/avc_defs.h:12
				continue
			}
			sps, err := avcParseSPS(emulationPreventionDecode(unit[1:]))
			if err != nil {
				return 0, err
			}
			if sps.transferCharacteristics != 0 {
				return sps.transferCharacteristics, nil
			}
		}
		return 0, nil
	case media.CodecHEVC:
		cfg, err := ParseHVCC(extraData)
		if err != nil {
			return 0, err
		}
		for _, nalType := range hvccOrder(cfg) {
			if nalType != 33 { // HEVC_NAL_SPS_NUT, vod/avc_defs.h:42
				continue
			}
			for _, unit := range cfg.Arrays[nalType] {
				if len(unit) < 2 { // HEVC_NAL_HEADER_SIZE
					continue
				}
				sps, err := hevcParseSPS(emulationPreventionDecode(unit[2:]))
				if err != nil {
					return 0, err
				}
				if sps.transferCharacteristics != 0 {
					return sps.transferCharacteristics, nil
				}
			}
		}
		return 0, nil
	default:
		return 0, nil
	}
}
