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

fn user_claims() -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("sub".to_string(), json!("u1"));
    m.insert("name".to_string(), json!("Alice"));
    m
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
