//! The tokens the token endpoint issues: an ID token (OpenID Connect Core
//! 3.1.3.6) and a JWT access token (RFC 9068). Both are RS256 JWTs. Only the
//! access token is verified by moss itself, for userinfo.

use aws_lc_rs::error::Unspecified;
use aws_lc_rs::rsa::KeyPair;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde_json::{json, Map, Value};
use sha2::Digest as _;

use super::jwt;
use super::keys::PublicJwk;

/// How long an ID token is valid, in seconds.
pub const ID_TOKEN_TTL_S: i64 = 3600;
/// The `typ` header of an access token (RFC 9068).
pub const ACCESS_TOKEN_TYP: &str = "at+jwt";

/// The `at_hash` of `access_token`: the left half of its SHA-256, base64url.
fn at_hash(access_token: &str) -> String {
    let digest = sha2::Sha256::digest(access_token.as_bytes());
    URL_SAFE_NO_PAD.encode(&digest[..16])
}

/// Signs an ID token for `client_id`. `user_claims` come from
/// `claims::user_claims`; `auth_time_s` and `now_s` are Unix seconds.
#[allow(clippy::too_many_arguments)]
pub fn id_token(
    signer: (&str, &KeyPair),
    issuer: &str,
    client_id: &str,
    user_claims: Map<String, Value>,
    auth_time_s: i64,
    nonce: Option<&str>,
    access_token: &str,
    now_s: i64,
) -> Result<String, Unspecified> {
    let mut claims = user_claims;
    claims.insert("iss".to_string(), json!(issuer));
    claims.insert("aud".to_string(), json!(client_id));
    claims.insert("exp".to_string(), json!(now_s + ID_TOKEN_TTL_S));
    claims.insert("iat".to_string(), json!(now_s));
    claims.insert("auth_time".to_string(), json!(auth_time_s));
    if let Some(nonce) = nonce {
        claims.insert("nonce".to_string(), json!(nonce));
    }
    claims.insert("at_hash".to_string(), json!(at_hash(access_token)));
    jwt::sign(signer.1, signer.0, "JWT", &Value::Object(claims))
}

/// Signs a JWT access token (RFC 9068) for `user_id` that works for `ttl_s`
/// seconds from `now_s`.
#[allow(clippy::too_many_arguments)]
pub fn access_token(
    signer: (&str, &KeyPair),
    issuer: &str,
    client_id: &str,
    user_id: &str,
    scope: &str,
    family_id: &str,
    auth_time_s: i64,
    ttl_s: i64,
    now_s: i64,
) -> Result<String, Unspecified> {
    let mut id = [0u8; 16];
    getrandom::getrandom(&mut id).map_err(|_| Unspecified)?;
    let claims = json!({
        "iss": issuer,
        "sub": user_id,
        "aud": client_id,
        "client_id": client_id,
        "scope": scope,
        "fid": family_id,
        "auth_time": auth_time_s,
        "iat": now_s,
        "exp": now_s + ttl_s,
        "jti": hex::encode(id),
    });
    jwt::sign(signer.1, signer.0, ACCESS_TOKEN_TYP, &claims)
}

/// Why an access token is not accepted. The reason is not told to the caller.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TokenError {
    /// Bad signature, header, issuer, expiry or claims.
    #[error("invalid access token")]
    Invalid,
}

/// The claims of a checked access token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessClaims {
    /// The user id.
    pub sub: String,
    /// The client the token was issued to.
    pub client_id: String,
    /// The granted scopes, space separated.
    pub scope: String,
    /// The refresh token family the token belongs to.
    pub family_id: String,
    /// When the token was issued, in Unix seconds.
    pub iat: i64,
    /// When the token expires, in Unix seconds.
    pub exp: i64,
}

/// Verifies `token` as an access token of `issuer` that has not expired at
/// `now_s`. The signature is checked against `published`.
pub fn check_access_token(
    published: &[PublicJwk],
    issuer: &str,
    token: &str,
    now_s: i64,
) -> Result<AccessClaims, TokenError> {
    let claims =
        jwt::verify(published, ACCESS_TOKEN_TYP, token).map_err(|_| TokenError::Invalid)?;
    let text = |name: &str| claims.get(name).and_then(Value::as_str).map(str::to_string);
    let exp = claims
        .get("exp")
        .and_then(Value::as_i64)
        .ok_or(TokenError::Invalid)?;
    if claims.get("iss").and_then(Value::as_str) != Some(issuer) || exp <= now_s {
        return Err(TokenError::Invalid);
    }
    let iat = claims.get("iat").and_then(Value::as_i64).unwrap_or(0);
    match (text("sub"), text("client_id"), text("scope"), text("fid")) {
        (Some(sub), Some(client_id), Some(scope), Some(family_id)) => Ok(AccessClaims {
            sub,
            client_id,
            scope,
            family_id,
            iat,
            exp,
        }),
        _ => Err(TokenError::Invalid),
    }
}

/// What an ID token hint names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdHint {
    /// The user id.
    pub sub: String,
    /// The client the ID token was issued to.
    pub aud: String,
}

/// Verifies `token` as an ID token that moss issued, for RP-Initiated Logout.
/// The signature, `typ` and issuer are checked. Expiry is not: logout accepts
/// expired hints. `aud` may be a string or a one-element array.
pub fn check_id_token_hint(
    published: &[PublicJwk],
    issuer: &str,
    token: &str,
) -> Result<IdHint, TokenError> {
    let claims = jwt::verify(published, "JWT", token).map_err(|_| TokenError::Invalid)?;
    if claims.get("iss").and_then(Value::as_str) != Some(issuer) {
        return Err(TokenError::Invalid);
    }
    let sub = claims.get("sub").and_then(Value::as_str);
    let aud = match claims.get("aud") {
        Some(Value::String(aud)) => Some(aud.as_str()),
        Some(Value::Array(list)) if list.len() == 1 => list[0].as_str(),
        _ => None,
    };
    match (sub, aud) {
        (Some(sub), Some(aud)) => Ok(IdHint {
            sub: sub.to_string(),
            aud: aud.to_string(),
        }),
        _ => Err(TokenError::Invalid),
    }
}

#[cfg(test)]
#[path = "tokens_tests.rs"]
mod tokens_tests;
