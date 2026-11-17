//! Go-compatible JSON encoding for the public DTOs.
//!
//! `serde_json`'s default formatter and Go's `encoding/json` differ in the
//! STRING escaping they emit, even when the decoded value is identical:
//!
//! | input            | Go (`json.Marshal`) | `serde_json::to_string` |
//! |------------------|---------------------|-------------------------|
//! | `<`, `>`, `&`    | `\u003c` etc.       | the raw character       |
//! | U+2028, U+2029   | `\u2028`, `\u2029`  | the raw character       |
//!
//! Go's encoder HTML-escapes `<`, `>`, `&` by default (`json.Marshal` passes
//! `escapeHTML=true`) and escapes the two JavaScript line terminators
//! unconditionally. Both are *valid* JSON either way, but a consumer that
//! compares wire bytes — a golden file, a cache key, a byte-for-byte diff
//! against the Go server — needs Go's exact spelling.
//!
//! [`to_string`] and [`to_string_pretty`] close that gap: they run the same
//! `serde` serialization through a formatter that writes strings the way Go
//! does. Every other byte (numbers, booleans, layout) comes from `serde_json`,
//! and the escaping of quotes, backslashes and control characters already
//! agrees with Go (`\n`, `\r`, `\t`, `\b`, `\f`, `\u00XX` with lower-case hex).
//!
//! A byte string that is not valid UTF-8 is covered too: Go's encoder walks a
//! string one rune at a time and writes each invalid byte as the ESCAPE
//! `\ufffd`, which a Rust `String` cannot express. [`crate::source::Id`]
//! therefore emits [`crate::gofmt::json_string`]'s already-escaped literal as a
//! `serde_json` raw fragment when its ID is invalid, so an invalid ID is
//! byte-identical as well (see `Id`'s `Serialize` implementation). For a valid
//! ID — the normal case — it is a plain string and the formatter below applies
//! Go's escaping.
//!
//! ```
//! use vod::api::json;
//! # use serde::Serialize;
//! #[derive(Serialize)]
//! struct Title<'a> { title: &'a str }
//! let doc = Title { title: "Fast & Furious" };
//! assert_eq!(
//!     json::to_string(&doc).unwrap(),
//!     r#"{"title":"Fast \u0026 Furious"}"#
//! );
//! ```
use serde::Serialize;
use serde_json::ser::{CharEscape, CompactFormatter, Formatter, PrettyFormatter};
use std::io;

/// Go's `json.Marshal` for a value that derives `Serialize`.
pub fn to_string<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
    let mut buffer = Vec::new();
    to_writer(&mut buffer, value)?;
    // serde_json only ever writes valid UTF-8 through the formatter.
    Ok(String::from_utf8(buffer).expect("serde_json wrote valid UTF-8"))
}

/// Go's `json.MarshalIndent(v, "", "  ")` for a value that derives `Serialize`.
pub fn to_string_pretty<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
    let mut buffer = Vec::new();
    value.serialize(&mut serde_json::Serializer::with_formatter(
        &mut buffer,
        GoFormatter::new(PrettyFormatter::new()),
    ))?;
    Ok(String::from_utf8(buffer).expect("serde_json wrote valid UTF-8"))
}

/// Serialize into `writer` with Go's string escaping.
pub fn to_writer<W, T>(writer: W, value: &T) -> serde_json::Result<()>
where
    W: io::Write,
    T: Serialize + ?Sized,
{
    let mut serializer =
        serde_json::Serializer::with_formatter(writer, GoFormatter::new(CompactFormatter {}));
    value.serialize(&mut serializer)
}

/// A `serde_json` formatter that wraps another one (compact or pretty) and
/// rewrites string fragments the way Go's `encoding/json` does.
///
/// `serde_json` splits a string into runs it considers safe and individual
/// escaped characters. The characters Go escapes beyond that set — `<`, `>`,
/// `&`, U+2028 and U+2029 — arrive inside a "safe" run, so they are handled in
/// `write_string_fragment`; every other escape (quote, backslash, the short
/// control escapes, `\u00XX`) already matches Go and keeps the wrapped
/// formatter's output.
pub struct GoFormatter<F> {
    inner: F,
}

impl<F> GoFormatter<F> {
    pub fn new(inner: F) -> GoFormatter<F> {
        GoFormatter { inner }
    }
}

/// Delegates every formatting decision except string fragments to the wrapped
/// formatter, so layout (indentation, separators) is unchanged.
macro_rules! delegate_formatter {
    ($($method:ident($($arg:ident: $ty:ty),*);)*) => {
        $(
            fn $method<W>(&mut self, writer: &mut W $(, $arg: $ty)*) -> io::Result<()>
            where
                W: ?Sized + io::Write,
            {
                self.inner.$method(writer $(, $arg)*)
            }
        )*
    };
}

impl<F: Formatter> Formatter for GoFormatter<F> {
    delegate_formatter! {
        write_null();
        write_bool(value: bool);
        write_i8(value: i8);
        write_i16(value: i16);
        write_i32(value: i32);
        write_i64(value: i64);
        write_i128(value: i128);
        write_u8(value: u8);
        write_u16(value: u16);
        write_u32(value: u32);
        write_u64(value: u64);
        write_u128(value: u128);
        write_f32(value: f32);
        write_f64(value: f64);
        write_number_str(value: &str);
        begin_string();
        end_string();
        write_char_escape(char_escape: CharEscape);
        write_byte_array(value: &[u8]);
        begin_array();
        end_array();
        begin_array_value(first: bool);
        end_array_value();
        begin_object();
        end_object();
        begin_object_key(first: bool);
        end_object_key();
        begin_object_value();
        end_object_value();
        write_raw_fragment(fragment: &str);
    }

    fn write_string_fragment<W>(&mut self, writer: &mut W, fragment: &str) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        let mut start = 0;
        for (index, ch) in fragment.char_indices() {
            let escape: &[u8] = match ch {
                '<' => b"\\u003c",
                '>' => b"\\u003e",
                '&' => b"\\u0026",
                '\u{2028}' => b"\\u2028",
                '\u{2029}' => b"\\u2029",
                _ => continue,
            };
            if start < index {
                writer.write_all(&fragment.as_bytes()[start..index])?;
            }
            writer.write_all(escape)?;
            start = index + ch.len_utf8();
        }
        if start < fragment.len() {
            writer.write_all(&fragment.as_bytes()[start..])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Serialize;

    /// The expected strings below were produced by `json.Marshal` (go1.26.2),
    /// including the invalid-UTF-8 rows Go's string type can carry.
    fn go_marshal(value: &str) -> String {
        #[derive(Serialize)]
        struct T<'a>(&'a str);
        to_string(&T(value)).unwrap()
    }

    #[test]
    fn escapes_exactly_like_go() {
        for (value, want) in [
            ("plain", r#""plain""#),
            ("a<b>c&d", r#""a\u003cb\u003ec\u0026d""#),
            (
                "tab\there\nnl\rcr\u{8}bs\u{c}fs",
                r#""tab\there\nnl\rcr\bbs\ffs""#,
            ),
            ("\u{2028}\u{2029}", r#""\u2028\u2029""#),
            (r#"quote"back\slash"#, r#""quote\"back\\slash""#),
            ("\u{7f} del", "\"\u{7f} del\""),
            ("eur \u{20ac} ok", "\"eur \u{20ac} ok\""),
            // A valid replacement character stays raw: Go only escapes the
            // bytes it could not decode.
            ("replacement \u{fffd} char", "\"replacement \u{fffd} char\""),
            ("\u{1}\u{b}\u{1f}", r#""\u0001\u000b\u001f""#),
            ("a\u{0}b", r#""a\u0000b""#),
            ("\u{e9}\u{20ac}\u{1f600}", "\"\u{e9}\u{20ac}\u{1f600}\""),
        ] {
            assert_eq!(go_marshal(value), want, "value {value:?}");
        }
    }

    #[test]
    fn pretty_output_keeps_go_escaping_and_go_layout() {
        #[derive(Serialize)]
        struct Doc<'a> {
            title: &'a str,
            tags: Vec<&'a str>,
        }
        let doc = Doc {
            title: "Fast & Furious",
            tags: vec!["a<b", "c>d"],
        };
        let want = "{\n  \"title\": \"Fast \\u0026 Furious\",\n  \"tags\": [\n    \"a\\u003cb\",\n    \"c\\u003ed\"\n  ]\n}";
        assert_eq!(to_string_pretty(&doc).unwrap(), want);
        assert_eq!(
            to_string(&doc).unwrap(),
            r#"{"title":"Fast \u0026 Furious","tags":["a\u003cb","c\u003ed"]}"#
        );
    }

    #[test]
    fn object_keys_are_escaped_too() {
        // serde_json routes a map key through the same string formatter, so a
        // title used as a key is escaped as Go escapes it.
        let mut map = std::collections::BTreeMap::new();
        map.insert("a&b", 1u8);
        assert_eq!(to_string(&map).unwrap(), r#"{"a\u0026b":1}"#);
    }

    #[test]
    fn an_invalid_utf8_id_matches_go_marshal_byte_for_byte() {
        // Go: json.Marshal(struct{ ID string `json:"id"` }{string(b"a\xffb")})
        // -> {"id":"a\ufffdb"} — the invalid byte becomes the ESCAPE, not the
        // U+FFFD character, and a real U+FFFD in the name stays raw.
        use crate::source::Id;
        for (id, want) in [
            (&b"a\xffb"[..], "{\"id\":\"a\\ufffdb\""),
            (&b"a\xff&b"[..], "{\"id\":\"a\\ufffd\\u0026b\""),
            (&b"<\xff>"[..], "{\"id\":\"\\u003c\\ufffd\\u003e\""),
            // Valid UTF-8 before the invalid byte stays raw.
            (
                b"caf\xc3\xa9\xff".as_slice(),
                "{\"id\":\"caf\u{e9}\\ufffd\"",
            ),
        ] {
            let info = crate::api::MediaInfo {
                id: Id::from(id),
                ..Default::default()
            };
            let json = to_string(&info).unwrap();
            assert!(json.starts_with(want), "{id:?}: {json}");
            // The default serde_json formatter (which a derive cannot redirect)
            // sees the same bytes: Id escapes its own invalid bytes before the
            // formatter runs.
            assert_eq!(serde_json::to_string(&info).unwrap(), json, "{id:?}");
        }
        let real = crate::api::MediaInfo {
            id: Id::from("a\u{fffd}b"),
            ..Default::default()
        };
        assert!(to_string(&real)
            .unwrap()
            .starts_with("{\"id\":\"a\u{fffd}b\""));
        let invalid = crate::api::MediaInfo {
            id: Id::from(&b"a\xffb"[..]),
            ..Default::default()
        };
        assert_eq!(serde_json::to_value(&invalid).unwrap()["id"], "a\u{fffd}b");
    }

    #[test]
    fn a_media_info_pins_the_wire_shape() {
        let info = crate::api::MediaInfo {
            id: crate::source::Id::from("movie.mp4"),
            container: "mp4".into(),
            duration_ms: 12_000,
            ..Default::default()
        };
        let json = to_string(&info).unwrap();
        assert!(
            json.starts_with(r#"{"id":"movie.mp4","container":"mp4""#),
            "{json}"
        );
        assert!(json.contains(r#""duration_ms":12000"#), "{json}");
        // The derived serde_json output remains a valid JSON document with the
        // same decoded value; only its string escaping differs.
        let decoded: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded["id"], "movie.mp4");
    }
}
