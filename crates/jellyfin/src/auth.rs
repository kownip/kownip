//! Who sends a request: the app and device it names, and the session its
//! token belongs to.
//!
//! An app names itself in `Authorization` or `X-Emby-Authorization`:
//! `MediaBrowser Client="Infuse-Direct", Device="Apple TV", DeviceId="…",
//! Version="7.8", Token="…"` (the `Emby` scheme is the same). The token can
//! also come as `Authorization: Bearer …`, in `X-Emby-Token` or
//! `X-MediaBrowser-Token`, or in the query as `ApiKey` or `api_key` (in any
//! case), which media URLs use. The token is a moss session token.

use std::convert::Infallible;
use std::net::IpAddr;

use axum::extract::FromRequestParts;
use http::request::Parts;
use http::HeaderMap;
use moss_accounts::users;
use moss_platform::http::client_addr::ClientAddr;

use crate::context::Context;
use crate::error::Error;

/// The headers that carry the app's fields, in the order they are read.
const AUTHORIZATION_HEADERS: [&str; 2] = ["authorization", "x-emby-authorization"];
/// The headers that carry only a token, in the order they are read.
const TOKEN_HEADERS: [&str; 2] = ["x-emby-token", "x-mediabrowser-token"];
/// The query parameters that carry a token, in the order they are read.
const TOKEN_PARAMETERS: [&str; 2] = ["apikey", "api_key"];

/// What an app says about itself, and its token. Every field is empty when
/// the request does not give it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientInfo {
    /// The app, such as "Infuse-Direct".
    pub client: String,
    /// The device name, such as "Apple TV".
    pub device: String,
    /// The id the app keeps for its device.
    pub device_id: String,
    /// The app version.
    pub version: String,
    /// The session token.
    pub token: String,
    /// The client address, when the listener knows it.
    pub address: Option<IpAddr>,
}

impl ClientInfo {
    /// The fields of a request with `headers` and the query `query`.
    pub fn read(headers: &HeaderMap, query: Option<&str>) -> ClientInfo {
        let mut info = ClientInfo::default();
        let mut fields_read = false;
        for name in AUTHORIZATION_HEADERS {
            let Some(value) = header_text(headers, name) else {
                continue;
            };
            let Some((scheme, rest)) = value.split_once(' ') else {
                continue;
            };
            if scheme.eq_ignore_ascii_case("bearer") {
                if info.token.is_empty() {
                    info.token = rest.trim().to_string();
                }
                continue;
            }
            if !scheme.eq_ignore_ascii_case("mediabrowser") && !scheme.eq_ignore_ascii_case("emby")
            {
                continue;
            }
            let parts = parts(rest);
            let field = |key: &str| {
                parts
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(key))
                    .map(|(_, v)| v.trim().to_string())
                    .unwrap_or_default()
            };
            if !fields_read {
                info.client = field("Client");
                info.device = field("Device");
                info.device_id = field("DeviceId");
                info.version = field("Version");
                fields_read = true;
            }
            if info.token.is_empty() {
                info.token = field("Token");
            }
        }
        for name in TOKEN_HEADERS {
            if !info.token.is_empty() {
                break;
            }
            if let Some(value) = header_text(headers, name) {
                info.token = value.trim().to_string();
            }
        }
        for parameter in TOKEN_PARAMETERS {
            if !info.token.is_empty() {
                break;
            }
            if let Some(value) = query_value(query.unwrap_or_default(), parameter) {
                info.token = value.trim().to_string();
            }
        }
        info
    }
}

/// The text of header `name`, when it is set, valid text and not blank.
fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

/// The first value of the query parameter `name` (in any case), decoded.
pub(crate) fn query_value(query: &str, name: &str) -> Option<String> {
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(key, value)| key.eq_ignore_ascii_case(name) && !value.trim().is_empty())
        .map(|(_, value)| value.into_owned())
}

/// The `key=value` pairs of an authorization header after its scheme, read as
/// Jellyfin reads them: a comma ends a value only outside double quotes, the
/// quotes are removed, and each value is URL-decoded (`%xx`, and `+` for a
/// space). A key that comes twice keeps its last value.
pub fn parts(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut quoted = false;
    let mut start = 0;
    let mut key = String::new();
    let mut put = |key: &mut String, value: &str| {
        let value = decode(value.trim().trim_matches('"'));
        let name = std::mem::take(key);
        match out.iter_mut().find(|(k, _)| *k == name) {
            Some(pair) => pair.1 = value,
            None => out.push((name, value)),
        }
    };
    for (i, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => {
                if start < i {
                    put(&mut key, &text[start..i]);
                }
                start = i + 1;
            }
            '=' if !quoted && key.is_empty() => {
                key = text[start..i].trim().to_string();
                start = i + 1;
            }
            _ => {}
        }
    }
    if start < text.len() {
        put(&mut key, &text[start..]);
    }
    out
}

/// `text` URL-decoded as a form value: `+` is a space, `%xx` a byte.
fn decode(text: &str) -> String {
    let spaced = text.replace('+', " ");
    percent_encoding::percent_decode_str(&spaced)
        .decode_utf8_lossy()
        .into_owned()
}

impl<S: Send + Sync> FromRequestParts<S> for ClientInfo {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<ClientInfo, Infallible> {
        let mut info = ClientInfo::read(&parts.headers, parts.uri.query());
        info.address = parts.extensions.get::<ClientAddr>().map(|a| a.0);
        Ok(info)
    }
}

/// The signed-in user of a request. A handler that takes it answers 401 to a
/// request with no token or a token of no open session.
#[derive(Debug, Clone)]
pub struct Caller {
    /// The user.
    pub user: users::User,
    /// The session the token belongs to.
    pub session: users::AuthSession,
    /// What the app says about itself, with the token.
    pub client: ClientInfo,
}

impl FromRequestParts<Context> for Caller {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, context: &Context) -> Result<Caller, Error> {
        let Ok(client) = ClientInfo::from_request_parts(parts, context).await;
        if client.token.is_empty() {
            return Err(Error::Unauthorized);
        }
        match context.auth.authenticate(&client.token).await {
            Ok(found) => Ok(Caller {
                user: found.user,
                session: found.session,
                client,
            }),
            Err(moss_accounts::auth::Error::Users(users::Error::NotFound)) => {
                Err(Error::Unauthorized)
            }
            Err(e) => Err(e.into()),
        }
    }
}
