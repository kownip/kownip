use super::ebml::*;
use crate::{error::Error, media};
pub struct FragmentParams<'a> {
    pub track: &'a media::Track,
    pub frames: &'a [media::Frame],
    pub first_dts: u64,
    pub timescale: u32,
    pub read: &'a dyn Fn(&media::Frame) -> Result<Vec<u8>, Error>,
}
fn timecode(dts: u64, delay: u32, scale: u32) -> u64 {
    media::rescale_time(dts + delay as u64, scale, 1000)
}
fn block_header(size: u32, time: i16, key: bool) -> Vec<u8> {
    let mut out = vec![];
    id(&mut out, SIMPLE_BLOCK);
    num(&mut out, size as u64 + 4, 0);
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
            timecode(rel, f.pts_delay, p.timescale) as i16,
            f.key_frame != 0 || audio,
        ));
        rel += f.duration as u64;
    }
    let tc = timecode(
        p.first_dts,
        p.frames.first().map_or(0, |f| f.pts_delay),
        p.timescale,
    );
    let blocks = p.frames.iter().zip(&headers);
    let size = (2 + uint_size(tc)) as u64
        + blocks
            .map(|(f, h)| h.len() as u64 + f.size as u64)
            .sum::<u64>();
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
}
