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
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timestamps() {
        let mut v = vec![];
        write_pts(&mut v, 2, 9090);
        assert_eq!(v, [0x21, 0, 1, 0x47, 5]);
        v.clear();
        write_pts(&mut v, 1, 9090);
        assert_eq!(v, [0x11, 0, 1, 0x47, 5]);
        v.clear();
        write_pcr(&mut v, 4590);
        assert_eq!(v, [0, 0, 8, 0xf7, 0x7e, 0]);
    }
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
    fn audio_segment_has_adts_and_continuity_padding() {
        let info = MediaInfo {
            media_type: MediaType::Audio,
            codec_id: CodecId::AAC,
            extra_data: vec![0x11, 0x90],
            ..Default::default()
        };
        let frame = Frame {
            size: 3,
            duration: 1920,
            ..Default::default()
        };
        let tracks = [InTrack {
            info,
            frames: vec![frame],
            base: 0,
            read: Box::new(|_| Ok(vec![0x11, 0x22, 0x33])),
        }];
        let segment = build_segment(&tracks, 3).unwrap();
        assert_eq!(segment.len(), 18 * PACKET_SIZE);
        let packet = &segment[2 * PACKET_SIZE..3 * PACKET_SIZE];
        assert_eq!(&packet[..4], &[0x47, 0x41, 0x00, 0x30]);
        assert_eq!(
            &packet[PACKET_SIZE - 10..],
            &[0xff, 0xf1, 0x4c, 0x80, 0x01, 0x5f, 0xfc, 0x11, 0x22, 0x33]
        );
        for i in 1..16 {
            let packet = &segment[(2 + i) * PACKET_SIZE..(3 + i) * PACKET_SIZE];
            assert_eq!(&packet[..6], &[0x47, 0x01, 0x00, 0x30 | i as u8, 183, 0]);
            assert!(packet[6..].iter().all(|&b| b == 0xff));
        }
    }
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
                    read: Box::new(|_| Ok(Vec::new())),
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

    #[test]
    fn iframe_simulation_matches_keyframe_packet_span() {
        let avcc = vec![
            1, 0x42, 0xc0, 0x1e, 0xff, 0xe1, 0, 4, 0x67, 0x42, 0xc0, 0x1e, 1, 0, 2, 0x68, 0xce,
        ];
        let frame = Frame {
            size: 7,
            duration: 90000,
            key_frame: 1,
            ..Default::default()
        };
        let info = MediaInfo {
            media_type: MediaType::Video,
            codec_id: CodecId::AVC,
            extra_data: avcc.clone(),
            ..Default::default()
        };
        let segment = build_segment(
            &[InTrack {
                info,
                frames: vec![frame],
                base: 0,
                read: Box::new(|_| Ok(vec![0, 0, 0, 3, 0x65, 0x11, 0x22])),
            }],
            0,
        )
        .unwrap();
        let points = simulate_iframes(
            &[SimTrack {
                media_type: MediaType::Video,
                codec_id: CodecId::AVC,
                extra_data: avcc,
                frames: vec![frame],
                ..Default::default()
            }],
            &[SimSegment {
                index: 0,
                repeat: 1,
                duration: 1000,
            }],
            1000,
            1000,
        )
        .unwrap();
        assert_eq!(
            points,
            vec![IframePoint {
                segment_index: 0,
                duration_ms: 1000,
                offset: 376,
                size: 188
            }]
        );
        assert_eq!(segment.len(), 18 * PACKET_SIZE);
        assert_eq!(segment[points[0].offset as usize], 0x47);
    }
}
