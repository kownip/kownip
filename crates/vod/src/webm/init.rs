use super::ebml::*;
use crate::{error::Error, media};
#[derive(Clone, Debug, Default)]
pub struct InitParams {
    pub track: media::Track,
    pub track_uid: u64,
}
fn codec_id(c: media::CodecId) -> Result<&'static str, Error> {
    use media::CodecId as C;
    match c {
        C::VP8 => Ok("V_VP8"),
        C::VP9 => Ok("V_VP9"),
        C::AV1 => Ok("V_AV1"),
        C::Vorbis => Ok("A_VORBIS"),
        C::Opus => Ok("A_OPUS"),
        _ => Err(Error::new(format!(
            "webm: codec {} has no Matroska CodecID",
            c.0
        ))),
    }
}
fn opus_private(info: &media::MediaInfo) -> Vec<u8> {
    if info.extra_data.len() >= 19 && &info.extra_data[..8] == b"OpusHead" {
        return info.extra_data.clone();
    }
    let (channels, rate) = info
        .audio
        .as_ref()
        .map_or((0, 0), |a| (a.channels, a.sample_rate));
    let skip = u16::try_from(media::mul_div(info.codec_delay, 48000, 0, 1_000_000_000))
        .unwrap_or(u16::MAX);
    let mut out = b"OpusHead".to_vec();
    out.extend_from_slice(&[1, channels as u8]);
    out.extend_from_slice(&skip.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0]);
    out
}
pub fn build_init_segment(p: &InitParams) -> Result<Vec<u8>, Error> {
    let t = &p.track;
    let info = &t.media_info;
    let codec = codec_id(info.codec_id)?;
    let typ = match info.media_type {
        media::MediaType::Video => 1,
        media::MediaType::Audio => 2,
        _ => {
            return Err(Error::new(format!(
                "webm: media type {} is not servable over WebM",
                info.media_type.0
            )))
        }
    };
    let private = if info.codec_id == media::CodecId::Opus {
        opus_private(info)
    } else if info.media_type == media::MediaType::Audio {
        info.extra_data.clone()
    } else {
        vec![]
    };
    let mut out = EBML_HEADER.to_vec();
    id(&mut out, SEGMENT);
    out.extend_from_slice(&[1, 255, 255, 255, 255, 255, 255, 255]);
    master(&mut out, INFO, |out| {
        uint_element(out, TIMECODE_SCALE, 1000000);
        id(out, DURATION);
        float(out, info.duration_millis as f64);
        id(out, MUXING_APP);
        bytes(out, b"nginx-vod-module");
        id(out, WRITING_APP);
        bytes(out, b"nginx-vod-module");
    });
    master(&mut out, TRACKS, |out| {
        master(out, TRACK_ENTRY, |out| {
            uint_element(out, TRACK_NUMBER, 1);
            uint_element(out, TRACK_UID, p.track_uid);
            id(out, TRACK_CODEC_ID);
            bytes(out, codec.as_bytes());
            if info.codec_delay != 0 {
                uint_element(out, CODEC_DELAY, info.codec_delay);
            }
            if !private.is_empty() {
                id(out, CODEC_PRIVATE);
                bytes(out, &private);
            }
            uint_element(out, TRACK_TYPE, typ);
            if info.media_type == media::MediaType::Video {
                master(out, TRACK_VIDEO, |out| {
                    let (w, h) = info
                        .video
                        .as_ref()
                        .map_or((0, 0), |v| (v.width as u64, v.height as u64));
                    uint_element(out, PIXEL_WIDTH, w);
                    uint_element(out, PIXEL_HEIGHT, h);
                });
            } else {
                master(out, TRACK_AUDIO, |out| {
                    let (rate, channels, depth) = info.audio.as_ref().map_or((0, 0, 0), |a| {
                        (a.sample_rate, a.channels, a.bits_per_sample)
                    });
                    id(out, SAMPLING_FREQ);
                    float(out, rate as f64);
                    uint_element(out, CHANNELS, channels as u64);
                    if depth != 0 {
                        uint_element(out, BIT_DEPTH, depth as u64);
                    }
                });
            }
        })
    });
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opus_private_rebuild_and_passthrough() {
        let mut info = media::MediaInfo {
            media_type: media::MediaType::Audio,
            codec_id: media::CodecId::Opus,
            codec_delay: 6500000,
            extra_data: vec![0, 2, 1, 0x38, 0, 0, 0xbb, 0x80, 0, 0, 0],
            audio: Some(Box::new(media::AudioInfo {
                channels: 1,
                sample_rate: 48000,
                ..Default::default()
            })),
            ..Default::default()
        };
        let want = b"OpusHead\x01\x01\x38\x01\x80\xbb\x00\x00\x00\x00\x00";
        assert_eq!(opus_private(&info), want);
        info.extra_data = want.to_vec();
        assert_eq!(opus_private(&info), want);
    }
}
#[cfg(test)]
mod roundtrip_tests {
    use super::*;
    fn children(buf: &[u8]) -> Vec<(u32, &[u8])> {
        let mut c = crate::ebml::Cursor::over(buf);
        let mut out = vec![];
        while c.pos < c.end {
            let (id, _) = c.read_id().unwrap();
            let size = c.read_size(false).unwrap() as usize;
            let start = c.pos;
            out.push((id, &buf[start..start + size]));
            c.pos += size;
        }
        out
    }
    fn find<'a>(items: &[(u32, &'a [u8])], id: u32) -> Option<&'a [u8]> {
        items.iter().find(|p| p.0 == id).map(|p| p.1)
    }
    fn uint(buf: &[u8]) -> u64 {
        assert!(!buf.is_empty() && buf.len() <= 8);
        buf.iter().fold(0, |v, &b| v << 8 | b as u64)
    }
    fn float(buf: &[u8]) -> f64 {
        f64::from_bits(uint(buf))
    }
    fn segment(body: &[u8]) -> &[u8] {
        let mut c = crate::ebml::Cursor::over(body);
        let header = c.parse_header().unwrap();
        assert_eq!(header.doc_type, b"webm");
        assert_eq!(c.read_id().unwrap().0, SEGMENT);
        let len = c.read_size(false).unwrap() as usize;
        assert_eq!(c.pos + len, body.len());
        &body[c.pos..]
    }
    #[test]
    fn video_init_roundtrip() {
        let track = media::Track {
            media_info: media::MediaInfo {
                media_type: media::MediaType::Video,
                codec_id: media::CodecId::VP9,
                timescale: 90000,
                duration_millis: 12000,
                video: Some(Box::new(media::VideoInfo {
                    width: 640,
                    height: 360,
                    ..Default::default()
                })),
                ..Default::default()
            },
            ..Default::default()
        };
        let body = build_init_segment(&InitParams {
            track,
            track_uid: 12345,
        })
        .unwrap();
        assert!(body.starts_with(EBML_HEADER));
        let off = EBML_HEADER.len();
        assert_eq!(
            &body[off..off + 12],
            &[0x18, 0x53, 0x80, 0x67, 1, 255, 255, 255, 255, 255, 255, 255]
        );
        let top = children(segment(&body));
        assert_eq!(
            top.iter().map(|v| v.0).collect::<Vec<_>>(),
            vec![INFO, TRACKS]
        );
        assert_eq!(body[off + 16], 1);
        let info = children(top[0].1);
        assert_eq!(uint(find(&info, TIMECODE_SCALE).unwrap()), 1000000);
        assert_eq!(float(find(&info, DURATION).unwrap()), 12000.0);
        let tracks = children(top[1].1);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].0, TRACK_ENTRY);
        let fields = children(tracks[0].1);
        assert_eq!(uint(find(&fields, TRACK_NUMBER).unwrap()), 1);
        assert_eq!(uint(find(&fields, TRACK_UID).unwrap()), 12345);
        assert_eq!(find(&fields, TRACK_CODEC_ID).unwrap(), b"V_VP9");
        assert_eq!(uint(find(&fields, TRACK_TYPE).unwrap()), 1);
        assert!(find(&fields, CODEC_PRIVATE).is_none());
        assert!(find(&fields, CODEC_DELAY).is_none());
        let video = children(find(&fields, TRACK_VIDEO).unwrap());
        assert_eq!(uint(find(&video, PIXEL_WIDTH).unwrap()), 640);
        assert_eq!(uint(find(&video, PIXEL_HEIGHT).unwrap()), 360);
    }
    #[test]
    fn audio_init_roundtrip() {
        let track = media::Track {
            media_info: media::MediaInfo {
                media_type: media::MediaType::Audio,
                codec_id: media::CodecId::Opus,
                codec_delay: 6500000,
                duration_millis: 12007,
                audio: Some(Box::new(media::AudioInfo {
                    channels: 1,
                    sample_rate: 48000,
                    ..Default::default()
                })),
                ..Default::default()
            },
            ..Default::default()
        };
        let body = build_init_segment(&InitParams {
            track,
            track_uid: 999,
        })
        .unwrap();
        let top = children(segment(&body));
        let entries = children(find(&top, TRACKS).unwrap());
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, TRACK_ENTRY);
        let fields = children(entries[0].1);
        assert_eq!(find(&fields, TRACK_CODEC_ID).unwrap(), b"A_OPUS");
        assert_eq!(uint(find(&fields, TRACK_TYPE).unwrap()), 2);
        assert_eq!(uint(find(&fields, CODEC_DELAY).unwrap()), 6500000);
        let private = find(&fields, CODEC_PRIVATE).unwrap();
        assert_eq!(private.len(), 19);
        assert_eq!(&private[..8], b"OpusHead");
        let audio = children(find(&fields, TRACK_AUDIO).unwrap());
        assert_eq!(float(find(&audio, SAMPLING_FREQ).unwrap()), 48000.0);
        assert_eq!(uint(find(&audio, CHANNELS).unwrap()), 1);
        assert!(find(&audio, BIT_DEPTH).is_none());
    }
}
