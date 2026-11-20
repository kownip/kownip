//! Season and episode forms inside one token: `S01E05`, `S01E05E06`, `S01`,
//! `1x05`, `E05`, `EP05`, `05v2`.

/// A season-and-episode token.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct SeasonEpisodes {
    pub season: Option<u32>,
    pub episodes: Vec<u32>,
    pub version: Option<u8>,
}

/// Reads a run of ASCII digits at the start of `b`, at most `max` long.
fn number(b: &[u8], max: usize) -> Option<(u32, usize)> {
    let n = b.iter().take_while(|c| c.is_ascii_digit()).count();
    if n == 0 || n > max {
        return None;
    }
    let mut v: u32 = 0;
    for &c in &b[..n] {
        v = v * 10 + u32::from(c - b'0');
    }
    Some((v, n))
}

/// An optional `v2` suffix; `Some(None)` when the rest is empty.
fn version_suffix(b: &[u8]) -> Option<Option<u8>> {
    match b {
        [] => Some(None),
        [b'v' | b'V', d @ b'1'..=b'9'] => Some(Some(d - b'0')),
        _ => None,
    }
}

/// `S01`, `S01E05`, `S01E05E06`, `S01E05-E06` (one token: the dash is a
/// separator, so this sees `S01E05`), `S2024E05`, `s01e05v2`.
pub(crate) fn sxxexx(t: &str) -> Option<SeasonEpisodes> {
    let b = t.as_bytes();
    if b.len() < 2 || !matches!(b[0], b's' | b'S') {
        return None;
    }
    let (season, n) = number(&b[1..], 4)?;
    let mut i = 1 + n;
    let mut eps = Vec::new();
    while i < b.len() && matches!(b[i], b'e' | b'E') {
        i += 1;
        if i < b.len() && matches!(b[i], b'p' | b'P') {
            i += 1;
        }
        let (e, n) = number(&b[i..], 4)?;
        eps.push(e);
        i += n;
    }
    // A split episode: `S01E05a`.
    if !eps.is_empty()
        && i < b.len()
        && matches!(b[i], b'a'..=b'd' | b'A'..=b'D')
        && !matches!(b.get(i + 1), Some(c) if c.is_ascii_alphanumeric() && *c != b'v')
    {
        i += 1;
    }
    let version = version_suffix(&b[i..])?;
    Some(SeasonEpisodes {
        season: Some(season),
        episodes: eps,
        version,
    })
}

/// `1x05`, `01x05x06`. Not a resolution such as `1920x1080`.
pub(crate) fn nxn(t: &str) -> Option<SeasonEpisodes> {
    let b = t.as_bytes();
    let (season, n) = number(b, 2)?;
    let mut i = n;
    let mut eps = Vec::new();
    while i < b.len() && matches!(b[i], b'x' | b'X') {
        i += 1;
        let (e, n) = number(&b[i..], 3)?;
        if n < 2 {
            return None;
        }
        eps.push(e);
        i += n;
    }
    if eps.is_empty() {
        return None;
    }
    let version = version_suffix(&b[i..])?;
    Some(SeasonEpisodes {
        season: Some(season),
        episodes: eps,
        version,
    })
}

/// `E05`, `EP05`, `Ep.05` is two tokens and handled by the caller; `E05E06`.
pub(crate) fn exx(t: &str) -> Option<SeasonEpisodes> {
    let b = t.as_bytes();
    if b.len() < 2 || !matches!(b[0], b'e' | b'E') {
        return None;
    }
    let mut i = 0;
    let mut eps = Vec::new();
    while i < b.len() && matches!(b[i], b'e' | b'E') {
        i += 1;
        if i < b.len() && matches!(b[i], b'p' | b'P') {
            i += 1;
        }
        let (e, n) = number(&b[i..], 4)?;
        eps.push(e);
        i += n;
    }
    let version = version_suffix(&b[i..])?;
    Some(SeasonEpisodes {
        season: None,
        episodes: eps,
        version,
    })
}

/// A bare number with an optional version: `05`, `1071`, `05v2`.
pub(crate) fn bare(t: &str) -> Option<(u32, Option<u8>)> {
    let b = t.as_bytes();
    let (v, n) = number(b, 4)?;
    let version = version_suffix(&b[n..])?;
    Some((v, version))
}
