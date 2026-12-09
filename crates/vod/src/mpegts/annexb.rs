use crate::{codec, error::Error, media};
pub struct AnnexB {
    nal_len: usize,
    mask: u8,
    aud_type: u8,
    aud: &'static [u8],
    extra: Vec<u8>,
}
impl AnnexB {
    pub fn new(info: &media::MediaInfo) -> Result<Self, Error> {
        let (nal_len, mask, aud_type, aud, extra) = match info.codec_id {
            media::CodecId::AVC => {
                let cfg = codec::parse_avcc(&info.extra_data)?;
                (
                    cfg.nal_packet_size_length,
                    0x1f,
                    9,
                    &b"\0\0\0\x01\x09\xf0"[..],
                    codec::nal_units_to_annex_b(&cfg),
                )
            }
            media::CodecId::HEVC => {
                let cfg = codec::parse_hvcc(&info.extra_data)?;
                (
                    cfg.nal_packet_size_length,
                    0x7e,
                    0x46,
                    &b"\0\0\0\x01\x46\x01\x50"[..],
                    codec::hvcc_nal_units(&cfg),
                )
            }
            _ => {
                return Err(Error::new(format!(
                    "mpegts: video codec {} not supported in TS",
                    info.codec_id.0
                )))
            }
        };
        if !(1..=4).contains(&nal_len) {
            return Err(Error::new(format!(
                "mpegts: invalid nal packet size length {nal_len}"
            )));
        }
        Ok(Self {
            nal_len: nal_len as usize,
            mask,
            aud_type,
            aud,
            extra,
        })
    }
    /// The bytes of the parameter sets, which go before each key frame.
    pub fn extra_len(&self) -> usize {
        self.extra.len()
    }
    #[cfg(test)]
    pub fn transform(&self, frame: &[u8], key: bool) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        self.transform_into(frame, key, &mut out)?;
        Ok(out)
    }
    /// Writes the Annex B form of `frame` into `out`, which it clears first.
    pub fn transform_into(&self, frame: &[u8], key: bool, out: &mut Vec<u8>) -> Result<(), Error> {
        out.clear();
        out.extend_from_slice(self.aud);
        if key {
            out.extend_from_slice(&self.extra);
        }
        let mut left = frame.len() as i64;
        let mut pos = 0;
        let mut first = true;
        while pos < frame.len() {
            if frame.len() - pos < self.nal_len {
                break;
            }
            let mut size = 0u32;
            for _ in 0..self.nal_len {
                size = (size << 8) | frame[pos] as u32;
                pos += 1;
            }
            if size == 0 {
                return Err(Error::new("mpegts: zero size NAL packet"));
            }
            if pos >= frame.len() {
                break;
            }
            if frame[pos] & self.mask == self.aud_type {
                pos = pos.saturating_add(size as usize).min(frame.len());
                continue;
            }
            let marker = if first {
                first = false;
                &[0, 0, 0, 1][..]
            } else {
                &[0, 0, 1][..]
            };
            left -= marker.len() as i64;
            out.extend_from_slice(marker);
            let n = (size as usize).min(frame.len() - pos);
            left -= n as i64;
            out.extend_from_slice(&frame[pos..pos + n]);
            pos += n;
        }
        if self.nal_len == 4 {
            if left < 0 {
                return Err(Error::new(format!(
                    "mpegts: frame exceeded calculated size by {} bytes",
                    -left
                )));
            }
            out.resize(out.len() + left as usize, 0);
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn single_nal_and_key_setup() {
        let avcc = vec![
            1, 0x42, 0xc0, 0x1e, 0xff, 0xe1, 0, 4, 0x67, 0x42, 0xc0, 0x1e, 1, 0, 2, 0x68, 0xce,
        ];
        let a = AnnexB::new(&media::MediaInfo {
            codec_id: media::CodecId::AVC,
            extra_data: avcc,
            ..Default::default()
        })
        .unwrap();
        let frame = [0, 0, 0, 3, 0x65, 0x11, 0x22];
        assert_eq!(
            a.transform(&frame, false).unwrap(),
            [0, 0, 0, 1, 9, 0xf0, 0, 0, 0, 1, 0x65, 0x11, 0x22]
        );
        assert_eq!(
            a.transform(&frame, true).unwrap(),
            [
                0, 0, 0, 1, 9, 0xf0, 0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x1e, 0, 0, 0, 1, 0x68, 0xce, 0,
                0, 0, 1, 0x65, 0x11, 0x22
            ]
        );
    }
}
