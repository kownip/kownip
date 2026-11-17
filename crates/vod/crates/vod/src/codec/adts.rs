//! ADTS framing for AAC in MPEG-TS: the 7-byte header the reference prepends
//! to every raw AAC frame on the TS path.
//!
//! Port of adts_encoder_set_media_info / adts_encoder_start_frame
//! (reference/nginx-vod-module/vod/hls/adts_encoder_filter.c:20-66) and the
//! ADTS bit macros it uses (vod/hls/bit_fields.h:6-34), fed by
//! codec_config_mp4a_config_parse (vod/codec_config.c:604-644).
//!
//! The header carries the stream's AudioSpecificConfig parameters
//! (profile = object_type - 1, sample_rate_index, channel_configuration),
//! the full frame length including the header itself
//! (adts_frame_header_set_aac_frame_length), and a buffer-fullness of 0x7ff.
//! Every other bit is zero: the state header is vod_memzero'ed before the
//! fields are set, so ID/layer/private/copyright bits are all 0 (MPEG-4,
//! Layer 0, protection_absent = 1, 7-byte header, no CRC).

use super::{bad, BitReader};
use crate::error::Result;

/// Ports sizeof_adts_frame_header (vod/hls/adts_encoder_filter.h): 7 bytes,
/// protection_absent = 1 means no CRC follows.
pub const SIZEOF_ADTS_FRAME_HEADER: usize = 7;

/// Ports the 0x7ff passed to adts_frame_header_set_adts_buffer_fullness
/// (adts_encoder_filter.c:43): variable-bitrate stream.
pub const ADTS_BUFFER_FULLNESS: u32 = 0x7ff;

/// Ports mp4a_config_t (vod/codec_config.h:54-58): the three
/// AudioSpecificConfig fields the ADTS header is built from. Unlike
/// AudioSpecificConfig (which resolves the indices to rates/counts), this
/// keeps the raw indices, exactly what the header bits need.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mp4aConfig {
    pub object_type: u8,
    pub sample_rate_index: u8,
    pub channel_config: u8,
}

/// Ports codec_config_mp4a_config_parse (vod/codec_config.c:604-644): 5-bit
/// object type (31, AOT_ESCAPE, adds the next 6 bits to 32), 4-bit sample-rate
/// index (15 reads and discards an explicit 24-bit rate), 4-bit channel
/// configuration. Truncation is VOD_BAD_DATA, matching the eof_reached check.
pub fn parse_mp4a_config(data: &[u8]) -> Result<Mp4aConfig> {
    let mut r = BitReader::new(data);
    let mut cfg = Mp4aConfig {
        object_type: r.get(5) as u8,
        ..Default::default()
    };
    if cfg.object_type == 31 {
        // AOT_ESCAPE, codec_config.c:12
        cfg.object_type = (32 + r.get(6)) as u8;
    }
    cfg.sample_rate_index = r.get(4) as u8;
    if cfg.sample_rate_index == 0x0f {
        r.get(24);
    }
    cfg.channel_config = r.get(4) as u8;
    if r.eof {
        return Err(bad("truncated AudioSpecificConfig"));
    }
    Ok(cfg)
}

/// Writes the 7-byte ADTS header for one AAC frame onto the end of `out` and
/// returns it. Port of the field assignments in adts_encoder_set_media_info
/// (fixed per-stream fields, adts_encoder_filter.c:36-44) plus the per-frame
/// length update in adts_encoder_start_frame (adts_encoder_filter.c:63).
/// `frame_size` is the raw AAC frame size WITHOUT the header; the header's
/// length field covers the header itself (frame->size already includes it when
/// the length is set).
///
/// Bit layout (vod/hls/bit_fields.h:6-34), all other bits zero:
/// syncword 0xfff | ID 0 | layer 0 | protection_absent 1 | profile-1 |
/// sample_rate_index | private 0 | channel_config | original/copy/home 0 |
/// aac_frame_length (13 bits) | buffer_fullness 0x7ff | raw_blocks 0.
pub fn build_adts_header(mut out: Vec<u8>, cfg: &Mp4aConfig, frame_size: u32) -> Vec<u8> {
    // port of vod_memzero(&state->header) + the setters: start from zero.
    let mut h = [0u8; SIZEOF_ADTS_FRAME_HEADER];
    // adts_frame_header_set_syncword(h, 0xfff) (bit_fields.h:6)
    h[0] = 0xff;
    h[1] |= 0xf0;
    // adts_frame_header_set_protection_absent(h, 1) (bit_fields.h:12)
    h[1] |= 0x01;
    // adts_frame_header_set_profile_object_type(h, object_type - 1) (:14)
    h[2] |= (cfg.object_type.wrapping_sub(1) << 6) & 0xc0;
    // adts_frame_header_set_sample_rate_index(h, sample_rate_index) (:16)
    h[2] |= (cfg.sample_rate_index << 2) & 0x3c;
    // adts_frame_header_set_channel_configuration(h, channel_config) (:20)
    h[2] |= (cfg.channel_config >> 2) & 0x01;
    h[3] |= (cfg.channel_config << 6) & 0xc0;
    // adts_frame_header_set_aac_frame_length(h, frame->size) (:30)
    h[3] |= ((frame_size >> 11) & 0x03) as u8;
    h[4] = ((frame_size >> 3) & 0xff) as u8;
    h[5] |= ((frame_size << 5) & 0xe0) as u8;
    // adts_frame_header_set_adts_buffer_fullness(h, 0x7ff) (:32)
    h[5] |= ((ADTS_BUFFER_FULLNESS >> 6) & 0x1f) as u8;
    h[6] |= ((ADTS_BUFFER_FULLNESS << 2) & 0xfc) as u8;
    out.extend_from_slice(&h);
    out
}
