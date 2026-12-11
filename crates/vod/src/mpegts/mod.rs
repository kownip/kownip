//! MPEG-TS packetization.
pub const INITIAL_DTS: u64 = 9090;
pub const INITIAL_PCR: u64 = 4590;
pub fn write_pcr(out: &mut Vec<u8>, pcr: u64) {
    out.extend_from_slice(&[
        (pcr >> 25) as u8,
        (pcr >> 17) as u8,
        (pcr >> 9) as u8,
        (pcr >> 1) as u8,
        ((pcr << 7) | 0x7e) as u8,
        0,
    ]);
}
pub fn write_pts(out: &mut Vec<u8>, prefix: u32, v: u64) {
    let a = ((prefix as u64) << 4) | (((v >> 30) & 7) << 1) | 1;
    let b = (((v >> 15) & 0x7fff) << 1) | 1;
    let c = ((v & 0x7fff) << 1) | 1;
    out.extend_from_slice(&[a as u8, (b >> 8) as u8, b as u8, (c >> 8) as u8, c as u8]);
}
mod annexb;
pub use annexb::*;
mod patpmt;
pub use patpmt::*;
mod muxer;
pub use muxer::*;
mod simulate;
pub use simulate::*;

#[cfg(test)]
mod mux_tests {
    use super::*;
    use crate::media::{CodecId, Frame, MediaInfo, MediaType};

    #[test]
    fn repeated_parameter_sets_have_a_limit() {
        let mut extra_data = vec![1, 0x42, 0xc0, 0x1e, 0xff, 0xe1, 0xff, 0xff];
        extra_data.resize(8 + 65535, 0);
        extra_data.push(0);
        let segment = |keys: usize| {
            let frame = Frame {
                key_frame: 1,
                ..Default::default()
            };
            let info = MediaInfo {
                media_type: MediaType::Video,
                codec_id: CodecId::AVC,
                extra_data: extra_data.clone(),
                ..Default::default()
            };
            build_segment(
                &[InTrack {
                    info,
                    frames: vec![frame; keys],
                    base: 0,
                    read: Box::new(|_| Ok(&[][..])),
                }],
                0,
            )
        };
        assert!(segment(10).is_ok());
        assert!(segment(1100).is_err());
    }

    /// The sizes of the frames of a track add up to more than 32 bits of
    /// packets and bytes.
    #[test]
    fn iframe_simulation_of_huge_frames() {
        let track = SimTrack {
            media_type: MediaType::Video,
            codec_id: CodecId::AVC,
            extra_data: vec![1, 0x42, 0xc0, 0x1e, 0xff, 0xe0, 0],
            frames: vec![
                Frame {
                    size: u32::MAX,
                    duration: 90000,
                    key_frame: 1,
                    ..Default::default()
                };
                300
            ],
            ..Default::default()
        };
        let segment = SimSegment {
            repeat: 1,
            duration: 300_000,
            ..Default::default()
        };
        let points = simulate_iframes(&[track], &[segment], 1000, 300_000).unwrap();
        assert_eq!(points.len(), 300);
        assert!(points.iter().all(|p| p.size > u32::MAX as u64));
    }
}
