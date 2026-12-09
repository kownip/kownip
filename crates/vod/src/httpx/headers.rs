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
}
