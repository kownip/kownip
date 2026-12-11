// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/nntp/src/article.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
use std::str::FromStr;

use bytes::Bytes;

/// Upper bound on one decoded article; real articles are around 1 MiB.
pub const MAX_DECODED_LEN: usize = 32 * 1024 * 1024;

/// A decoded yEnc article body.
#[derive(Debug, Clone)]
pub struct Body {
    pub data: Bytes,
    /// Zero-based offset of `data` within the file.
    pub offset: u64,
    /// Size of the whole file from `=ybegin size=`.
    pub file_size: u64,
    /// One-based part number, for multipart posts.
    pub part: Option<u32>,
    /// Number of parts the file was posted in, from `=ybegin total=`.
    pub total: Option<u32>,
    /// File name from `=ybegin name=`.
    pub name: Option<String>,
}

/// Value of `key=` in a `=y…` header line. Stops at `name=`, which is always last and
/// may contain spaces.
fn raw_field<'a>(line: &'a [u8], key: &[u8]) -> Option<&'a str> {
    let value = line
        .trim_ascii_end()
        .split(|&b| b == b' ')
        .take_while(|token| !token.starts_with(b"name="))
        .find_map(|token| token.strip_prefix(key)?.strip_prefix(b"="))?;
    std::str::from_utf8(value).ok()
}

pub fn field<T: FromStr>(line: &[u8], key: &[u8]) -> Option<T> {
    raw_field(line, key)?.parse().ok()
}

pub fn crc_field(line: &[u8], key: &[u8]) -> Option<u32> {
    u32::from_str_radix(raw_field(line, key)?, 16).ok()
}

/// Value of `name=` in a `=ybegin` line (always the last field, may contain spaces).
pub fn name_field(line: &[u8]) -> Option<String> {
    let trimmed = line.trim_ascii_end();
    let needle = b" name=";
    let pos = trimmed.windows(needle.len()).position(|w| w == needle)?;
    let raw = &trimmed[pos + needle.len()..];
    let name = String::from_utf8_lossy(raw).trim().to_owned();
    (!name.is_empty()).then_some(name)
}
