use super::ERR_BAD_DATA;
use crate::{ebml, error::Error};

fn bad(message: &str) -> Error {
    Error::wrap(
        format!("mkv_parse_laces: {message}: {}", *ERR_BAD_DATA),
        &ERR_BAD_DATA,
    )
}
fn wrap(message: &str, err: Error) -> Error {
    Error::wrap(format!("mkv_parse_laces: {message}: {err}"), &err)
}

/// Return sample sizes and the length of the lace header.
pub(super) fn parse_laces(payload: &[u8], flags: u8) -> Result<(Vec<u32>, usize), Error> {
    let Ok(len) = u32::try_from(payload.len()) else {
        return Err(bad("the block is too large"));
    };
    let lace_type = (flags & 6) >> 1;
    if lace_type == 0 {
        return Ok((vec![len], 0));
    }
    if lace_type == 2 {
        if payload.is_empty() {
            return Err(bad("invalid fixed size lace"));
        }
        let count = payload[0] as usize + 1;
        let rest = payload.len() - 1;
        if !rest.is_multiple_of(count) {
            return Err(bad("invalid fixed size lace"));
        }
        return Ok((vec![(rest / count) as u32; count], 1));
    }
    if payload.is_empty() {
        return Err(bad("overflow while reading number of laces"));
    }
    let count = payload[0] as usize + 1;
    if count > super::MAX_LACES {
        return Err(bad("too many laces"));
    }
    let mut sizes = vec![0u32; count];
    let mut rest = &payload[1..];
    let mut total = 0u64;
    if lace_type == 1 {
        for size in sizes.iter_mut().take(count - 1) {
            loop {
                if rest.is_empty() {
                    return Err(bad("overflow while reading xiph lace size"));
                }
                let b = rest[0];
                rest = &rest[1..];
                *size += b as u32;
                if b != 0xff {
                    break;
                }
            }
            total += *size as u64;
        }
    } else {
        let mut c = ebml::Cursor::over(rest);
        let (num, _) = c
            .read_num(4, true)
            .map_err(|e| wrap("initial lace size", e))?;
        if num > u32::MAX as u64 {
            return Err(bad("invalid ebml lace size"));
        }
        sizes[0] = num as u32;
        total = num;
        rest = &rest[c.pos..];
        for i in 1..count - 1 {
            let mut c = ebml::Cursor::over(rest);
            let (num, n) = c
                .read_num(4, true)
                .map_err(|e| wrap("lace size delta", e))?;
            let delta = num as i64 - ((1i64 << (7 * n - 1)) - 1);
            if delta > (u32::MAX - sizes[i - 1]) as i64 {
                return Err(bad("invalid ebml lace delta too big"));
            }
            if delta < -(sizes[i - 1] as i64) {
                return Err(bad("invalid ebml lace delta too small"));
            }
            sizes[i] = (sizes[i - 1] as i64 + delta) as u32;
            total += sizes[i] as u64;
            rest = &rest[c.pos..];
        }
    }
    if (rest.len() as u64) < total {
        return Err(bad("laces total size overflows size left"));
    }
    sizes[count - 1] = (rest.len() as u64 - total) as u32;
    Ok((sizes, payload.len() - rest.len()))
}
