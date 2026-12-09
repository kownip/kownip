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

#[cfg(test)]
mod tests {
    use super::*;

    // TestParseLacesHeaderLen from internal/mkv/lacing_test.go.
    #[test]
    fn parse_laces_header_len() {
        let mut continued = vec![1, 0xff, 5];
        continued.extend(vec![0xa0; 260]);
        continued.extend(vec![0xb0; 7]);
        let cases: Vec<(u8, Vec<u8>, Vec<u32>, usize, Vec<u8>)> = vec![
            (
                0,
                vec![0xaa, 0xbb, 0xcc],
                vec![3],
                0,
                vec![0xaa, 0xbb, 0xcc],
            ),
            (
                4,
                vec![3, 0xa0, 0xa1, 0xb0, 0xb1, 0xc0, 0xc1, 0xd0, 0xd1],
                vec![2, 2, 2, 2],
                1,
                vec![0xa0, 0xa1],
            ),
            (
                2,
                vec![1, 3, 0xa0, 0xa1, 0xa2, 0xb0],
                vec![3, 1],
                2,
                vec![0xa0, 0xa1, 0xa2],
            ),
            (2, continued, vec![260, 7], 3, vec![0xa0; 260]),
            (
                6,
                vec![1, 0x83, 0xa0, 0xa1, 0xa2, 0xb0],
                vec![3, 1],
                2,
                vec![0xa0, 0xa1, 0xa2],
            ),
        ];
        for (flags, payload, expected, header, data) in cases {
            let (sizes, actual_header) = parse_laces(&payload, flags).unwrap();
            assert_eq!(actual_header, header);
            assert_eq!(sizes, expected);
            assert_eq!(&payload[header..header + sizes[0] as usize], data);
        }
    }
}
