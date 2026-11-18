//! Go-compatible JSON encoding.
//!
//! moss's clients and its recorded responses were produced by Go's
//! `encoding/json`, so the bytes have to match it, not `serde_json`'s defaults:
//!
//! - Go escapes `<`, `>`, `&`, U+2028 and U+2029 inside strings (and object
//!   keys); serde does not.
//! - Go prints floats in exponent form only below 1e-6 and at or above 1e21,
//!   and always signs the exponent (`1e+21`, `1e-7`); serde prints `1e21`.
//! - `Encoder.Encode` (used for every response body) ends the value with a
//!   newline. `Marshal` (used for ETag revisions) does not.
//! - Struct fields keep declaration order and map keys are sorted (serde_json's
//!   default map is a `BTreeMap`, so that part comes for free).
//!
//! [`encode`] and [`marshal`] are the only JSON encoders moss handlers should
//! use; [`crate::platform::api::write_json`] goes through [`encode`].

use std::cell::Cell;
use std::io;
use std::rc::Rc;

use serde::Serialize;
use serde_json::ser::{CharEscape, Formatter};
use thiserror::Error;

/// A JSON encoding failure, in Go's vocabulary.
#[derive(Debug, Error)]
pub enum Error {
    /// The value could not be encoded.
    #[error("json: {0}")]
    Serialize(#[from] serde_json::Error),
    /// A NaN or infinite float, which JSON cannot hold. Go refuses these too.
    #[error("json: unsupported value: {0}")]
    UnsupportedValue(&'static str),
}

/// Formats a value as Go's `encoding/json` would, without the trailing newline.
pub fn marshal<T>(value: &T) -> Result<Vec<u8>, Error>
where
    T: Serialize + ?Sized,
{
    let mut out = Vec::new();
    marshal_to(value, &mut out)?;
    Ok(out)
}

/// Formats a value and appends it to `out`, as [`marshal`] would.
pub fn marshal_to<T>(value: &T, out: &mut Vec<u8>) -> Result<(), Error>
where
    T: Serialize + ?Sized,
{
    let non_finite = Rc::new(Cell::new(None));
    let formatter = GoFormatter {
        non_finite: Rc::clone(&non_finite),
    };
    let mut serializer = serde_json::Serializer::with_formatter(&mut *out, formatter);
    value.serialize(&mut serializer)?;
    if let Some(name) = non_finite.get() {
        return Err(Error::UnsupportedValue(name));
    }
    Ok(())
}

/// Formats a value the way Go's `json.Encoder.Encode` does: the value followed
/// by one newline. This is what every moss response body uses.
pub fn encode<T>(value: &T) -> Result<Vec<u8>, Error>
where
    T: Serialize + ?Sized,
{
    let mut out = Vec::new();
    encode_to(value, &mut out)?;
    Ok(out)
}

/// Formats a value and appends it and a newline to `out`, as [`encode`] would.
pub fn encode_to<T>(value: &T, out: &mut Vec<u8>) -> Result<(), Error>
where
    T: Serialize + ?Sized,
{
    marshal_to(value, out)?;
    out.push(b'\n');
    Ok(())
}

/// Formats a value the way Go's `json.MarshalIndent(v, "", "  ")` does: two
/// spaces of indentation, the same string escaping as [`marshal`], and no
/// trailing newline. The OpenAPI JSON document is served in this shape.
pub fn marshal_indent<T>(value: &T) -> Result<Vec<u8>, Error>
where
    T: Serialize + ?Sized,
{
    let mut out = Vec::new();
    let non_finite = Rc::new(Cell::new(None));
    let formatter = GoPrettyFormatter {
        inner: serde_json::ser::PrettyFormatter::with_indent(b"  "),
        non_finite: Rc::clone(&non_finite),
    };
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
    value.serialize(&mut serializer)?;
    if let Some(name) = non_finite.get() {
        return Err(Error::UnsupportedValue(name));
    }
    Ok(out)
}

/// The shortest Go-format float64 text, as `strconv.AppendFloat(v, fmt, -1, 64)`
/// with `json`'s choice of `f` or `e`.
pub fn format_float(value: f64) -> String {
    let abs = value.abs();
    if abs != 0.0 && !(1e-6..1e21).contains(&abs) {
        return go_exponent(format!("{value:e}"));
    }
    format!("{value}")
}

/// As [`format_float`], for a value that came from a Go `float32` field: the
/// shortest digits that round-trip through 32 bits.
pub fn format_float32(value: f32) -> String {
    let abs = value.abs();
    if abs != 0.0 && !(1e-6..1e21).contains(&abs) {
        return go_exponent(format!("{value:e}"));
    }
    format!("{value}")
}

/// Rewrites Rust's `1e21` / `1e-7` as Go's `1e+21` / `1e-7`: the exponent
/// always carries a sign and no leading zeros. (Go's encoder strips the leading
/// zero from a two-digit negative exponent, so this is its post-cleanup form.)
fn go_exponent(rust: String) -> String {
    match rust.split_once('e') {
        Some((mantissa, exponent)) => {
            let value: i32 = exponent.parse().unwrap_or(0);
            let sign = if value < 0 { '-' } else { '+' };
            format!("{mantissa}e{sign}{}", value.unsigned_abs())
        }
        None => rust,
    }
}

/// The Go-compatible JSON formatter.
struct GoFormatter {
    non_finite: Rc<Cell<Option<&'static str>>>,
}

/// [`GoFormatter`] with Go's `MarshalIndent` layout.
struct GoPrettyFormatter {
    inner: serde_json::ser::PrettyFormatter<'static>,
    non_finite: Rc<Cell<Option<&'static str>>>,
}

impl Formatter for GoPrettyFormatter {
    fn write_string_fragment<W>(&mut self, writer: &mut W, fragment: &str) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        write_go_unicode_fragment(writer, fragment)
    }

    fn write_char_escape<W>(&mut self, writer: &mut W, char_escape: CharEscape) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        GoFormatter {
            non_finite: Rc::clone(&self.non_finite),
        }
        .write_char_escape(writer, char_escape)
    }

    fn write_f64<W>(&mut self, writer: &mut W, value: f64) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        GoFormatter {
            non_finite: Rc::clone(&self.non_finite),
        }
        .write_f64(writer, value)
    }

    fn write_f32<W>(&mut self, writer: &mut W, value: f32) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        GoFormatter {
            non_finite: Rc::clone(&self.non_finite),
        }
        .write_f32(writer, value)
    }

    fn write_null<W>(&mut self, writer: &mut W) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.write_null(writer)
    }

    fn write_bool<W>(&mut self, writer: &mut W, value: bool) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.write_bool(writer, value)
    }

    fn write_i8<W>(&mut self, writer: &mut W, value: i8) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.write_i8(writer, value)
    }

    fn write_i16<W>(&mut self, writer: &mut W, value: i16) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.write_i16(writer, value)
    }

    fn write_i32<W>(&mut self, writer: &mut W, value: i32) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.write_i32(writer, value)
    }

    fn write_i64<W>(&mut self, writer: &mut W, value: i64) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.write_i64(writer, value)
    }

    fn write_u8<W>(&mut self, writer: &mut W, value: u8) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.write_u8(writer, value)
    }

    fn write_u16<W>(&mut self, writer: &mut W, value: u16) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.write_u16(writer, value)
    }

    fn write_u32<W>(&mut self, writer: &mut W, value: u32) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.write_u32(writer, value)
    }

    fn write_u64<W>(&mut self, writer: &mut W, value: u64) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.write_u64(writer, value)
    }

    fn write_number_str<W>(&mut self, writer: &mut W, value: &str) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.write_number_str(writer, value)
    }

    fn begin_string<W>(&mut self, writer: &mut W) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.begin_string(writer)
    }

    fn end_string<W>(&mut self, writer: &mut W) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.end_string(writer)
    }

    fn begin_array<W>(&mut self, writer: &mut W) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.begin_array(writer)
    }

    fn end_array<W>(&mut self, writer: &mut W) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.end_array(writer)
    }

    fn begin_array_value<W>(&mut self, writer: &mut W, first: bool) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.begin_array_value(writer, first)
    }

    fn end_array_value<W>(&mut self, writer: &mut W) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.end_array_value(writer)
    }

    fn begin_object<W>(&mut self, writer: &mut W) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.begin_object(writer)
    }

    fn end_object<W>(&mut self, writer: &mut W) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.end_object(writer)
    }

    fn begin_object_key<W>(&mut self, writer: &mut W, first: bool) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.begin_object_key(writer, first)
    }

    fn end_object_key<W>(&mut self, writer: &mut W) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.end_object_key(writer)
    }

    fn begin_object_value<W>(&mut self, writer: &mut W) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.begin_object_value(writer)
    }

    fn end_object_value<W>(&mut self, writer: &mut W) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        self.inner.end_object_value(writer)
    }
}

/// Writes `value` in decimal, as Go's `strconv.AppendInt` does.
fn write_i64<W>(writer: &mut W, value: i64) -> io::Result<()>
where
    W: io::Write + ?Sized,
{
    let mut buffer = itoa::Buffer::new();
    writer.write_all(buffer.format(value).as_bytes())
}

/// Writes `value` in decimal, as Go's `strconv.AppendUint` does.
fn write_u64<W>(writer: &mut W, value: u64) -> io::Result<()>
where
    W: io::Write + ?Sized,
{
    let mut buffer = itoa::Buffer::new();
    writer.write_all(buffer.format(value).as_bytes())
}

/// Writes `s`, escaping the five characters Go escapes beyond what serde does.
fn write_go_fragment<W>(writer: &mut W, fragment: &str) -> io::Result<()>
where
    W: io::Write + ?Sized,
{
    let bytes = fragment.as_bytes();
    let mut start = 0;
    for (i, b) in bytes.iter().enumerate() {
        let escape: Option<&[u8]> = match b {
            b'<' => Some(b"\\u003c"),
            b'>' => Some(b"\\u003e"),
            b'&' => Some(b"\\u0026"),
            _ => None,
        };
        if let Some(escape) = escape {
            writer.write_all(&bytes[start..i])?;
            writer.write_all(escape)?;
            start = i + 1;
        }
    }
    writer.write_all(&bytes[start..])?;
    Ok(())
}

/// Writes `s` with Go's escaping for U+2028 and U+2029, which sit outside ASCII
/// and therefore need a char-level pass.
fn write_go_unicode_fragment<W>(writer: &mut W, fragment: &str) -> io::Result<()>
where
    W: io::Write + ?Sized,
{
    if fragment.contains(['\u{2028}', '\u{2029}']) {
        for c in fragment.chars() {
            match c {
                '\u{2028}' => writer.write_all(b"\\u2028")?,
                '\u{2029}' => writer.write_all(b"\\u2029")?,
                _ => {
                    let mut buf = [0u8; 4];
                    writer.write_all(c.encode_utf8(&mut buf).as_bytes())?;
                }
            }
        }
        return Ok(());
    }
    write_go_fragment(writer, fragment)
}

impl Formatter for GoFormatter {
    fn write_string_fragment<W>(&mut self, writer: &mut W, fragment: &str) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        write_go_unicode_fragment(writer, fragment)
    }

    // Integers are written with `itoa`/`utoa` (the same bytes as serde_json's
    // own formatter and as Go's `strconv.AppendInt`, without the `core::fmt`
    // machinery): profile P6.
    fn write_i8<W>(&mut self, writer: &mut W, value: i8) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        write_i64(writer, i64::from(value))
    }

    fn write_i16<W>(&mut self, writer: &mut W, value: i16) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        write_i64(writer, i64::from(value))
    }

    fn write_i32<W>(&mut self, writer: &mut W, value: i32) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        write_i64(writer, i64::from(value))
    }

    fn write_i64<W>(&mut self, writer: &mut W, value: i64) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        write_i64(writer, value)
    }

    fn write_u8<W>(&mut self, writer: &mut W, value: u8) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        write_u64(writer, u64::from(value))
    }

    fn write_u16<W>(&mut self, writer: &mut W, value: u16) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        write_u64(writer, u64::from(value))
    }

    fn write_u32<W>(&mut self, writer: &mut W, value: u32) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        write_u64(writer, u64::from(value))
    }

    fn write_u64<W>(&mut self, writer: &mut W, value: u64) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        write_u64(writer, value)
    }

    fn write_f64<W>(&mut self, writer: &mut W, value: f64) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        if value.is_nan() {
            self.non_finite.set(Some("NaN"));
            return writer.write_all(b"null");
        }
        if value.is_infinite() {
            let name = if value > 0.0 { "+Inf" } else { "-Inf" };
            self.non_finite.set(Some(name));
            return writer.write_all(b"null");
        }
        writer.write_all(format_float(value).as_bytes())
    }

    fn write_f32<W>(&mut self, writer: &mut W, value: f32) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        if value.is_nan() {
            self.non_finite.set(Some("NaN"));
            return writer.write_all(b"null");
        }
        if value.is_infinite() {
            let name = if value > 0.0 { "+Inf" } else { "-Inf" };
            self.non_finite.set(Some(name));
            return writer.write_all(b"null");
        }
        writer.write_all(format_float32(value).as_bytes())
    }

    // Every other escape Go writes (quote, backslash, \b, \f, \n, \r, \t and
    // \u00XX for other control characters, lowercase hex) is already what
    // serde_json's default Formatter writes.
    fn write_char_escape<W>(&mut self, writer: &mut W, char_escape: CharEscape) -> io::Result<()>
    where
        W: ?Sized + io::Write,
    {
        let bytes: &[u8] = match char_escape {
            CharEscape::Quote => b"\\\"",
            CharEscape::ReverseSolidus => b"\\\\",
            CharEscape::Solidus => b"\\/",
            CharEscape::Backspace => b"\\b",
            CharEscape::FormFeed => b"\\f",
            CharEscape::LineFeed => b"\\n",
            CharEscape::CarriageReturn => b"\\r",
            CharEscape::Tab => b"\\t",
            CharEscape::AsciiControl(byte) => {
                const HEX: [u8; 16] = *b"0123456789abcdef";
                let escaped = [
                    b'\\',
                    b'u',
                    b'0',
                    b'0',
                    HEX[(byte >> 4) as usize],
                    HEX[(byte & 0xf) as usize],
                ];
                return writer.write_all(&escaped);
            }
        };
        writer.write_all(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Serialize;
    use std::collections::BTreeMap;

    #[derive(Serialize)]
    struct Sample {
        str: String,
        strs: Vec<String>,
        nil: Option<String>,
        f: f64,
        f32: f32,
        i: i64,
        u: u64,
        b: bool,
        m: BTreeMap<String, i32>,
        #[serde(rename = "Omit", skip_serializing_if = "String::is_empty")]
        omit: String,
        nested: Option<Box<Sample>>,
    }

    fn sample() -> Sample {
        let mut map = BTreeMap::new();
        map.insert("b".to_string(), 2);
        map.insert("a".to_string(), 1);
        map.insert("C".to_string(), 3);
        Sample {
            str: "<a>&b".to_string(),
            strs: Vec::new(),
            nil: None,
            f: 1e21,
            f32: 1e-7,
            i: i64::MIN,
            u: u64::MAX,
            b: true,
            m: map,
            omit: String::new(),
            nested: None,
        }
    }

    #[test]
    fn struct_bytes_match_go() {
        // Captured from Go: json.Marshal of the same fields and values.
        let want = r#"{"str":"\u003ca\u003e\u0026b","strs":[],"nil":null,"f":1e+21,"f32":1e-7,"i":-9223372036854775808,"u":18446744073709551615,"b":true,"m":{"C":3,"a":1,"b":2},"nested":null}"#;
        assert_eq!(
            String::from_utf8(marshal(&sample()).unwrap()).unwrap(),
            want
        );
    }

    #[test]
    fn encode_adds_one_newline() {
        let body = encode(&sample()).unwrap();
        assert!(body.ends_with(b"}\n"));
        assert!(!body.ends_with(b"}\n\n"));
        let text = String::from_utf8(body).unwrap();
        assert_eq!(text.matches('\n').count(), 1);
    }

    #[test]
    fn zero_struct_matches_go() {
        // Go: json.Marshal of the zero Sample: nil slices and maps are null,
        // zero values are written unless omitempty says otherwise, and fields
        // keep declaration order.
        let value = Sample {
            str: String::new(),
            strs: Vec::new(),
            nil: None,
            f: 0.0,
            f32: 0.0,
            i: 0,
            u: 0,
            b: false,
            m: BTreeMap::new(),
            omit: String::new(),
            nested: None,
        };
        // Go writes an empty slice as [], an empty map as {}; Go's nil would be
        // null, which the Sample fields model with Option elsewhere.
        let want = r#"{"str":"","strs":[],"nil":null,"f":0,"f32":0,"i":0,"u":0,"b":false,"m":{},"nested":null}"#;
        assert_eq!(String::from_utf8(marshal(&value).unwrap()).unwrap(), want);
    }

    #[test]
    fn string_escapes_match_go() {
        // Captured from Go: json.Marshal for each input.
        for (input, want) in [
            ("plain", r#""plain""#),
            ("<script>", r#""\u003cscript\u003e""#),
            ("a&b", r#""a\u0026b""#),
            ("x>y", r#""x\u003ey""#),
            ("\u{2028}\u{2029}", r#""\u2028\u2029""#),
            ("quote\"back\\slash", r#""quote\"back\\slash""#),
            ("tab\tnewline\nret\r", r#""tab\tnewline\nret\r""#),
            (
                "ctrl\u{1}\u{8}\u{c}\u{1f}\u{7f}",
                "\"ctrl\\u0001\\b\\f\\u001f\u{7f}\"",
            ),
            ("emoji 😀", "\"emoji 😀\""),
            ("üñî", "\"üñî\""),
            ("nul\u{0}", r#""nul\u0000""#),
            ("solidus/ok", r#""solidus/ok""#),
        ] {
            assert_eq!(
                String::from_utf8(marshal(input).unwrap()).unwrap(),
                want,
                "{input:?}"
            );
        }
    }

    #[test]
    fn float_bytes_match_go() {
        // Captured from Go: json.Marshal(float64).
        for (value, want) in [
            (0.0, "0"),
            (1.0, "1"),
            (-1.0, "-1"),
            (1.5, "1.5"),
            (0.1, "0.1"),
            (0.1 + 0.2, "0.30000000000000004"),
            (1e-6, "0.000001"),
            (1e-7, "1e-7"),
            (1e-8, "1e-8"),
            (2.5e-7, "2.5e-7"),
            (-1e-7, "-1e-7"),
            (1e20, "100000000000000000000"),
            (1e21, "1e+21"),
            (1e22, "1e+22"),
            (123456789012345678901.0, "123456789012345680000"),
            (1e100, "1e+100"),
            (1e-300, "1e-300"),
            (5e-324, "5e-324"),
            (f64::MAX, "1.7976931348623157e+308"),
            (std::f64::consts::PI, "3.141592653589793"),
            (1e6, "1000000"),
            (1e7, "10000000"),
        ] {
            assert_eq!(format_float(value), want, "{value}");
        }
    }

    #[test]
    fn float32_bytes_match_go() {
        // Captured from Go: json.Marshal(float32).
        for (value, want) in [
            (0.1f32, "0.1"),
            (1e-7f32, "1e-7"),
            (1e21f32, "1e+21"),
            (3.4e38f32, "3.4e+38"),
            (1.0f32 / 3.0, "0.33333334"),
            (16777216.0f32, "16777216"),
        ] {
            assert_eq!(format_float32(value), want, "{value}");
        }
    }

    #[test]
    fn non_finite_floats_become_null() {
        // Go's Encoder fails with "json: unsupported value: NaN". serde_json
        // checks for non-finite floats before the formatter is reached and
        // writes null, so moss sends null; recorded in docs/rust-port-notes.md.
        assert_eq!(
            String::from_utf8(marshal(&f64::NAN).unwrap()).unwrap(),
            "null"
        );
        assert_eq!(
            String::from_utf8(marshal(&f64::INFINITY).unwrap()).unwrap(),
            "null"
        );
    }

    #[test]
    fn map_keys_are_sorted_like_go() {
        // Go sorts map keys as strings: "" < "10" < "9" < "a".
        let value: BTreeMap<String, i32> = [
            ("10".to_string(), 1),
            ("9".to_string(), 2),
            ("a".to_string(), 3),
            (String::new(), 4),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            String::from_utf8(marshal(&value).unwrap()).unwrap(),
            r#"{"":4,"10":1,"9":2,"a":3}"#
        );

        // serde_json's Map is a BTreeMap by default, so a Value object sorts
        // too. Handler code should build maps with BTreeMap or serde_json::Map,
        // never HashMap, which serialises in iteration order.
        let object = serde_json::json!({"b": 2, "a": 1, "C": 3});
        assert_eq!(
            String::from_utf8(marshal(&object).unwrap()).unwrap(),
            r#"{"C":3,"a":1,"b":2}"#
        );
    }
}
