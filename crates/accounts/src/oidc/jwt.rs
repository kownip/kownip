//! A minimal, strict JWT signer and verifier. RS256 only: the header must
//! carry exactly `alg`, `kid` and `typ`, so `none`, other algorithms and
//! key-pointing headers (`jwk`, `jku`, `x5u`, `crit`) are refused.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde_json::Value;

use super::keys::PublicJwk;

/// The only signing algorithm.
pub const ALG: &str = "RS256";

/// Why a token was refused.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum JwtError {
    /// Not three base64url parts, or a part is not the expected JSON.
    #[error("jwt: malformed")]
    Malformed,
    /// The header is not exactly `alg`, `kid`, `typ` with the expected values.
    #[error("jwt: unsupported header")]
    Header,
    /// No published key has the token's `kid`.
    #[error("jwt: unknown key")]
    UnknownKey,
    /// The signature does not match.
    #[error("jwt: bad signature")]
    Signature,
}

#[derive(serde::Serialize)]
struct Header<'a> {
    alg: &'a str,
    kid: &'a str,
    typ: &'a str,
}

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Signs `claims` with `key` as an RS256 JWT whose header carries `kid` and
/// `typ`. Fails only if the crypto library refuses to sign, which it does not
/// document as impossible, so the caller decides what that means.
pub fn sign(
    key: &aws_lc_rs::rsa::KeyPair,
    kid: &str,
    typ: &str,
    claims: &Value,
) -> Result<String, aws_lc_rs::error::Unspecified> {
    let header = serde_json::to_vec(&Header { alg: ALG, kid, typ })
        .map_err(|_| aws_lc_rs::error::Unspecified)?;
    let claims = serde_json::to_vec(claims).map_err(|_| aws_lc_rs::error::Unspecified)?;
    let message = format!("{}.{}", b64(&header), b64(&claims));
    let mut sig = vec![0u8; key.public_modulus_len()];
    key.sign(
        &aws_lc_rs::signature::RSA_PKCS1_SHA256,
        &aws_lc_rs::rand::SystemRandom::new(),
        message.as_bytes(),
        &mut sig,
    )?;
    Ok(format!("{message}.{}", b64(&sig)))
}

/// Strict base64url without padding.
fn decode(part: &str) -> Result<Vec<u8>, JwtError> {
    URL_SAFE_NO_PAD
        .decode(part)
        .map_err(|_| JwtError::Malformed)
}

/// Checks the signature and header of `token` against the published `keys`
/// and returns its claims. The header `typ` must equal `typ`. It does NOT
/// check `exp`, `iss`, `aud` or any other claim: callers do.
pub fn verify(keys: &[PublicJwk], typ: &str, token: &str) -> Result<Value, JwtError> {
    let parts: Vec<&str> = token.split('.').collect();
    let [header_part, payload_part, signature] = parts[..] else {
        return Err(JwtError::Malformed);
    };
    let header_bytes = decode(header_part)?;
    let payload_bytes = decode(payload_part)?;
    let sig = decode(signature)?;

    let Ok(Value::Object(header)) = serde_json::from_slice::<Value>(&header_bytes) else {
        return Err(JwtError::Header);
    };
    let mut names: Vec<&str> = header.keys().map(String::as_str).collect();
    names.sort_unstable();
    if names != ["alg", "kid", "typ"]
        || header["alg"].as_str() != Some(ALG)
        || header["typ"].as_str() != Some(typ)
    {
        return Err(JwtError::Header);
    }
    let kid = header["kid"].as_str().ok_or(JwtError::Header)?;
    let key = keys
        .iter()
        .find(|k| k.kid == kid)
        .ok_or(JwtError::UnknownKey)?;
    let n = decode(&key.n).map_err(|_| JwtError::Signature)?;
    let e = decode(&key.e).map_err(|_| JwtError::Signature)?;
    let message = &token[..header_part.len() + 1 + payload_part.len()];
    aws_lc_rs::signature::RsaPublicKeyComponents { n: &n, e: &e }
        .verify(
            &aws_lc_rs::signature::RSA_PKCS1_2048_8192_SHA256,
            message.as_bytes(),
            &sig,
        )
        .map_err(|_| JwtError::Signature)?;
    match serde_json::from_slice::<Value>(&payload_bytes) {
        Ok(claims @ Value::Object(_)) => Ok(claims),
        _ => Err(JwtError::Malformed),
    }
}
