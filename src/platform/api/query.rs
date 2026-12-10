//! The query string of a request, parsed the way Go's `url.ParseQuery` does,
//! with a malformed one refused rather than silently dropped.

use axum::extract::Request;

use super::{bad_request, Failure};

/// A parsed query string: name to values, in the order they appeared.
#[derive(Debug, Clone, Default)]
pub struct Query(std::collections::BTreeMap<String, Vec<String>>);

impl Query {
    /// Parses a raw query string.
    pub fn parse(raw: &str) -> Result<Query, Failure> {
        let mut values: std::collections::BTreeMap<String, Vec<String>> =
            std::collections::BTreeMap::new();
        if raw.is_empty() {
            return Ok(Query(values));
        }
        for pair in raw.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (key, value) = match pair.split_once('=') {
                Some((key, value)) => (key, value),
                None => (pair, ""),
            };
            let key = decode_component(key)?;
            let value = decode_component(value)?;
            values.entry(key).or_default().push(value);
        }
        Ok(Query(values))
    }

    /// The first value of `name`.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).and_then(|v| v.first()).map(|v| v.as_str())
    }

    /// Every value of `name`.
    pub fn all(&self, name: &str) -> Vec<String> {
        self.0.get(name).cloned().unwrap_or_default()
    }

    /// Whether `name` appeared at all.
    pub fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }
}

/// One query parameter of a request, refusing a malformed query string.
pub(crate) fn query_param(request: &Request, name: &str) -> Result<Option<String>, Failure> {
    let query = Query::parse(request.uri().query().unwrap_or_default())?;
    Ok(query.get(name).map(|v| v.to_string()))
}

/// Percent-decodes one component, refusing an escape Go refuses.
fn decode_component(raw: &str) -> Result<String, Failure> {
    let replaced = raw.replace('+', " ");
    // Go's url.ParseQuery rejects a '%' that does not start a two-digit hex
    // escape; `percent_decode_str` leaves it as a literal instead, so check it
    // here to keep the raw-query refusal Go has.
    let bytes = replaced.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1).is_some_and(u8::is_ascii_hexdigit)
                && bytes.get(i + 2).is_some_and(u8::is_ascii_hexdigit);
            if !hex {
                return Err(bad_query_string());
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    percent_encoding::percent_decode_str(&replaced)
        .decode_utf8()
        .map(|s| s.into_owned())
        .map_err(|_| bad_query_string())
}

/// `invalid_query_string`, as the browse decoder answers it.
pub fn bad_query_string() -> Failure {
    bad_request(
        super::ErrorCode::InvalidQueryString,
        "the query string is malformed",
    )
    .into()
}
