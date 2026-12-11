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
