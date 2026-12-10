//! Token tests: claims, `at_hash` and the access token checks.

use aws_lc_rs::rsa::{KeyPair, KeySize};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{json, Map, Value};

use super::*;

const ISS: &str = "https://media.example.com";
const NOW: i64 = 1_772_600_767;

fn fixture() -> (KeyPair, Vec<PublicJwk>) {
    use aws_lc_rs::signature::KeyPair as _;
    let key = KeyPair::generate(KeySize::Rsa2048).expect("generate");
    let parts = aws_lc_rs::rsa::PublicKeyComponents::<Vec<u8>>::from(key.public_key());
    let jwk = PublicJwk {
        kty: "RSA".into(),
        use_: "sig".into(),
        alg: "RS256".into(),
        kid: "k1".into(),
        n: URL_SAFE_NO_PAD.encode(&parts.n),
        e: URL_SAFE_NO_PAD.encode(&parts.e),
    };
    (key, vec![jwk])
}

fn payload(token: &str) -> Value {
    let part = token.split('.').nth(1).expect("payload");
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).expect("b64")).expect("json")
}

fn header(token: &str) -> Value {
    let part = token.split('.').next().expect("header");
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).expect("b64")).expect("json")
}

fn user_claims() -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("sub".to_string(), json!("u1"));
    m.insert("name".to_string(), json!("Alice"));
    m
}

#[test]
fn id_token_carries_the_claims() {
    let (key, keys) = fixture();
    let token = id_token(
        ("k1", &key),
        ISS,
        "client1",
        user_claims(),
        NOW - 60,
        Some("n-0S6"),
        "abc",
        NOW,
    )
    .expect("sign");
    assert_eq!(header(&token)["typ"], "JWT");
    let claims = jwt::verify(&keys, "JWT", &token).expect("verify");
    assert_eq!(claims["sub"], "u1");
    assert_eq!(claims["name"], "Alice");
    assert_eq!(claims["iss"], ISS);
    assert_eq!(claims["aud"], "client1");
    assert_eq!(claims["exp"], NOW + 3600);
    assert_eq!(claims["iat"], NOW);
    assert_eq!(claims["auth_time"], NOW - 60);
    assert_eq!(claims["nonce"], "n-0S6");
    // Independently computed: base64url of the first 16 bytes of SHA-256("abc").
    assert_eq!(claims["at_hash"], "ungWv48Bz-pBQUDeXa4iIw");
}

#[test]
fn id_token_omits_a_missing_nonce() {
    let (key, _) = fixture();
    let token = id_token(
        ("k1", &key),
        ISS,
        "client1",
        user_claims(),
        NOW,
        None,
        "abc",
        NOW,
    )
    .expect("sign");
    assert!(payload(&token).get("nonce").is_none());
}

fn access(key: &KeyPair, ttl: i64) -> String {
    access_token(
        ("k1", key),
        ISS,
        "client1",
        "u1",
        "openid email",
        "fam1",
        NOW,
        ttl,
        NOW,
    )
    .expect("sign")
}

#[test]
fn access_token_is_rfc_9068() {
    let (key, keys) = fixture();
    let token = access(&key, 600);
    assert_eq!(header(&token)["typ"], "at+jwt");
    let claims = payload(&token);
    assert_eq!(claims["aud"], "client1");
    assert_eq!(claims["client_id"], "client1");
    assert_eq!(claims["exp"], NOW + 600);
    assert_eq!(claims["jti"].as_str().expect("jti").len(), 32);
    let checked = check_access_token(&keys, ISS, &token, NOW + 1).expect("check");
    assert_eq!(
        checked,
        AccessClaims {
            sub: "u1".to_string(),
            client_id: "client1".to_string(),
            scope: "openid email".to_string(),
            family_id: "fam1".to_string(),
            iat: NOW,
            exp: NOW + 600,
        }
    );
    assert_ne!(access(&key, 600), token, "jti differs");
}

#[test]
fn check_refuses_bad_tokens() {
    let (key, keys) = fixture();
    let token = access(&key, 600);
    // Expired (exp is exclusive).
    assert_eq!(
        check_access_token(&keys, ISS, &token, NOW + 600),
        Err(TokenError::Invalid)
    );
    // Wrong issuer.
    assert_eq!(
        check_access_token(&keys, "https://other.example.com", &token, NOW),
        Err(TokenError::Invalid)
    );
    // An ID token is not an access token.
    let id = id_token(
        ("k1", &key),
        ISS,
        "client1",
        user_claims(),
        NOW,
        None,
        "abc",
        NOW,
    )
    .expect("sign");
    assert_eq!(
        check_access_token(&keys, ISS, &id, NOW),
        Err(TokenError::Invalid)
    );
    // Tampered payload.
    let parts: Vec<&str> = token.split('.').collect();
    let forged = format!(
        "{}.{}.{}",
        parts[0],
        URL_SAFE_NO_PAD.encode(br#"{"sub":"u2"}"#),
        parts[2]
    );
    assert_eq!(
        check_access_token(&keys, ISS, &forged, NOW),
        Err(TokenError::Invalid)
    );
    // Signed by another key.
    let (other, _) = fixture();
    assert_eq!(
        check_access_token(&keys, ISS, &access(&other, 600), NOW),
        Err(TokenError::Invalid)
    );
    assert_eq!(
        check_access_token(&keys, ISS, "garbage", NOW),
        Err(TokenError::Invalid)
    );
}

#[test]
fn access_token_requires_a_family() {
    let (key, keys) = fixture();
    let claims = json!({
        "iss": ISS, "sub": "u1", "client_id": "client1", "scope": "openid",
        "iat": NOW, "exp": NOW + 600,
    });
    let token = jwt::sign(&key, "k1", ACCESS_TOKEN_TYP, &claims).expect("sign");
    assert_eq!(
        check_access_token(&keys, ISS, &token, NOW),
        Err(TokenError::Invalid)
    );
    assert!(payload(&access(&key, 600)).get("fid").is_some());
}

#[test]
fn id_token_hint_ignores_expiry_and_takes_both_aud_shapes() {
    let (key, keys) = fixture();
    let token = id_token(
        ("k1", &key),
        ISS,
        "client1",
        user_claims(),
        NOW,
        None,
        "abc",
        NOW - 10 * ID_TOKEN_TTL_S,
    )
    .expect("sign");
    assert!(payload(&token).get("fid").is_none());
    let hint = check_id_token_hint(&keys, ISS, &token).expect("hint");
    assert_eq!(hint.aud, "client1");

    let claims = json!({"iss": ISS, "sub": "u1", "aud": ["client2"]});
    let array = jwt::sign(&key, "k1", "JWT", &claims).expect("sign");
    assert_eq!(
        check_id_token_hint(&keys, ISS, &array).expect("hint"),
        IdHint {
            sub: "u1".to_string(),
            aud: "client2".to_string()
        }
    );
    let two = json!({"iss": ISS, "sub": "u1", "aud": ["a", "b"]});
    let two = jwt::sign(&key, "k1", "JWT", &two).expect("sign");
    assert_eq!(
        check_id_token_hint(&keys, ISS, &two),
        Err(TokenError::Invalid)
    );
    assert_eq!(
        check_id_token_hint(&keys, "https://other.example.com", &token),
        Err(TokenError::Invalid)
    );
    // An access token is not an ID token.
    assert_eq!(
        check_id_token_hint(&keys, ISS, &access(&key, 600)),
        Err(TokenError::Invalid)
    );
}
