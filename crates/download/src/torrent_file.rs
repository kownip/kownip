//! The info hash of a torrent: the SHA-1 of the bencoded `info` dictionary,
//! or the `btih` of a magnet link. A torrent client names its items by it, so
//! moss needs it to find a torrent again after adding it.

use sha1::{Digest, Sha1};

/// The info hash of a `.torrent` file, lower-case hex; `None` when the file
/// is not a bencoded dictionary with an `info` key.
pub fn info_hash_of_file(bytes: &[u8]) -> Option<String> {
    if bytes.first() != Some(&b'd') {
        return None;
    }
    let mut pos = 1;
    while *bytes.get(pos)? != b'e' {
        let (key, after_key) = byte_string(bytes, pos)?;
        let end = skip(bytes, after_key, 0)?;
        if key == b"info" {
            if bytes.get(after_key) != Some(&b'd') {
                return None;
            }
            return Some(hex::encode(Sha1::digest(&bytes[after_key..end])));
        }
        pos = end;
    }
    None
}

/// The info hash of a magnet link (`xt=urn:btih:` with 40 hex digits or 32
/// base32 letters), lower-case hex.
pub fn info_hash_of_magnet(magnet: &str) -> Option<String> {
    let query = magnet.strip_prefix("magnet:?")?;
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        if !key.eq_ignore_ascii_case("xt") {
            return None;
        }
        let value = value.replace("%3A", ":").replace("%3a", ":");
        let hash = value
            .strip_prefix("urn:btih:")
            .or_else(|| value.strip_prefix("URN:BTIH:"))?;
        if hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            Some(hash.to_ascii_lowercase())
        } else if hash.len() == 32 {
            base32(hash).map(hex::encode)
        } else {
            None
        }
    })
}

const MAX_DEPTH: usize = 64;

/// The end of the bencoded value at `pos`.
fn skip(b: &[u8], pos: usize, depth: usize) -> Option<usize> {
    if depth > MAX_DEPTH {
        return None;
    }
    match *b.get(pos)? {
        b'i' => {
            let len = b[pos..].iter().position(|&c| c == b'e')?;
            Some(pos + len + 1)
        }
        b'l' | b'd' => {
            let mut p = pos + 1;
            while *b.get(p)? != b'e' {
                p = skip(b, p, depth + 1)?;
            }
            Some(p + 1)
        }
        b'0'..=b'9' => byte_string(b, pos).map(|(_, end)| end),
        _ => None,
    }
}

/// The byte string at `pos` (`4:spam`) and the position after it.
fn byte_string(b: &[u8], pos: usize) -> Option<(&[u8], usize)> {
    let colon = pos + b.get(pos..)?.iter().position(|&c| c == b':')?;
    let len: usize = std::str::from_utf8(&b[pos..colon]).ok()?.parse().ok()?;
    let start = colon + 1;
    let end = start.checked_add(len)?;
    Some((b.get(start..end)?, end))
}

/// RFC 4648 base32 (no padding) to bytes.
fn base32(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 5 / 8);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = match c.to_ascii_uppercase() {
            c @ b'A'..=b'Z' => c - b'A',
            c @ b'2'..=b'7' => c - b'2' + 26,
            _ => return None,
        };
        buffer = (buffer << 5) | u32::from(v);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
}
