use crate::media::{CodecId, MediaType, Track};

pub const PACKET_SIZE: usize = 188;
pub const PCR_PID: u32 = 0x100;
pub const PMT_PID: u32 = 0xfff;
pub const PRIVATE_STREAM_1_SID: u8 = 0xbd;
pub const FIRST_AUDIO_SID: u8 = 0xc0;
pub const FIRST_VIDEO_SID: u8 = 0xe0;
pub const STREAM_TYPE_AVC: u8 = 0x1b;
pub const STREAM_TYPE_HEVC: u8 = 0x06;
pub const STREAM_TYPE_AAC: u8 = 0x0f;
pub const STREAM_TYPE_MP3: u8 = 0x03;
pub const STREAM_TYPE_AC3: u8 = 0x81;
pub const STREAM_TYPE_DTS: u8 = 0x82;
pub const STREAM_TYPE_ID3: u8 = 0x15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stream {
    pub media_type: MediaType,
    pub pid: u32,
    pub sid: u8,
    pub stream_type: u8,
}

pub fn assign_streams(tracks: &[Track]) -> Vec<Stream> {
    let mut streams = Vec::with_capacity(tracks.len() + 1);
    let (mut pid, mut video_sid, mut audio_sid) = (PCR_PID, FIRST_VIDEO_SID, FIRST_AUDIO_SID);
    for track in tracks {
        let info = &track.media_info;
        let (sid, stream_type) = if info.media_type == MediaType::Video {
            let sid = video_sid;
            video_sid = video_sid.wrapping_add(1);
            (
                sid,
                if info.codec_id == CodecId::HEVC {
                    STREAM_TYPE_HEVC
                } else {
                    STREAM_TYPE_AVC
                },
            )
        } else {
            let sid = audio_sid;
            audio_sid = audio_sid.wrapping_add(1);
            let kind = match info.codec_id {
                CodecId::MP3 => STREAM_TYPE_MP3,
                CodecId::DTS => STREAM_TYPE_DTS,
                CodecId::AC3 | CodecId::EAC3 => STREAM_TYPE_AC3,
                _ => STREAM_TYPE_AAC,
            };
            (sid, kind)
        };
        streams.push(Stream {
            media_type: info.media_type,
            pid,
            sid,
            stream_type,
        });
        pid = pid.wrapping_add(1);
    }
    streams.push(Stream {
        media_type: MediaType::None,
        pid,
        sid: PRIVATE_STREAM_1_SID,
        stream_type: STREAM_TYPE_ID3,
    });
    streams
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= (b as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04c1_1db7
            } else {
                crc << 1
            };
        }
    }
    crc
}

pub fn pat_pmt_header(streams: &[Stream], segment_index: u32) -> Vec<u8> {
    const PAT: &[u8] = &[
        0x47, 0x40, 0x00, 0x10, 0x00, 0x00, 0xb0, 0x0d, 0x00, 0x01, 0xc1, 0x00, 0x00, 0x00, 0x01,
        0xef, 0xff, 0x36, 0x90, 0xe2, 0x3d,
    ];
    const PMT: &[u8] = &[
        0x47, 0x4f, 0xff, 0x10, 0x00, 0x02, 0xb0, 0x00, 0x00, 0x01, 0xc1, 0x00, 0x00, 0xe1, 0x00,
        0xf0, 0x11, 0x25, 0x0f, 0xff, 0xff, 0x49, 0x44, 0x33, 0x20, 0xff, 0x49, 0x44, 0x33, 0x20,
        0x00, 0x1f, 0x00, 0x01,
    ];
    let mut out = vec![0xff; 2 * PACKET_SIZE];
    out[..PAT.len()].copy_from_slice(PAT);
    out[3] |= (segment_index & 15) as u8;
    let pmt = &mut out[PACKET_SIZE..];
    pmt[..PMT.len()].copy_from_slice(PMT);
    pmt[3] |= (segment_index & 15) as u8;
    let mut pos = PMT.len();
    for stream in streams {
        let entry: &[u8] = match stream.stream_type {
            STREAM_TYPE_HEVC => &[
                0x06, 0xe0, 0x00, 0xf0, 0x06, 0x05, 0x04, 0x48, 0x45, 0x56, 0x43,
            ],
            STREAM_TYPE_AVC => &[0x1b, 0xe0, 0x00, 0xf0, 0x00],
            STREAM_TYPE_AAC => &[0x0f, 0xe0, 0x00, 0xf0, 0x00],
            STREAM_TYPE_MP3 => &[0x03, 0xe0, 0x00, 0xf0, 0x00],
            STREAM_TYPE_DTS => &[0x82, 0xe0, 0x00, 0xf0, 0x00],
            STREAM_TYPE_AC3 => &[0x81, 0xe0, 0x00, 0xf0, 0x00],
            STREAM_TYPE_ID3 => &[
                0x15, 0xe0, 0x00, 0xf0, 0x0f, 0x26, 0x0d, 0xff, 0xff, 0x49, 0x44, 0x33, 0x20, 0xff,
                0x49, 0x44, 0x33, 0x20, 0x00, 0x0f,
            ],
            _ => panic!("unknown MPEG-TS stream type"),
        };
        pmt[pos..pos + entry.len()].copy_from_slice(entry);
        pmt[pos + 1] = (pmt[pos + 1] & 0xe0) | ((stream.pid >> 8) & 0x1f) as u8;
        pmt[pos + 2] = stream.pid as u8;
        pos += entry.len();
    }
    let length = pos - 4;
    pmt[6] = (pmt[6] & 0xfc) | ((length >> 8) & 3) as u8;
    pmt[7] = length as u8;
    let crc = crc32(&pmt[5..pos]);
    pmt[pos..pos + 4].copy_from_slice(&crc.to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::MediaInfo;

    fn streams() -> Vec<Stream> {
        assign_streams(&[
            Track {
                media_info: MediaInfo {
                    media_type: MediaType::Video,
                    codec_id: CodecId::AVC,
                    ..Default::default()
                },
                ..Default::default()
            },
            Track {
                media_info: MediaInfo {
                    media_type: MediaType::Audio,
                    codec_id: CodecId::AAC,
                    ..Default::default()
                },
                ..Default::default()
            },
        ])
    }
    #[test]
    fn assign_streams_test() {
        assert_eq!(
            streams(),
            vec![
                Stream {
                    media_type: MediaType::Video,
                    pid: 0x100,
                    sid: 0xe0,
                    stream_type: 0x1b
                },
                Stream {
                    media_type: MediaType::Audio,
                    pid: 0x101,
                    sid: 0xc0,
                    stream_type: 0x0f
                },
                Stream {
                    media_type: MediaType::None,
                    pid: 0x102,
                    sid: 0xbd,
                    stream_type: 0x15
                },
            ]
        );
    }
    #[test]
    fn pat_packet() {
        let hdr = pat_pmt_header(&streams(), 0);
        let want = [
            0x47, 0x40, 0x00, 0x10, 0x00, 0x00, 0xb0, 0x0d, 0x00, 0x01, 0xc1, 0x00, 0x00, 0x00,
            0x01, 0xef, 0xff, 0x36, 0x90, 0xe2, 0x3d,
        ];
        assert_eq!(&hdr[..want.len()], &want);
        assert!(hdr[want.len()..PACKET_SIZE].iter().all(|&b| b == 0xff));
        let hdr = pat_pmt_header(&streams(), 3);
        assert_eq!(hdr[3] & 15, 3);
        assert_eq!(hdr[PACKET_SIZE + 3] & 15, 3);
    }
    #[test]
    fn pmt_packet() {
        let hdr = pat_pmt_header(&streams(), 0);
        let want = [
            0x47, 0x4f, 0xff, 0x10, 0x00, 0x02, 0xb0, 0x3c, 0x00, 0x01, 0xc1, 0x00, 0x00, 0xe1,
            0x00, 0xf0, 0x11, 0x25, 0x0f, 0xff, 0xff, 0x49, 0x44, 0x33, 0x20, 0xff, 0x49, 0x44,
            0x33, 0x20, 0x00, 0x1f, 0x00, 0x01, 0x1b, 0xe1, 0x00, 0xf0, 0x00, 0x0f, 0xe1, 0x01,
            0xf0, 0x00, 0x15, 0xe1, 0x02, 0xf0, 0x0f, 0x26, 0x0d, 0xff, 0xff, 0x49, 0x44, 0x33,
            0x20, 0xff, 0x49, 0x44, 0x33, 0x20, 0x00, 0x0f, 0x22, 0xbb, 0x5b, 0x1a,
        ];
        let pmt = &hdr[PACKET_SIZE..];
        assert_eq!(&pmt[..want.len()], &want);
        assert!(pmt[want.len()..].iter().all(|&b| b == 0xff));
    }
}
