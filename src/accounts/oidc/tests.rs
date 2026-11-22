//! JWT and discovery tests. Key store tests are in `keys_tests.rs`.

use aws_lc_rs::rsa::{KeyPair, KeySize};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde_json::json;

use super::discovery;
use super::jwt::{self, JwtError};
use super::keys::PublicJwk;

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// A key pair and the published JWK built from it, the way the store does.
fn fixture() -> (KeyPair, PublicJwk) {
    use aws_lc_rs::signature::KeyPair as _;
    let key = KeyPair::generate(KeySize::Rsa2048).expect("generate");
    let parts = aws_lc_rs::rsa::PublicKeyComponents::<Vec<u8>>::from(key.public_key());
    let jwk = PublicJwk {
        kty: "RSA".into(),
        use_: "sig".into(),
        alg: "RS256".into(),
        kid: "k1".into(),
        n: b64(&parts.n),
        e: b64(&parts.e),
    };
    (key, jwk)
}

/// Signs `header.payload` with `key`, for hand-made headers.
fn forge(key: &KeyPair, header: &str, payload: &str) -> String {
    let message = format!("{}.{}", b64(header.as_bytes()), b64(payload.as_bytes()));
    let mut sig = vec![0u8; key.public_modulus_len()];
    key.sign(
        &aws_lc_rs::signature::RSA_PKCS1_SHA256,
        &aws_lc_rs::rand::SystemRandom::new(),
        message.as_bytes(),
        &mut sig,
    )
    .expect("sign");
    format!("{message}.{}", b64(&sig))
}

#[test]
fn round_trip_through_the_published_jwk() {
    let (key, jwk) = fixture();
    let claims = json!({"sub": "u1", "exp": 5});
    let token = jwt::sign(&key, "k1", "JWT", &claims).expect("sign");
    assert_eq!(jwt::verify(&[jwk], "JWT", &token), Ok(claims));
}

#[test]
fn tampering_is_refused() {
    let (key, jwk) = fixture();
    let token = jwt::sign(&key, "k1", "JWT", &json!({"sub": "u1"})).expect("sign");
    let parts: Vec<&str> = token.split('.').collect();

    let payload = format!("{}.{}.{}", parts[0], b64(br#"{"sub":"u2"}"#), parts[2]);
    assert_eq!(
        jwt::verify(std::slice::from_ref(&jwk), "JWT", &payload),
        Err(JwtError::Signature)
    );

    let mut sig = URL_SAFE_NO_PAD.decode(parts[2]).expect("sig");
    sig[0] ^= 1;
    let signature = format!("{}.{}.{}", parts[0], parts[1], b64(&sig));
    assert_eq!(
        jwt::verify(&[jwk], "JWT", &signature),
        Err(JwtError::Signature)
    );
}

#[test]
fn headers_are_strict() {
    let (key, jwk) = fixture();
    let keys = [jwk];
    let payload = r#"{"sub":"u1"}"#;
    let bad_headers = [
        r#"{"alg":"none","kid":"k1","typ":"JWT"}"#,
        r#"{"alg":"HS256","kid":"k1","typ":"JWT"}"#,
        r#"{"alg":"RS512","kid":"k1","typ":"JWT"}"#,
        r#"{"alg":"RS256","kid":"k1","typ":"JWT","crit":["x"]}"#,
        r#"{"alg":"RS256","kid":"k1","typ":"JWT","jku":"https://evil"}"#,
        r#"{"alg":"RS256","kid":"k1","typ":"jwt"}"#,
        r#"{"alg":"RS256","kid":"k1","typ":"at+jwt"}"#,
        r#"{"alg":"RS256","kid":"k1"}"#,
        r#"["alg"]"#,
        "not json",
    ];
    for header in bad_headers {
        let token = forge(&key, header, payload);
        assert_eq!(
            jwt::verify(&keys, "JWT", &token),
            Err(JwtError::Header),
            "{header}"
        );
    }
    let unsigned = format!(
        "{}.{}.",
        b64(br#"{"alg":"none","kid":"k1","typ":"JWT"}"#),
        b64(payload.as_bytes())
    );
    assert_eq!(jwt::verify(&keys, "JWT", &unsigned), Err(JwtError::Header));
}

#[test]
fn unknown_key_is_refused() {
    let (key, jwk) = fixture();
    let token = jwt::sign(&key, "other", "JWT", &json!({})).expect("sign");
    assert_eq!(
        jwt::verify(&[jwk], "JWT", &token),
        Err(JwtError::UnknownKey)
    );
}

#[test]
fn malformed_tokens_are_refused() {
    let (key, jwk) = fixture();
    let keys = [jwk];
    let token = jwt::sign(&key, "k1", "JWT", &json!({"a": 1})).expect("sign");
    let parts: Vec<&str> = token.split('.').collect();

    let padded = format!("{}=.{}.{}", parts[0], parts[1], parts[2]);
    assert_eq!(jwt::verify(&keys, "JWT", &padded), Err(JwtError::Malformed));
    let bad_char = format!("{}.{}!.{}", parts[0], parts[1], parts[2]);
    assert_eq!(
        jwt::verify(&keys, "JWT", &bad_char),
        Err(JwtError::Malformed)
    );
    let two = format!("{}.{}", parts[0], parts[1]);
    assert_eq!(jwt::verify(&keys, "JWT", &two), Err(JwtError::Malformed));
    let four = format!("{token}.{}", parts[2]);
    assert_eq!(jwt::verify(&keys, "JWT", &four), Err(JwtError::Malformed));

    let array = forge(&key, r#"{"alg":"RS256","kid":"k1","typ":"JWT"}"#, "[1]");
    assert_eq!(jwt::verify(&keys, "JWT", &array), Err(JwtError::Malformed));
}

#[test]
fn discovery_follows_the_issuer() {
    let doc = discovery::document("https://example.com:8443/kownip");
    assert_eq!(doc["issuer"], "https://example.com:8443/kownip");
    assert_eq!(
        doc["token_endpoint"],
        "https://example.com:8443/kownip/oidc/token"
    );
    assert_eq!(
        doc["jwks_uri"],
        "https://example.com:8443/kownip/.well-known/jwks.json"
    );
    assert_eq!(
        doc["id_token_signing_alg_values_supported"],
        json!(["RS256"])
    );
}
