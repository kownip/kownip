//! Go's `http.Header` for an embedding server: case-insensitive names, values
//! kept as byte strings in wire order, and `Header.Get`'s first-value rule.
//!
//! Go strings are byte strings, and net/http's header parser accepts obs-text
//! (`0x80..=0xff`) in a value, so a header value is not necessarily UTF-8.
//! Treating one as text would silently drop it, which is a security-sensitive
//! difference for an Authorizer: a request that carried
//! `Authorization: Bearer s3cr\xfft` must reach it with those exact bytes, not
//! without the header at all. Values are therefore `Vec<u8>`.
//!
//! Go's `Header.Get` returns the **first** value when a name repeats
//! (`textproto.MIMEHeader.Get` reads `v[0]`); [`Headers::get`] does the same.
//! Every value is retained for [`Headers::get_all`]/iteration, like Go's
//! `Header.Values`.
use std::collections::BTreeMap;
use std::fmt;

/// A request `net/http` refuses before a handler runs, found while the front
/// end's `(name, value)` lines are turned into the handler's header map.
///
/// Each variant is one of `readTransfer`'s checks, in the order net/http runs
/// them (`fixLength`, then `fixTrailer`). All of them are request smuggling
/// shapes: a map built past one of them would show a handler something Go
/// never would. An embedding server answers **400** with the body
/// `400 Bad Request` and `Connection: close` (Go's `serve` error path writes
/// the bare status as the body), and runs no Authorizer and no handler.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WireError {
    /// `fixLength`: duplicate `Content-Length` values disagree after trimming.
    /// Go: "http: message cannot contain multiple Content-Length headers".
    MultipleContentLengths { values: Vec<Vec<u8>> },
    /// `parseContentLength`: the (first) value is not Go's decimal 63-bit
    /// integer — empty, signed, non-digit, or over `MaxInt64`.
    InvalidContentLength(Vec<u8>),
    /// `fixTrailer`: a chunked request's `Trailer` header names a reserved
    /// key (`Transfer-Encoding`, `Trailer`, `Content-Length`). The value is
    /// the first offending key, as sent (element-trimmed).
    BadTrailerKey(Vec<u8>),
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WireError::MultipleContentLengths { values } => {
                write!(f, "conflicting Content-Length values:")?;
                for value in values {
                    write!(f, " {:?}", String::from_utf8_lossy(value))?;
                }
                Ok(())
            }
            WireError::InvalidContentLength(value) => {
                write!(
                    f,
                    "invalid Content-Length {:?}",
                    String::from_utf8_lossy(value)
                )
            }
            WireError::BadTrailerKey(key) => {
                write!(f, "bad trailer key {:?}", String::from_utf8_lossy(key))
            }
        }
    }
}

impl std::error::Error for WireError {}

impl WireError {
    /// The status net/http answers for every variant: a plain 400 with the
    /// body `400 Bad Request`, written before any handler runs.
    pub fn status(&self) -> u16 {
        400
    }
}

/// A request header map with Go's semantics. Names are stored lower-case
/// (`http.Header` canonicalises, and every comparison is case-insensitive);
/// values are raw bytes in the order the front end received them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Headers {
    values: BTreeMap<String, Vec<Vec<u8>>>,
}

impl Headers {
    pub fn new() -> Headers {
        Headers::default()
    }

    /// Go's `Header.Get`: the first value for `name`, or None.
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.values
            .get(&normalize(name))
            .and_then(|values| values.first())
            .map(Vec::as_slice)
    }

    /// Go's `Header.Get` for a caller that only handles text. None when the
    /// header is absent or its bytes are not UTF-8.
    pub fn get_str(&self, name: &str) -> Option<&str> {
        self.get(name)
            .and_then(|value| std::str::from_utf8(value).ok())
    }

    /// Go's `Header.Values`: every value for `name`, in received order.
    pub fn get_all(&self, name: &str) -> impl Iterator<Item = &[u8]> {
        self.values
            .get(&normalize(name))
            .map(|values| values.iter().map(Vec::as_slice))
            .into_iter()
            .flatten()
    }

    /// Go's `Header.Set`: replace every value for `name`.
    pub fn insert(&mut self, name: impl Into<String>, value: impl Into<Vec<u8>>) {
        self.values
            .insert(normalize(&name.into()), vec![value.into()]);
    }

    /// Go's `Header.Add`: append one more value, keeping the earlier ones.
    pub fn add(&mut self, name: impl Into<String>, value: impl Into<Vec<u8>>) {
        self.values
            .entry(normalize(&name.into()))
            .or_default()
            .push(value.into());
    }

    /// Go's `Header.Del`: drop every value for `name`.
    pub fn remove(&mut self, name: &str) -> Option<Vec<Vec<u8>>> {
        self.values.remove(&normalize(name))
    }

    pub fn contains_key(&self, name: &str) -> bool {
        self.values.contains_key(&normalize(name))
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// One `(lower-case name, first value)` pair per name, sorted by name, for
    /// a front end that needs to rebuild a single-valued header view.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.values.iter().filter_map(|(name, values)| {
            values
                .first()
                .map(|value| (name.as_str(), value.as_slice()))
        })
    }

    /// The header map net/http hands a handler after `readRequest`: the raw
    /// `(name, value)` lines as the front end parsed them, with Go's mutations
    /// applied. **Fallible**: a request net/http would have refused before the
    /// handler is an error here, never a map a handler would not have seen.
    ///
    /// `readRequest` deletes `Host` (it lives in `Request.Host`),
    /// `parseTransferEncoding` deletes `Transfer-Encoding`, and a chunked
    /// request deletes `Content-Length` and `Trailer` as well. Agreeing
    /// duplicate `Content-Length` values collapse to the trimmed first one; a
    /// lone `Content-Length` keeps its exact (possibly folded) bytes.
    /// `fixPragmaCacheControl` turns a leading `Pragma: no-cache` into
    /// `Cache-Control: no-cache` when the request has no `Cache-Control`.
    /// Every other name keeps every value in wire order, so `get` returns the
    /// first.
    ///
    /// `http10` selects whether `Transfer-Encoding` is honoured at all:
    /// net/http ignores it for HTTP/1.0 (issue 12785), so a 1.0 request keeps
    /// its `Content-Length` but still loses the header itself. A 1.0 request
    /// also keeps a `Trailer` header, because `fixTrailer` only acts on a
    /// chunked message.
    ///
    /// # Errors
    ///
    /// [`WireError`], in net/http's own order, for the shapes `readRequest`
    /// rejects before a handler runs:
    ///
    /// * duplicate `Content-Length` values that disagree (`fixLength`);
    /// * a `Content-Length` that is not Go's decimal 63-bit integer
    ///   (`fixLength`, checked even when the request is chunked);
    /// * a chunked request whose `Trailer` header names `Content-Length`,
    ///   `Trailer` or `Transfer-Encoding` (`fixTrailer`).
    ///
    /// An embedder answers [`WireError::status`] with the body
    /// `400 Bad Request` and `Connection: close`, and runs no handler — that is
    /// what net/http writes for these three. The binary's `transport::plan`
    /// applies the same checks before hyper sees the bytes, so a caller behind
    /// it never receives an error from here.
    ///
    /// An embedding server that puts [`Handler`](crate::api::Handler) behind
    /// its own HTTP front end should build `Request::headers` with this, not
    /// with `FromIterator` (which is a plain map and keeps duplicates as
    /// separate values but applies none of these mutations).
    pub fn from_wire<'a, I>(http10: bool, values: I) -> Result<Headers, WireError>
    where
        I: IntoIterator<Item = (&'a [u8], &'a [u8])>,
    {
        let values: Vec<(&[u8], &[u8])> = values.into_iter().collect();
        let transfer_encoding: Vec<&[u8]> = values
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(b"transfer-encoding"))
            .map(|(_, value)| *value)
            .collect();
        // `parseTransferEncoding`: exactly one `chunked` value on HTTP/1.1+.
        let chunked = !http10
            && transfer_encoding.len() == 1
            && transfer_encoding[0].eq_ignore_ascii_case(b"chunked");
        // `fixLength`: duplicate values must agree once trimmed, and the value
        // must parse. Both checks run before the chunked branch deletes the
        // header, so a chunked request with a bad Content-Length is refused too.
        let content_lengths: Vec<&[u8]> = values
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(b"content-length"))
            .map(|(_, value)| *value)
            .collect();
        if content_lengths.len() > 1 {
            let first = trim_ows(content_lengths[0]);
            if content_lengths.iter().any(|value| trim_ows(value) != first) {
                return Err(WireError::MultipleContentLengths {
                    values: content_lengths.iter().map(|value| value.to_vec()).collect(),
                });
            }
        }
        if let Some(first) = content_lengths.first() {
            let value = trim_ows(first);
            if !is_go_content_length(value) {
                return Err(WireError::InvalidContentLength(value.to_vec()));
            }
        }
        // `fixTrailer`: only a chunked message's Trailer header is checked, and
        // a reserved key is an error even though the header is then deleted.
        if chunked {
            if let Some(key) = bad_trailer_key(values.iter().copied()) {
                return Err(WireError::BadTrailerKey(key.to_vec()));
            }
        }
        let mut headers = Headers::new();
        let mut seen_content_length = false;
        for (name, value) in values {
            if name.eq_ignore_ascii_case(b"host")
                || name.eq_ignore_ascii_case(b"transfer-encoding")
                || (chunked
                    && (name.eq_ignore_ascii_case(b"content-length")
                        || name.eq_ignore_ascii_case(b"trailer")))
            {
                continue;
            }
            // net/http never hands a handler a name outside ASCII: its parser
            // rejects such a line before the handler runs. Drop one here
            // rather than panicking on a caller's bad bytes.
            let Ok(name) = std::str::from_utf8(name) else {
                continue;
            };
            if name.eq_ignore_ascii_case("content-length") {
                if seen_content_length {
                    continue;
                }
                seen_content_length = true;
                if content_lengths.len() > 1 {
                    headers.add(name, trim_ows(value));
                } else {
                    headers.add(name, value);
                }
            } else {
                headers.add(name, value);
            }
        }
        // `fixPragmaCacheControl` (readRequest, before readTransfer): the
        // first Pragma value, compared byte-for-byte, becomes a Cache-Control
        // only when the request does not already carry one.
        if headers
            .get("pragma")
            .is_some_and(|value| value == b"no-cache")
            && !headers.contains_key("cache-control")
        {
            headers.insert("cache-control", "no-cache");
        }
        Ok(headers)
    }
}

/// Trim ASCII space and tab, Go's `textproto.TrimString` for the bytes a
/// header value can hold (CR and LF are rejected by the parser).
fn trim_ows(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|byte| !matches!(byte, b' ' | b'\t'))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|byte| !matches!(byte, b' ' | b'\t'))
        .map_or(start, |end| end + 1);
    &bytes[start..end]
}

/// `net/http`'s `foreachHeaderElement`: the comma-separated elements of one
/// header value, each trimmed of space and tab, empty ones skipped. Trimming
/// the whole value first (as Go does) is covered by the per-element trim.
fn header_elements(value: &[u8]) -> impl Iterator<Item = &[u8]> {
    value
        .split(|&byte| byte == b',')
        .map(trim_ows)
        .filter(|element| !element.is_empty())
}

/// `transfer.go`'s `fixTrailer` reserved-key rule: a chunked message's
/// `Trailer` header may not name `Transfer-Encoding`, `Trailer` or
/// `Content-Length`. Returns the first offending key in wire order, or None.
///
/// Go compares `CanonicalHeaderKey(element)` against the three names. A key
/// with a byte outside the token set is returned unchanged by the canonical
/// form, and cannot equal one of them, so an ASCII-folded comparison of the
/// element is the same test; elements are already trimmed at the commas by
/// `header_elements`.
///
/// `values` is every `(name, value)` line in wire order (folded continuations
/// already joined), so a folded `Trailer: X,\r\n Content-Length` is one value
/// here, exactly as net/http's MIME parser hands it over.
pub fn bad_trailer_key<'a, I>(values: I) -> Option<&'a [u8]>
where
    I: IntoIterator<Item = (&'a [u8], &'a [u8])>,
{
    values
        .into_iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case(b"trailer"))
        .flat_map(|(_, value)| header_elements(value))
        .find(|key| {
            key.eq_ignore_ascii_case(b"transfer-encoding")
                || key.eq_ignore_ascii_case(b"trailer")
                || key.eq_ignore_ascii_case(b"content-length")
        })
}

/// `parseContentLength`: `strconv.ParseUint(trimmed, 10, 63)` — at least one
/// decimal digit, no sign, no underscores, at most `i64::MAX`.
fn is_go_content_length(value: &[u8]) -> bool {
    if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
        return false;
    }
    let mut total = 0u64;
    for &byte in value {
        let Some(next) = total
            .checked_mul(10)
            .and_then(|total| total.checked_add(u64::from(byte - b'0')))
        else {
            return false;
        };
        total = next;
    }
    total <= i64::MAX as u64
}

/// Header names are case-insensitive; store them lower-case like the port's
/// responses do.
fn normalize(name: &str) -> String {
    name.to_ascii_lowercase()
}

impl<K: Into<String>, V: Into<Vec<u8>>> FromIterator<(K, V)> for Headers {
    /// Collect wire `(name, value)` pairs the way a handler's header map holds
    /// them: every value is kept, in order, so a repeated name behaves like
    /// Go's `Header.Add` and `get` returns the **first** value
    /// (`Header.Get`). Use [`Headers::insert`] explicitly to replace a name.
    ///
    /// This is the plain map. To build the map net/http actually hands a
    /// handler (with `Host`/`Transfer-Encoding`/chunked `Content-Length`
    /// deleted and duplicate `Content-Length` collapsed), use
    /// [`Headers::from_wire`].
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Headers {
        let mut headers = Headers::new();
        for (name, value) in iter {
            headers.add(name, value);
        }
        headers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_returns_the_first_value_like_go() {
        // Go: Header.Get reads v[0]; a later duplicate must not win.
        let mut headers = Headers::new();
        headers.add("Authorization", "Bearer first");
        headers.add("Authorization", "Bearer second");
        assert_eq!(headers.get("authorization"), Some(&b"Bearer first"[..]));
        let all: Vec<&[u8]> = headers.get_all("AUTHORIZATION").collect();
        assert_eq!(all, vec![&b"Bearer first"[..], &b"Bearer second"[..]]);

        // Set replaces every value, like Header.Set.
        headers.insert("authorization", "Bearer third");
        assert_eq!(headers.get("Authorization"), Some(&b"Bearer third"[..]));
        assert_eq!(headers.get_all("authorization").count(), 1);
        headers.remove("Authorization");
        assert_eq!(headers.get("authorization"), None);
    }

    #[test]
    fn values_are_bytes_not_text() {
        // net/http accepts obs-text in a header value; dropping the header
        // would change an Authorizer's decision (401 instead of 403).
        let headers: Headers = [("Authorization", &b"Bearer s3cr\xfft"[..])]
            .into_iter()
            .collect();
        assert_eq!(headers.get("authorization"), Some(&b"Bearer s3cr\xfft"[..]));
        assert_eq!(headers.get_str("authorization"), None);
        assert_eq!(headers.get_str("missing"), None);
    }

    #[test]
    fn from_iter_keeps_duplicates_and_the_first_value_wins() {
        // The wire lines of a request: a repeated Authorization must behave
        // like Go's `Header.Add` (every value kept, in order) so that `get`,
        // which is `Header.Get`, returns the FIRST one. Collecting with
        // `Header.Set` semantics silently made the last value win, which
        // turns an accepted request into a rejected one (or the reverse) for
        // any front end that builds the map this way.
        let headers: Headers = [
            ("Authorization", &b"Bearer first"[..]),
            ("x-range", &b"bytes=0-0"[..]),
            ("authorization", &b"Bearer second"[..]),
        ]
        .into_iter()
        .collect();
        assert_eq!(headers.get("authorization"), Some(&b"Bearer first"[..]));
        let all: Vec<&[u8]> = headers.get_all("Authorization").collect();
        assert_eq!(all, vec![&b"Bearer first"[..], &b"Bearer second"[..]]);
        // Names are case-insensitive and stored lower-case; other names are
        // untouched and no value is dropped.
        assert_eq!(headers.get("X-Range"), Some(&b"bytes=0-0"[..]));
        assert_eq!(headers.len(), 2);
        assert_eq!(headers.iter().count(), 2);
    }

    #[test]
    fn from_wire_applies_go_read_request_mutations() {
        let values: &[(&[u8], &[u8])] = &[
            (b"Host", b"example.test"),
            (b"Transfer-Encoding", b"chunked"),
            (b"Content-Length", b"5"),
            (b"Trailer", b"X-T"),
            (b"X-Keep", b"v"),
            (b"X-Keep", b"w"),
            (b"Range", b"bytes=0-0"),
        ];
        let headers = Headers::from_wire(false, values.iter().copied()).unwrap();
        assert!(!headers.contains_key("host"));
        assert!(!headers.contains_key("transfer-encoding"));
        assert!(!headers.contains_key("content-length"));
        assert!(!headers.contains_key("trailer"));
        assert_eq!(headers.get("x-keep"), Some(&b"v"[..]));
        assert_eq!(headers.get_all("x-keep").count(), 2);
        assert_eq!(headers.get("range"), Some(&b"bytes=0-0"[..]));

        // HTTP/1.0 ignores Transfer-Encoding, so Content-Length survives; the
        // header itself is deleted either way.
        let headers = Headers::from_wire(true, values.iter().copied()).unwrap();
        assert_eq!(headers.get("content-length"), Some(&b"5"[..]));
        assert!(!headers.contains_key("transfer-encoding"));

        // Duplicate and agreeing Content-Length values collapse to the trimmed
        // first; a lone one keeps its folded trailing bytes.
        let duplicates: &[(&[u8], &[u8])] = &[
            (b"Content-Length", b"5 "),
            (b"Content-Length", b"5"),
            (b"Host", b"h"),
        ];
        let headers = Headers::from_wire(false, duplicates.iter().copied()).unwrap();
        assert_eq!(headers.get("content-length"), Some(&b"5"[..]));
        assert_eq!(headers.get_all("content-length").count(), 1);
        let lone: &[(&[u8], &[u8])] = &[(b"Content-Length", b"5 ")];
        let headers = Headers::from_wire(false, lone.iter().copied()).unwrap();
        assert_eq!(headers.get("content-length"), Some(&b"5 "[..]));

        // A name net/http's parser would have rejected never reaches a handler;
        // the embedded server must not panic on one either.
        let bad: &[(&[u8], &[u8])] = &[(b"X-\xff", b"v"), (b"X-Ok", b"v")];
        let headers = Headers::from_wire(false, bad.iter().copied()).unwrap();
        assert!(headers.contains_key("x-ok"));
        assert_eq!(headers.len(), 1);
    }

    /// Go's `fixPragmaCacheControl`, which `readRequest` runs on every request:
    /// the FIRST `Pragma` value, compared byte-for-byte with `no-cache`, adds
    /// `Cache-Control: no-cache` when — and only when — the request carries no
    /// `Cache-Control` of its own. Recorded from net/http 1.26: the handler
    /// sees `Cache-Control="no-cache"` for case 1, keeps `max-age=5` for case
    /// 2, and adds nothing for `No-Cache` (the compare is case-sensitive) or
    /// when `no-cache` is not the first Pragma value.
    #[test]
    fn from_wire_applies_fix_pragma_cache_control() {
        let cases: &[(&[(&[u8], &[u8])], Option<&[u8]>, &str)] = &[
            (
                &[(b"Pragma", b"no-cache")],
                Some(b"no-cache"),
                "no Cache-Control: Go adds one",
            ),
            (
                &[(b"Pragma", b"no-cache"), (b"Cache-Control", b"max-age=5")],
                Some(b"max-age=5"),
                "an existing Cache-Control wins",
            ),
            (
                &[(b"Pragma", b"No-Cache")],
                None,
                "the compare is case-sensitive",
            ),
            (
                &[(b"Pragma", b"no-cache\xff")],
                None,
                "obs-text is not no-cache either",
            ),
            (
                &[(b"Pragma", b"other"), (b"Pragma", b"no-cache")],
                None,
                "only the first Pragma value is read",
            ),
            (
                &[(b"Pragma", b"no-cache"), (b"Cache-Control", b"")],
                Some(b""),
                "presence is what counts, even empty",
            ),
        ];
        for (values, expected, name) in cases {
            let headers = Headers::from_wire(false, values.iter().copied()).unwrap();
            assert_eq!(
                headers.get("cache-control"),
                *expected,
                "{name}: {headers:?}"
            );
            // The Pragma header itself is never removed.
            assert!(headers.contains_key("pragma"), "{name}");
        }
    }

    /// `fixLength` refuses what net/http refuses, before any handler: a
    /// disagreeing duplicate `Content-Length` (request smuggling) or a value
    /// that is not Go's decimal 63-bit integer. All of these are answered with
    /// a plain 400, and a map built past one would show a handler something Go
    /// would never have produced.
    #[test]
    fn from_wire_refuses_what_fix_length_refuses() {
        let cases: &[(&[(&[u8], &[u8])], bool, &str)] = &[
            (
                &[(b"Content-Length", b"5 "), (b"Content-Length", b"5")],
                true,
                "agreeing duplicates are collapsed",
            ),
            (
                &[(b"Content-Length", b"5"), (b"Content-Length", b"6")],
                false,
                "disagreeing duplicates",
            ),
            (
                &[(b"Content-Length", b"5"), (b"Content-Length", b"")],
                false,
                "empty duplicate",
            ),
            (&[(b"Content-Length", b"")], false, "empty value"),
            (&[(b"Content-Length", b"abc")], false, "not a number"),
            (
                &[(b"Content-Length", b"+5")],
                false,
                "ParseUint takes no sign",
            ),
            (&[(b"Content-Length", b"-1")], false, "negative"),
            (&[(b"Content-Length", b"5 5")], false, "inner space"),
            (
                &[(b"Content-Length", b" 5\t")],
                true,
                "outer OWS is trimmed",
            ),
            (
                &[(b"Content-Length", b"9223372036854775807")],
                true,
                "MaxInt64",
            ),
            (
                &[(b"Content-Length", b"9223372036854775808")],
                false,
                "MaxInt64 + 1",
            ),
            (
                &[(b"Content-Length", b"18446744073709551616")],
                false,
                "over u64",
            ),
        ];
        for (values, accepted, name) in cases {
            match Headers::from_wire(false, values.iter().copied()) {
                Ok(headers) => {
                    assert!(*accepted, "{name}: expected a refusal");
                    assert!(headers.contains_key("content-length"), "{name}");
                }
                Err(error) => {
                    assert!(!*accepted, "{name}: expected acceptance, got {error}");
                    assert!(
                        matches!(
                            error,
                            WireError::MultipleContentLengths { .. }
                                | WireError::InvalidContentLength(_)
                        ),
                        "{name}: {error:?}"
                    );
                    assert_eq!(error.status(), 400, "{name}");
                }
            }
        }

        // The check runs before the chunked branch deletes the header, so a
        // chunked request with a bad Content-Length is refused too (net/http's
        // `fixLength` validates it even though `chunked` then wins).
        let chunked: &[(&[u8], &[u8])] = &[
            (b"Transfer-Encoding", b"chunked"),
            (b"Content-Length", b"1"),
            (b"Content-Length", b"2"),
        ];
        assert_eq!(
            Headers::from_wire(false, chunked.iter().copied()),
            Err(WireError::MultipleContentLengths {
                values: vec![b"1".to_vec(), b"2".to_vec()],
            })
        );
    }

    /// `fixTrailer`: a chunked message may not name a reserved key in its
    /// `Trailer` header; net/http answers a plain 400. A non-chunked message is
    /// not an error (go.dev/issue/27197) and keeps the header, and the check is
    /// skipped for HTTP/1.0 because `Transfer-Encoding` is ignored there.
    #[test]
    fn from_wire_refuses_a_reserved_trailer_key() {
        let chunked = |trailer: &'static [u8]| -> Vec<(&'static [u8], &'static [u8])> {
            vec![
                (b"Transfer-Encoding", b"chunked"),
                (b"Trailer", trailer),
                (b"X-Keep", b"v"),
            ]
        };
        // Recorded from net/http 1.26: each of these is a 400 with the body
        // `400 Bad Request`, before any handler runs.
        for (trailer, key) in [
            (&b"Content-Length"[..], &b"Content-Length"[..]),
            (b"content-length", b"content-length"),
            (b"TRAILER", b"TRAILER"),
            (b"Transfer-Encoding", b"Transfer-Encoding"),
            (b"X-Ok, Content-Length", b"Content-Length"),
            (b"Content-Length, X-Ok", b"Content-Length"),
            (b"X-Ok, \tTrailer \t", b"Trailer"),
            (b" Content-Length ", b"Content-Length"),
        ] {
            let values = chunked(trailer);
            assert_eq!(
                Headers::from_wire(false, values.iter().copied()),
                Err(WireError::BadTrailerKey(key.to_vec())),
                "{trailer:?}"
            );
        }

        // Not reserved, empty, whitespace-only, and a name that is not a token
        // are accepted; the Trailer header is then deleted because chunked.
        for trailer in [&b"X-Ok"[..], b"", b" \t ", b"X-Ok,", b",X-Ok"] {
            let values = chunked(trailer);
            let headers = Headers::from_wire(false, values.iter().copied())
                .unwrap_or_else(|error| panic!("{trailer:?}: {error}"));
            assert!(!headers.contains_key("trailer"), "{trailer:?}");
            assert_eq!(headers.get("x-keep"), Some(&b"v"[..]), "{trailer:?}");
        }
        // Only the token spelling is reserved: `Content-LengthX` is only a name.
        let values = chunked(b"Content-LengthX");
        assert!(Headers::from_wire(false, values.iter().copied()).is_ok());

        // A folded value is one value: `Trailer: X-Ok,\r\n Content-Length` is
        // Go's "X-Ok, Content-Length" (recorded: 400).
        let folded: &[(&[u8], &[u8])] = &[
            (b"Transfer-Encoding", b"chunked"),
            (b"Trailer", b"X-Ok, Content-Length"),
        ];
        assert_eq!(
            Headers::from_wire(false, folded.iter().copied()),
            Err(WireError::BadTrailerKey(b"Content-Length".to_vec()))
        );

        // Two Trailer headers: the first bad key in wire order is the error.
        let two: &[(&[u8], &[u8])] = &[
            (b"Transfer-Encoding", b"chunked"),
            (b"Trailer", b"X-Ok"),
            (b"Trailer", b"X-Bad, Trailer"),
        ];
        assert_eq!(
            Headers::from_wire(false, two.iter().copied()),
            Err(WireError::BadTrailerKey(b"Trailer".to_vec()))
        );

        // Non-chunked: not an error, and the header reaches the handler, which
        // is what net/http does for a `Trailer` without chunking.
        let plain: &[(&[u8], &[u8])] =
            &[(b"Content-Length", b"0"), (b"Trailer", b"Content-Length")];
        let headers = Headers::from_wire(false, plain.iter().copied()).unwrap();
        assert_eq!(headers.get("trailer"), Some(&b"Content-Length"[..]));
        assert_eq!(headers.get("content-length"), Some(&b"0"[..]));

        // HTTP/1.0 ignores Transfer-Encoding, so the message is not chunked:
        // no check, and both headers survive (`readTransfer` keeps Trailer).
        let http10: &[(&[u8], &[u8])] =
            &[(b"Transfer-Encoding", b"chunked"), (b"Trailer", b"Trailer")];
        let headers = Headers::from_wire(true, http10.iter().copied()).unwrap();
        assert_eq!(headers.get("trailer"), Some(&b"Trailer"[..]));
        assert!(!headers.contains_key("transfer-encoding"));
    }

    /// The error text is for a log, and every variant is the same wire answer:
    /// net/http writes `400 Bad Request` as the body and closes.
    #[test]
    fn wire_error_describes_the_refusal() {
        let error = WireError::MultipleContentLengths {
            values: vec![b"5".to_vec(), b"6".to_vec()],
        };
        assert_eq!(error.status(), 400);
        assert_eq!(
            error.to_string(),
            "conflicting Content-Length values: \"5\" \"6\""
        );
        assert_eq!(
            WireError::InvalidContentLength(b"abc".to_vec()).to_string(),
            "invalid Content-Length \"abc\""
        );
        assert_eq!(
            WireError::BadTrailerKey(b"Content-Length".to_vec()).to_string(),
            "bad trailer key \"Content-Length\""
        );
    }
}
