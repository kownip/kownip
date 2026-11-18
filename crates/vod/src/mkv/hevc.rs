use crate::{codec, error::Error};

/// Recover VPS, SPS and PPS arrays from a length-prefixed access unit when
/// the Matroska CodecPrivate contains an empty hvcC configuration.
pub fn complete_hevc_config(extra: &[u8], mut sample: &[u8]) -> Result<Vec<u8>, Error> {
    let cfg = codec::parse_hvcc(extra)?;
    if extra.len() != 23 || extra[22] != 0 {
        return Ok(extra.to_vec());
    }
    let mut sets: [Vec<&[u8]>; 3] = Default::default();
    let width = cfg.nal_packet_size_length as usize;
    while !sample.is_empty() {
        if sample.len() < width {
            return Err(Error::new("mkv: truncated HEVC NAL length"));
        }
        let n = sample[..width].iter().fold(0u64, |v, b| v << 8 | *b as u64);
        sample = &sample[width..];
        if n < 2 || n > sample.len() as u64 {
            return Err(Error::new(format!("mkv: invalid HEVC NAL length {n}")));
        }
        let unit = &sample[..n as usize];
        let typ = (unit[0] >> 1) & 63;
        if (32..=34).contains(&typ) {
            if n > 65535 {
                return Err(Error::new("mkv: HEVC parameter set too large"));
            }
            sets[(typ - 32) as usize].push(unit);
        }
        sample = &sample[n as usize..];
    }
    for (i, units) in sets.iter().enumerate() {
        if units.is_empty() || units.len() > 65535 {
            return Err(Error::new(format!(
                "mkv: missing or excessive HEVC parameter sets of type {}",
                i + 32
            )));
        }
    }
    let mut out = extra.to_vec();
    out[22] = 3;
    for (i, units) in sets.iter().enumerate() {
        out.push(0x80 | (i as u8 + 32));
        out.extend_from_slice(&(units.len() as u16).to_be_bytes());
        for unit in units {
            out.extend_from_slice(&(unit.len() as u16).to_be_bytes());
            out.extend_from_slice(unit);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{media, mp4};

    // TestCompleteHEVCConfig from internal/mkv/hevc_test.go.
    #[test]
    fn complete_hevc_config_test() {
        let extra = [
            0x01, 0x02, 0x20, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 0x96, 0xf0, 0, 0xfc, 0xfd, 0xfa, 0xfa,
            0x17, 0xf9, 0x4f, 0,
        ];
        let original = extra;
        for width in 1..=4 {
            let mut header = extra;
            header[21] = header[21] & 0xfc | (width - 1) as u8;
            let units: [&[u8]; 4] = [&[64, 1, 11], &[66, 1, 22], &[68, 1, 33], &[38, 1, 44]];
            let mut sample = Vec::new();
            for unit in units {
                sample.extend_from_slice(&(unit.len() as u32).to_be_bytes()[4 - width..]);
                sample.extend_from_slice(unit);
            }
            let repaired = complete_hevc_config(&header, &sample).unwrap();
            let cfg = codec::parse_hvcc(&repaired).unwrap();
            for (i, unit) in units[..3].iter().enumerate() {
                assert_eq!(cfg.arrays[&(32 + i as u8)], vec![unit.to_vec()]);
            }
            let init = mp4::build_init_segment(&mp4::InitSegmentParams {
                tracks: vec![media::Track {
                    media_info: media::MediaInfo {
                        media_type: media::MediaType::Video,
                        codec_id: media::CodecId::HEVC,
                        format: u32::from_le_bytes(*b"hvc1"),
                        timescale: 1000,
                        extra_data: repaired.clone(),
                        video: Some(Box::new(media::VideoInfo {
                            width: 3840,
                            height: 2160,
                            ..Default::default()
                        })),
                        ..Default::default()
                    },
                    ..Default::default()
                }],
                duration_millis: 1000,
                ..Default::default()
            })
            .unwrap();
            let mut expected = b"hvcC".to_vec();
            expected.extend_from_slice(&repaired);
            assert!(init.windows(expected.len()).any(|w| w == expected));
            assert_eq!(complete_hevc_config(&repaired, &[]).unwrap(), repaired);
            for bad in [&[][..], &sample[..sample.len() - 1], &sample[..width + 3]] {
                assert!(complete_hevc_config(&header, bad).is_err());
            }
        }
        assert_eq!(extra, original);
        assert!(complete_hevc_config(&[1], &[]).is_err());
    }
}
