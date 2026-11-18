use super::ebml::*;
use crate::{error::Error, media};
pub struct FragmentParams<'a> {
    pub track: &'a media::Track,
    pub frames: &'a [media::Frame],
    pub first_dts: u64,
    pub timescale: u32,
    pub read: &'a dyn Fn(&media::Frame) -> Result<Vec<u8>, Error>,
}
fn cluster_timecode(dts: u64, delay: u32, scale: u32) -> u64 {
    media::rescale_time(dts.wrapping_add(delay as u64), scale, 1000)
}
fn block_timecode(dts: u64, delay: u32, scale: u32) -> i16 {
    media::rescale_time(dts.wrapping_add(delay as u64), scale, 1000) as i16
}
fn block_header(size: u32, time: i16, key: bool) -> Vec<u8> {
    let mut out = vec![];
    id(&mut out, SIMPLE_BLOCK);
    num(&mut out, size.wrapping_add(4) as u64, 0);
    out.push(0x81);
    out.extend_from_slice(&time.to_be_bytes());
    out.push(if key { 0x80 } else { 0 });
    out
}
pub fn assemble_fragment(p: &FragmentParams<'_>) -> Result<Vec<u8>, Error> {
    if p.timescale == 0 {
        return Err(Error::new("webm: fragment needs a nonzero timescale"));
    }
    let audio = p.track.media_info.media_type == media::MediaType::Audio;
    let mut rel = 0u64;
    let mut headers = vec![];
    for f in p.frames {
        headers.push(block_header(
            f.size,
            block_timecode(rel, f.pts_delay, p.timescale),
            f.key_frame != 0 || audio,
        ));
        rel = rel.wrapping_add(f.duration as u64);
    }
    let tc = cluster_timecode(
        p.first_dts,
        p.frames.first().map_or(0, |f| f.pts_delay),
        p.timescale,
    );
    let size = p
        .frames
        .iter()
        .zip(&headers)
        .fold((2 + uint_size(tc)) as u64, |s, (f, h)| {
            s.wrapping_add(h.len() as u64).wrapping_add(f.size as u64)
        });
    let mut out = Vec::new();
    id(&mut out, CLUSTER);
    num(&mut out, size, 0);
    uint_element(&mut out, CLUSTER_TC, tc);
    for (i, (f, h)) in p.frames.iter().zip(headers).enumerate() {
        out.extend_from_slice(&h);
        let payload = (p.read)(f)?;
        if payload.len() as u64 != f.size as u64 {
            return Err(Error::new(format!(
                "webm: frame {i} payload is {} bytes, table says {}",
                payload.len(),
                f.size
            )));
        }
        out.extend_from_slice(&payload);
    }
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn synth_frames(n: usize, dur: u32) -> Vec<media::Frame> {
        let mut offset = 0;
        (0..n)
            .map(|i| {
                let f = media::Frame {
                    offset,
                    size: 100 + i as u32,
                    key_frame: (i == 0) as u32,
                    duration: dur,
                    pts_delay: 0,
                };
                offset += f.size as u64;
                f
            })
            .collect()
    }
    fn vint_len(b: u8) -> usize {
        b.leading_zeros() as usize + 1
    }
    #[test]
    fn video_frame_coverage_and_audio_flags() {
        let frames = synth_frames(5, 3000);
        let track = media::Track::default();
        let read = |f: &media::Frame| Ok(vec![0x40 + (f.size - 100) as u8; f.size as usize]);
        let body = assemble_fragment(&FragmentParams {
            track: &track,
            frames: &frames,
            first_dts: 360000,
            timescale: 90000,
            read: &read,
        })
        .unwrap();
        assert_eq!(&body[..4], &[0x1f, 0x43, 0xb6, 0x75]);
        let mut pos = 4 + vint_len(body[4]);
        assert_eq!(&body[pos..pos + 4], &[0xe7, 0x82, 0x0f, 0xa0]);
        pos += 4;
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(body[pos], 0xa3);
            pos += 1;
            let n = vint_len(body[pos]);
            let mut declared = (body[pos] & (0xff >> n)) as u64;
            for k in 1..n {
                declared = declared << 8 | body[pos + k] as u64;
            }
            pos += n;
            assert_eq!(declared, 4 + f.size as u64);
            assert_eq!(body[pos], 0x81);
            assert_eq!(
                i16::from_be_bytes([body[pos + 1], body[pos + 2]]),
                [0, 33, 67, 100, 133][i]
            );
            assert_eq!(body[pos + 3], if i == 0 { 0x80 } else { 0 });
            pos += 4;
            assert!(body[pos..pos + f.size as usize]
                .iter()
                .all(|&b| b == 0x40 + i as u8));
            pos += f.size as usize;
        }
        assert_eq!(pos, body.len());
        let mut audio = media::Track::default();
        audio.media_info.media_type = media::MediaType::Audio;
        let frames = synth_frames(3, 1800)
            .into_iter()
            .map(|mut f| {
                f.key_frame = 0;
                f
            })
            .collect::<Vec<_>>();
        let body = assemble_fragment(&FragmentParams {
            track: &audio,
            frames: &frames,
            first_dts: 0,
            timescale: 90000,
            read: &read,
        })
        .unwrap();
        let mut pos = 4 + vint_len(body[4]) + 3;
        for f in &frames {
            pos += 1;
            pos += vint_len(body[pos]);
            pos += 3;
            assert_eq!(body[pos], 0x80);
            pos += 1 + f.size as usize;
        }
    }
    #[test]
    fn reference_block_empty_selection_and_timecodes() {
        assert_eq!(
            block_header(12697, 0, true),
            [0xa3, 0x71, 0x9d, 0x81, 0, 0, 0x80]
        );
        let track = media::Track::default();
        let read = |_: &media::Frame| Ok(vec![]);
        let body = assemble_fragment(&FragmentParams {
            track: &track,
            frames: &[],
            first_dts: 1080000,
            timescale: 90000,
            read: &read,
        })
        .unwrap();
        assert_eq!(body, [0x1f, 0x43, 0xb6, 0x75, 0x84, 0xe7, 0x82, 0x2e, 0xe0]);
        for (d, w) in [(360000, 4000), (0, 0), (1080000, 12000)] {
            assert_eq!(cluster_timecode(d, 0, 90000), w);
        }
    }
}
