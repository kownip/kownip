// Package codec parses decoder configuration records and derives RFC 6381 codec
// names. Port of vod/codec_config.c (645 LOC) plus the transfer-characteristics
// helpers in vod/avc_parser.c / hevc_parser.c.
//
// Why it is its own package: both demuxers need it and neither owns it. The MP4
// reader extracts avcC/hvcC/esds out of stsd (mp4_parser.c:2000-2313), the MKV
// reader passes CodecPrivate through (or synthesises dac3/dec3/dOps), and both
// must produce the same codec_id + extra_data bytes for the same source, or the
// init segment and the m3u8 CODECS string diverge from the reference.
//
// STATUS: interface frozen, implementations stubbed. See PLAN.md T-CODEC.
package codec

import (
	"errors"

	"vodserver/internal/media"
)

// ErrUnimplemented marks the stubs that PLAN.md T-CODEC fills in.
var ErrUnimplemented = errors.New("codec: not implemented yet")

// AVCDecoderConfig is the parsed avcC record (codec_config.c:AVCDecoderConfigurationRecord).
type AVCDecoderConfig struct {
	Profile, Level               uint8
	ProfileCompat                uint8
	NALPacketSizeLength          uint32 // (nula_length_size & 3) + 1
	SPS, PPS                     [][]byte
	TransferCharacteristics      uint8
}

// HVCNDecoderConfig is the parsed hvcC record (bit-reader port of GPAC's
// gf_odf_hevc_cfg_read_bs; see CONTEXT.md §2.2 for the field order).
type HVCNDecoderConfig struct {
	GeneralProfileSpace, GeneralProfileIDC uint8
	LevelIDC                               uint8
	NALPacketSizeLength                    uint32
	Arrays                                 map[uint8][][]byte // by NAL unit type
}

// AudioSpecificConfig is the parsed esds DecSpecificDescr (codec_config.c).
type AudioSpecificConfig struct {
	ObjectTypeID uint8 // 31 => escape, 32+next 6 bits
	SampleRate   uint32
	Channels     uint16
	ObjectType   uint8
}

// ParseAVCC parses an avcC record (codec_config_parse_avcc).
func ParseAVCC(data []byte) (*AVCDecoderConfig, error) { return nil, ErrUnimplemented }

// ParseHVCC parses an hvcC record (codec_config_parse_hvcc).
func ParseHVCC(data []byte) (*HVCNDecoderConfig, error) { return nil, ErrUnimplemented }

// ParseAudioSpecificConfig parses an AudioSpecificConfig blob
// (codec_config_parse_mp4a_config / esds DecSpecificDescr).
func ParseAudioSpecificConfig(data []byte) (*AudioSpecificConfig, error) {
	return nil, ErrUnimplemented
}

// NALUnitsToAnnexB flattens the avcC/hvcC NAL arrays into a single Annex-B-ish
// 4-byte-length-prefixed stream, which is what the reference uses as extra_data
// when PARSE_FLAG_EXTRA_DATA_PARSE is set (codec_config_avcc_get_nal_units).
func NALUnitsToAnnexB(cfg *AVCDecoderConfig) []byte { return nil }

// CodecName returns the RFC 6381 name used in CODECS="..." and codecs="...",
// e.g. "avc1.64001f", "hvc1.1.6.L93.B0", "mp4a.40.2", "ac-3", "opus".
// See CONTEXT.md §2.2.
func CodecName(info *media.MediaInfo, cfg any) string { return "" }

// SynthAC3ExtraData / SynthEAC3ExtraData / SynthOpusExtraData return the blobs
// the MKV reader substitutes when CodecPrivate is absent (mkv_format.c:335-343,
// flagged as a hack in the reference).
func SynthAC3ExtraData() []byte  { return []byte{0x50, 0x11, 0xe0} }
func SynthEAC3ExtraData() []byte { return []byte{0x07, 0x00, 0x20, 0x0f, 0x00, 0x00} }
func SynthOpusExtraData() []byte {
	return []byte{0x00, 0x02, 0x01, 0x38, 0x00, 0x00, 0xbb, 0x80, 0x00, 0x00, 0x00}
}

// OpusHeadFromDOps converts an MP4 dOps atom into the OpusHead blob the MKV
// path uses (mp4_parser.c:2171-2213), and returns the codec delay in
// nanoseconds: initial_padding * 1e9 / 48000.
func OpusHeadFromDOps(dops []byte) (head []byte, codecDelay uint64, err error) {
	return nil, 0, ErrUnimplemented
}

// TransferCharacteristics extracts the SPS/VPS transfer characteristics byte
// (avc_parser_get_transfer_characteristics, hevc equivalent) - only parsed when
// PARSE_FLAG_CODEC_TRANSFER_CHAR is set, which the HLS master request does.
func TransferCharacteristics(codec media.CodecID, extraData []byte) (uint8, error) {
	return 0, ErrUnimplemented
}
