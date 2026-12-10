//! Issues and verifies the short-lived HMAC tokens that guard media URLs. A
//! token is a single path segment so it survives being embedded in
//! `/video/<token>/<protocol>/<fileID>/<artifact>` without escaping. Port of
//! `internal/playback/signedlink`.

use std::fmt;

use moss_platform::secrets::Secret;
use moss_platform::timestamp::{Duration, Timestamp};

/// The token cannot be decoded or its payload does not parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyError {
    /// The token is not a decodable, well-formed payload with a MAC.
    Malformed,
    /// The MAC does not match the payload for this key.
    BadSignature,
    /// The payload parsed but its expiry has passed.
    Expired,
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            VerifyError::Malformed => "signedlink: malformed token",
            VerifyError::BadSignature => "signedlink: bad signature",
            VerifyError::Expired => "signedlink: token expired",
        })
    }
}

impl std::error::Error for VerifyError {}

/// Why a signer could not be built.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    /// The configured signing key is empty.
    #[error("signedlink: signing key is not set")]
    NoKey,
}

/// What a valid token asserts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Claims {
    /// The file the link names.
    pub file_id: String,
    /// The expiry, as Unix seconds.
    pub expires: i64,
    /// The playback session the link was issued for. Empty for a token issued
    /// without one.
    pub session_id: String,
}

/// Signs and verifies tokens with one shared key.
///
/// Go keeps `key []byte`; the port keeps the key bytes once here and only ever
/// handles MACs afterwards.
pub struct Signer {
    key: Vec<u8>,
}

impl fmt::Debug for Signer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signer").finish_non_exhaustive()
    }
}

impl Signer {
    /// Builds a signer from the configured signing key. The key is copied out
    /// of the secret once here; everything else only ever handles MACs.
    pub fn new(key: &Secret) -> Result<Signer, Error> {
        if !key.is_set() {
            return Err(Error::NoKey);
        }
        Ok(Signer {
            key: key.reveal().as_bytes().to_vec(),
        })
    }

    /// Returns one URL-safe path segment for `file_id`, valid until
    /// `now + ttl`, with no session claim.
    pub fn issue(&self, file_id: &str, ttl: Duration, now: Timestamp) -> String {
        self.issue_session(file_id, "", ttl, now)
    }

    /// [`Signer::issue`] with a session claim. `session_id` must not contain
    /// `':'`; playback session ids are hex.
    ///
    /// The payload is length-prefixed text `<len>:<fileID>:<unix-expiry>:<sessionID>`
    /// so file ids containing `':'` or digits still parse unambiguously.
    pub fn issue_session(
        &self,
        file_id: &str,
        session_id: &str,
        ttl: Duration,
        now: Timestamp,
    ) -> String {
        let expires = go_unix(now, ttl);
        let payload = format!("{}:{}:{}:{}", file_id.len(), file_id, expires, session_id);
        let mut raw = payload.into_bytes();
        let mac = self.mac(&raw);
        raw.extend_from_slice(&mac);
        base64_url_encode(&raw)
    }

    /// Checks the MAC before it trusts anything inside the payload.
    pub fn verify(&self, token: &str, now: Timestamp) -> Result<Claims, VerifyError> {
        let raw = base64_url_decode(token).ok_or(VerifyError::Malformed)?;
        // 32 bytes of SHA-256 MAC plus at least "0::0".
        if raw.len() <= SHA256_SIZE {
            return Err(VerifyError::Malformed);
        }
        let split = raw.len() - SHA256_SIZE;
        let (payload, got_mac) = raw.split_at(split);
        if !constant_time_eq(got_mac, &self.mac(payload)) {
            return Err(VerifyError::BadSignature);
        }

        let claims = parse_payload(payload)?;
        if now.0 >= claims.expires.saturating_mul(1000) {
            return Err(VerifyError::Expired);
        }
        Ok(claims)
    }

    /// The tag over `payload` for this signer's key.
    fn mac(&self, payload: &[u8]) -> [u8; SHA256_SIZE] {
        hmac_sha256(&self.key, payload)
    }

    /// Verifies a `/video/` request's token and strips it, the way Go's
    /// `Middleware` behind `http.StripPrefix("/video", ...)` does.
    ///
    /// `escaped_path` is the request path under `/video` as it arrived
    /// (percent-encoded, leading slash). On success the returned path has the
    /// token segment removed and keeps the arrival spelling of the rest, so
    /// vod sees the same escaped path Go would hand it.
    pub fn authorize(&self, escaped_path: &str, now: Timestamp) -> Result<Authorized, Reject> {
        let decoded = percent_decode(escaped_path);
        let segments = split_path(&decoded);
        if segments.is_empty() || segments[0].is_empty() {
            return Err(Reject::NotFound);
        }

        let claims = self
            .verify(segments[0], now)
            .map_err(|_| Reject::Unauthorized)?;

        // After the token: <protocol>/<fileID>/<artifact...>.
        if segments.len() < 3 || segments[1].is_empty() || segments[2] != claims.file_id {
            return Err(Reject::Forbidden);
        }

        let rest = segments[1..].join("/");
        // Go rebuilds RawPath from the escaped segments after the token so a
        // request that arrived percent-encoded keeps its original spelling.
        let raw_segments: Vec<&str> = escaped_path
            .strip_prefix('/')
            .unwrap_or(escaped_path)
            .split('/')
            .collect();
        let escaped_rest = if raw_segments.len() == segments.len() {
            raw_segments
                .get(1..)
                .map(|parts| parts.join("/"))
                .unwrap_or_default()
        } else {
            percent_encode(&rest)
        };
        Ok(Authorized {
            path: format!("/{rest}"),
            escaped_path: format!("/{escaped_rest}"),
            session_id: claims.session_id,
        })
    }
}

/// A request that passed the signed-link check.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Authorized {
    /// The decoded path, as Go's `r.URL.Path` after stripping the token.
    pub path: String,
    /// The still-escaped path, as Go's `r.URL.EscapedPath()`.
    pub escaped_path: String,
    /// The session the token claims, or empty.
    pub session_id: String,
}

/// Why a `/video/` request was refused. The status alone tells a client what
/// went wrong, as it does in Go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    /// No token segment at all.
    NotFound,
    /// The token is malformed, forged or expired.
    Unauthorized,
    /// The token is valid but names another file.
    Forbidden,
}

impl Reject {
    /// The status the middleware answers.
    pub fn status(self) -> http::StatusCode {
        match self {
            Reject::NotFound => http::StatusCode::NOT_FOUND,
            Reject::Unauthorized => http::StatusCode::UNAUTHORIZED,
            Reject::Forbidden => http::StatusCode::FORBIDDEN,
        }
    }
}

const SHA256_SIZE: usize = 32;

/// Go's `time.Time.Unix()` for `now + ttl`. `Duration` is nanoseconds and
/// `Timestamp` milliseconds, so the sum is computed in nanoseconds and floored
/// to whole seconds.
fn go_unix(now: Timestamp, ttl: Duration) -> i64 {
    (now.0.saturating_mul(1_000_000).saturating_add(ttl.nanos())) / 1_000_000_000
}

/// Parses the payload `<len>:<fileID>:<unix-expiry>:<sessionID>`.
fn parse_payload(payload: &[u8]) -> Result<Claims, VerifyError> {
    let sep = payload
        .iter()
        .position(|&b| b == b':')
        .ok_or(VerifyError::Malformed)?;
    if sep == 0 {
        return Err(VerifyError::Malformed);
    }
    let header = std::str::from_utf8(&payload[..sep]).map_err(|_| VerifyError::Malformed)?;
    let length: i64 = header.parse().map_err(|_| VerifyError::Malformed)?;
    if length < 0
        || length as usize > payload.len()
        || payload.len() < sep + 1 + length as usize + 1
    {
        return Err(VerifyError::Malformed);
    }
    let file_id = &payload[sep + 1..sep + 1 + length as usize];
    let rest = &payload[sep + 1 + length as usize..];
    if rest.len() < 2 || rest[0] != b':' {
        return Err(VerifyError::Malformed);
    }
    let tail = &rest[1..];
    let cut = tail
        .iter()
        .position(|&b| b == b':')
        .ok_or(VerifyError::Malformed)?;
    let expiry = std::str::from_utf8(&tail[..cut]).map_err(|_| VerifyError::Malformed)?;
    let seconds: i64 = expiry.parse().map_err(|_| VerifyError::Malformed)?;
    let session = &tail[cut + 1..];
    Ok(Claims {
        file_id: String::from_utf8_lossy(file_id).into_owned(),
        expires: seconds,
        session_id: String::from_utf8_lossy(session).into_owned(),
    })
}

/// Drops the leading slash and returns the segments. An empty path has no
/// segments at all, which callers treat as "no token".
fn split_path(path: &str) -> Vec<&str> {
    if path.is_empty() || path == "/" {
        return Vec::new();
    }
    let path = path.strip_prefix('/').unwrap_or(path);
    if path.is_empty() {
        return Vec::new();
    }
    path.split('/').collect()
}

fn base64_url_encode(raw: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

fn base64_url_decode(token: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(token)
        .ok()
}

fn percent_decode(path: &str) -> String {
    percent_encoding::percent_decode_str(path)
        .decode_utf8_lossy()
        .into_owned()
}

fn percent_encode(path: &str) -> String {
    use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
    utf8_percent_encode(path, NON_ALPHANUMERIC).to_string()
}

/// HMAC-SHA256 (RFC 2104) through the `hmac` crate, over the `sha2` already in
/// use (handoff O21: security code uses the audited crate, not a hand-rolled
/// construction).
///
/// The Go-issued links in `tests/fixtures/signed-links.json` and RFC 4231's
/// vectors (both in this module's tests) pin it byte for byte.
fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; SHA256_SIZE] {
    use hmac::{Hmac, Mac as _};
    use sha2::Sha256;

    // Cannot fail: HMAC accepts a key of any length (that is its definition;
    // HMAC-SHA256 pads or hashes it), so this is an infallible constructor.
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("hmac accepts any key length");
    mac.update(message);
    let tag = mac.finalize().into_bytes();
    let mut out = [0u8; SHA256_SIZE];
    out.copy_from_slice(&tag);
    out
}

/// Compares two MACs without leaking where they differ.
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    use subtle::ConstantTimeEq as _;
    left.len() == right.len() && left.ct_eq(right).unwrap_u8() == 1
}

#[cfg(test)]
mod tests;
