// ADTS framing for AAC in MPEG-TS: the 7-byte header the reference prepends
// to every raw AAC frame on the TS path.
//
// Port of adts_encoder_set_media_info / adts_encoder_start_frame
// (reference/nginx-vod-module/vod/hls/adts_encoder_filter.c:20-66) and the
// ADTS bit macros it uses (vod/hls/bit_fields.h:6-34), fed by
// codec_config_mp4a_config_parse (vod/codec_config.c:604-644).
//
// The header carries the stream's AudioSpecificConfig parameters
// (profile = object_type - 1, sample_rate_index, channel_configuration),
// the full frame length including the header itself
// (adts_frame_header_set_aac_frame_length), and a buffer-fullness of 0x7ff.
// Every other bit is zero: the state header is vod_memzero'ed before the
// fields are set, so ID/layer/private/copyright bits are all 0 (MPEG-4,
// Layer 0, protection_absent = 1, 7-byte header, no CRC).
package codec

import (
	"fmt"
)

// SizeofADTSFrameHeader ports sizeof_adts_frame_header
// (vod/hls/adts_encoder_filter.h): 7 bytes, protection_absent = 1 means no
// CRC follows.
const SizeofADTSFrameHeader = 7

// ADTSBufferFullness ports the 0x7ff passed to
// adts_frame_header_set_adts_buffer_fullness (adts_encoder_filter.c:43):
// variable-bitrate stream.
const ADTSBufferFullness = 0x7ff

// MP4AConfig ports mp4a_config_t (vod/codec_config.h:54-58): the three
// AudioSpecificConfig fields the ADTS header is built from. Unlike
// AudioSpecificConfig (which resolves the indices to rates/counts), this
// keeps the raw indices, exactly what the header bits need.
type MP4AConfig struct {
	ObjectType      uint8
	SampleRateIndex uint8
	ChannelConfig   uint8
}

// ParseMP4AConfig ports codec_config_mp4a_config_parse
// (vod/codec_config.c:604-644): 5-bit object type (31, AOT_ESCAPE, adds the
// next 6 bits to 32), 4-bit sample-rate index (15 reads and discards an
// explicit 24-bit rate), 4-bit channel configuration. Truncation is
// VOD_BAD_DATA, matching the eof_reached check.
func ParseMP4AConfig(data []byte) (*MP4AConfig, error) {
	r := newBitReader(data)
	cfg := &MP4AConfig{}
	cfg.ObjectType = uint8(r.get(5))
	if cfg.ObjectType == 31 { // AOT_ESCAPE, codec_config.c:12
		cfg.ObjectType = uint8(32 + r.get(6))
	}
	cfg.SampleRateIndex = uint8(r.get(4))
	if cfg.SampleRateIndex == 0x0f {
		r.get(24)
	}
	cfg.ChannelConfig = uint8(r.get(4))
	if r.eof {
		return nil, fmt.Errorf("%w: truncated AudioSpecificConfig", ErrBadData)
	}
	return cfg, nil
}

// BuildADTSHeader writes the 7-byte ADTS header for one AAC frame into out
// (which must have room for 7 bytes) and returns it. Port of the field
// assignments in adts_encoder_set_media_info (fixed per-stream fields,
// adts_encoder_filter.c:36-44) plus the per-frame length update in
// adts_encoder_start_frame (adts_encoder_filter.c:63). frameSize is the raw
// AAC frame size WITHOUT the header; the header's length field covers the
// header itself (frame->size already includes it when the length is set).
//
// Bit layout (vod/hls/bit_fields.h:6-34), all other bits zero:
// syncword 0xfff | ID 0 | layer 0 | protection_absent 1 | profile-1 |
// sample_rate_index | private 0 | channel_config | original/copy/home 0 |
// aac_frame_length (13 bits) | buffer_fullness 0x7ff | raw_blocks 0.
func BuildADTSHeader(out []byte, cfg *MP4AConfig, frameSize uint32) []byte {
	// port of vod_memzero(&state->header) + the setters: start from zero.
	var h [SizeofADTSFrameHeader]byte
	// adts_frame_header_set_syncword(h, 0xfff) (bit_fields.h:6)
	h[0] = 0xff
	h[1] |= 0xf0
	// adts_frame_header_set_protection_absent(h, 1) (bit_fields.h:12)
	h[1] |= 0x01
	// adts_frame_header_set_profile_object_type(h, object_type - 1) (:14)
	h[2] |= ((cfg.ObjectType - 1) << 6) & 0xc0
	// adts_frame_header_set_sample_rate_index(h, sample_rate_index) (:16)
	h[2] |= (cfg.SampleRateIndex << 2) & 0x3c
	// adts_frame_header_set_channel_configuration(h, channel_config) (:20)
	h[2] |= (cfg.ChannelConfig >> 2) & 0x01
	h[3] |= (cfg.ChannelConfig << 6) & 0xc0
	// adts_frame_header_set_aac_frame_length(h, frame->size) (:30)
	h[3] |= byte((frameSize >> 11) & 0x03)
	h[4] = byte((frameSize >> 3) & 0xff)
	h[5] |= byte((frameSize << 5) & 0xe0)
	// adts_frame_header_set_adts_buffer_fullness(h, 0x7ff) (:32)
	h[5] |= byte((ADTSBufferFullness >> 6) & 0x1f)
	h[6] |= byte((ADTSBufferFullness << 2) & 0xfc)
	return append(out, h[:]...)
}
