//! Go formatting verbs that `format!` has no equivalent for.

/// `strconv.Quote` (what `%q` prints for a string).
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x0b' => out.push_str("\\v"),
            c if is_print(c) => out.push(c),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c if (c as u32) < 0x10000 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out.push('"');
    out
}

/// `%q` on a `[]byte`: like [`quote`], with every byte that is not valid UTF-8
/// written as `\xNN`.
pub fn quote_bytes(b: &[u8]) -> String {
    let mut out = String::from("\"");
    let mut rest = b;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(s) => {
                out.push_str(&quote(s)[1..quote(s).len() - 1]);
                break;
            }
            Err(e) => {
                let (good, bad) = rest.split_at(e.valid_up_to());
                if !good.is_empty() {
                    let q = quote(std::str::from_utf8(good).unwrap());
                    out.push_str(&q[1..q.len() - 1]);
                }
                out.push_str(&format!("\\x{:02x}", bad[0]));
                rest = &bad[1..];
            }
        }
    }
    out.push('"');
    out
}

/// Go's conversion of arbitrary bytes to a `string` for JSON: every invalid
/// UTF-8 byte becomes U+FFFD, one replacement per byte, as `encoding/json`
/// iterates with `utf8.DecodeRuneInString`. (Rust's `from_utf8_lossy` collapses
/// a maximal invalid subsequence into one replacement, which differs for
/// truncated multi-byte sequences.)
pub fn lossy_utf8(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len());
    let mut rest = b;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(s) => {
                out.push_str(s);
                break;
            }
            Err(e) => {
                let good = e.valid_up_to();
                out.push_str(std::str::from_utf8(&rest[..good]).unwrap());
                out.push('\u{fffd}');
                // DecodeRuneInString consumes one byte on an invalid encoding,
                // including a truncated but otherwise valid prefix.
                rest = &rest[good + 1..];
            }
        }
    }
    out
}

/// Go's `encoding/json` string literal for arbitrary bytes, *including* the
/// bytes of an invalid UTF-8 sequence.
///
/// `json.Marshal` walks a Go string one rune at a time. A valid rune is
/// written as itself except for the characters its encoder always escapes:
/// `"` and `\`, the short control escapes (`\b`, `\f`, `\n`, `\r`, `\t`), any
/// other code point below U+0020 as `\u00XX`, `<`, `>` and `&` (`escapeHTML`
/// is on for `json.Marshal`), and U+2028/U+2029. An invalid byte decodes as
/// U+FFFD with size 1 and is written as the ESCAPE `\ufffd` — not the
/// character. That is the one difference a `String` cannot express, so the
/// bytes are encoded here and handed to serde as a raw JSON fragment.
pub fn json_string(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len() + 2);
    out.push('"');
    let mut rest = b;
    while !rest.is_empty() {
        let (ch, size) = match std::str::from_utf8(rest) {
            Ok(s) => {
                // The whole remainder is valid; encode its first char.
                let ch = s.chars().next().expect("non-empty remainder");
                (Some(ch), ch.len_utf8())
            }
            Err(e) => {
                let good = e.valid_up_to();
                if good > 0 {
                    let ch = std::str::from_utf8(&rest[..good])
                        .unwrap()
                        .chars()
                        .next()
                        .unwrap();
                    (Some(ch), ch.len_utf8())
                } else {
                    (None, 1)
                }
            }
        };
        match ch {
            None => out.push_str("\\ufffd"),
            Some('"') => out.push_str("\\\""),
            Some('\\') => out.push_str("\\\\"),
            Some('\u{8}') => out.push_str("\\b"),
            Some('\u{c}') => out.push_str("\\f"),
            Some('\n') => out.push_str("\\n"),
            Some('\r') => out.push_str("\\r"),
            Some('\t') => out.push_str("\\t"),
            Some('<') => out.push_str("\\u003c"),
            Some('>') => out.push_str("\\u003e"),
            Some('&') => out.push_str("\\u0026"),
            Some('\u{2028}') => out.push_str("\\u2028"),
            Some('\u{2029}') => out.push_str("\\u2029"),
            Some(c) if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            Some(c) => out.push(c),
        }
        rest = &rest[size..];
    }
    out.push('"');
    out
}

/// An approximation of `unicode.IsPrint` (no general-category tables in std):
/// controls, the common format and separator characters, private use and
/// noncharacters are not printable.
pub(crate) fn is_print(c: char) -> bool {
    let u = c as u32;
    if u < 0x80 {
        return (0x20..0x7f).contains(&u);
    }
    !(c.is_control()
        || u == 0xa0
        || u == 0xad
        || (0x2000..=0x200f).contains(&u)
        || (0x2028..=0x202f).contains(&u)
        || (0x205f..=0x206f).contains(&u)
        || u == 0x3000
        || u == 0x1680
        || u == 0xfeff
        || (0xfff9..=0xfffb).contains(&u)
        || (0xe000..=0xf8ff).contains(&u)
        || (0xfdd0..=0xfdef).contains(&u)
        || (u & 0xfffe) == 0xfffe
        || u >= 0xf0000)
}

#[cfg(test)]
mod tests {
    use super::{json_string, lossy_utf8, quote, quote_bytes};

    #[test]
    fn quote_matches_go() {
        assert_eq!(quote("movie.mp4"), "\"movie.mp4\"");
        assert_eq!(quote("movie\x00.mp4"), "\"movie\\x00.mp4\"");
        assert_eq!(quote("a\\b\"c\n"), "\"a\\\\b\\\"c\\n\"");
        assert_eq!(quote("é"), "\"é\"");
        assert_eq!(quote("\u{a0}"), "\"\\u00a0\"");
    }

    #[test]
    fn quote_bytes_matches_go_percent_q() {
        assert_eq!(quote_bytes(b"movie.mp4"), "\"movie.mp4\"");
        assert_eq!(quote_bytes(b"movie\xff.mp4"), "\"movie\\xff.mp4\"");
        assert_eq!(quote_bytes(b"\xff\xfe"), "\"\\xff\\xfe\"");
        assert_eq!(quote_bytes("é".as_bytes()), "\"é\"");
    }

    #[test]
    fn json_string_matches_go_marshal() {
        // Expected values are the output of `json.Marshal` of the same string
        // (go1.26.2): `encoding/json` replaces each invalid byte with the
        // ESCAPE \ufffd, HTML-escapes <, > and &, and always escapes U+2028
        // and U+2029.
        for (input, want) in [
            (b"plain".as_slice(), "\"plain\""),
            (b"movie\xff.mp4", "\"movie\\ufffd.mp4\""),
            (b"\xe2\x82", "\"\\ufffd\\ufffd\""),
            (
                b"<>&\xe2\x80\xa8\xe2\x80\xa9",
                "\"\\u003c\\u003e\\u0026\\u2028\\u2029\"",
            ),
            (
                "replacement \u{fffd} char".as_bytes(),
                "\"replacement \u{fffd} char\"",
            ),
            (b"\"\\\x08\x0c\x01", "\"\\\"\\\\\\b\\f\\u0001\""),
            ("é€😀".as_bytes(), "\"é€😀\""),
        ] {
            assert_eq!(json_string(input), want, "input {input:?}");
        }
    }

    #[test]
    fn lossy_utf8_replaces_one_byte_at_a_time() {
        assert_eq!(lossy_utf8(b"movie.mp4"), "movie.mp4");
        assert_eq!(lossy_utf8(b"movie\xff.mp4"), "movie\u{fffd}.mp4");
        // A truncated two-byte sequence is two invalid bytes for Go; Rust's
        // `from_utf8_lossy` would produce one replacement.
        assert_eq!(lossy_utf8(b"\xe2\x82"), "\u{fffd}\u{fffd}");
        assert_eq!(lossy_utf8("é".as_bytes()), "é");
    }
}
