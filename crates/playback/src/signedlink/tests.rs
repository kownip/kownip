//! The signed-link tests, ported from `internal/playback/signedlink/signedlink_test.go`,
//! plus the Go-issued vectors in `tests/fixtures/signed-links.json`.

use super::*;
use moss_platform::timestamp::{HOUR, MINUTE, SECOND};

const TEST_KEY: &str = "test-signing-key-0123456789";

fn secs(n: i64) -> Duration {
    Duration(n * 1_000_000_000)
}

fn base_time() -> Timestamp {
    Timestamp(1_700_000_000_000)
}

fn new_signer() -> Signer {
    Signer::new(&Secret::new(TEST_KEY)).expect("signer")
}

fn issue(signer: &Signer, file_id: &str, ttl: i64) -> String {
    signer.issue(file_id, Duration(ttl), base_time())
}

#[test]
fn new_requires_key() {
    assert!(Signer::new(&Secret::default()).is_err());
}

#[test]
fn round_trip() {
    let signer = new_signer();
    let token = issue(&signer, "file-42", MINUTE.nanos());

    let claims = signer.verify(&token, base_time()).expect("verify");
    assert_eq!(claims.file_id, "file-42");
    assert_eq!(
        claims.expires,
        base_time().0 / 1000 + MINUTE.nanos() / SECOND.nanos()
    );
}

#[test]
fn issue_handles_odd_file_ids() {
    let signer = new_signer();
    for id in ["", "0", "a:b:c", "12:34", "/hls/../master.m3u8?x=%2F"] {
        let claims = signer
            .verify(&issue(&signer, id, MINUTE.nanos()), base_time())
            .unwrap_or_else(|e| panic!("file id {id:?}: {e}"));
        assert_eq!(claims.file_id, id);
    }
}

#[test]
fn verify_errors() {
    let signer = new_signer();
    let other = Signer::new(&Secret::new("a-different-key")).expect("signer");

    let valid = issue(&signer, "file-1", MINUTE.nanos());
    let raw = base64_url_decode(&valid).expect("decode");

    let mut bad_payload = raw.clone();
    bad_payload[0] ^= 0x01; // inside the length prefix, still checksum-invalid
    let mut bad_mac = raw.clone();
    let last = bad_mac.len() - 1;
    bad_mac[last] ^= 0x01;

    let cases: Vec<(&str, String, Timestamp, Option<VerifyError>)> = vec![
        (
            "empty",
            String::new(),
            base_time(),
            Some(VerifyError::Malformed),
        ),
        (
            "not base64",
            "!!!not-base64!!!".to_string(),
            base_time(),
            Some(VerifyError::Malformed),
        ),
        (
            "truncated",
            valid[..valid.len() / 2].to_string(),
            base_time(),
            Some(VerifyError::Malformed),
        ),
        (
            "too short",
            base64_url_encode(b"short"),
            base_time(),
            Some(VerifyError::Malformed),
        ),
        (
            "tampered payload",
            base64_url_encode(&bad_payload),
            base_time(),
            Some(VerifyError::BadSignature),
        ),
        (
            "tampered mac",
            base64_url_encode(&bad_mac),
            base_time(),
            Some(VerifyError::BadSignature),
        ),
        (
            "different key",
            issue(&other, "file-1", MINUTE.nanos()),
            base_time(),
            Some(VerifyError::BadSignature),
        ),
        (
            "expired",
            valid.clone(),
            base_time().add(Duration(MINUTE.nanos() + SECOND.nanos())),
            Some(VerifyError::Expired),
        ),
        (
            "exact expiry",
            valid.clone(),
            base_time().add(MINUTE),
            Some(VerifyError::Expired),
        ),
        (
            "just before expiry",
            valid,
            base_time().add(Duration(MINUTE.nanos() - SECOND.nanos())),
            None,
        ),
    ];

    for (name, token, now, want) in cases {
        let got = signer.verify(&token, now);
        match want {
            None => assert!(got.is_ok(), "{name}: {:?}", got.err()),
            Some(want) => assert_eq!(got.unwrap_err(), want, "{name}"),
        }
    }
}

#[test]
fn middleware() {
    let signer = new_signer();
    let now = Timestamp::now();
    let valid = signer.issue("file-1", secs(60), now);
    let expired = signer.issue("file-1", Duration(-60_000_000_000), now);
    let other_file = signer.issue("file-2", secs(60), now);

    // (name, path, want, want path the next handler should see)
    #[allow(clippy::type_complexity)]
    let cases: Vec<(&str, String, Result<(), Reject>, Option<String>)> = vec![
        (
            "missing token",
            "/".to_string(),
            Err(Reject::NotFound),
            None,
        ),
        (
            "empty token segment",
            "//hls/file-1/master.m3u8".to_string(),
            Err(Reject::NotFound),
            None,
        ),
        (
            "bad token",
            "/garbage/hls/file-1/master.m3u8".to_string(),
            Err(Reject::Unauthorized),
            None,
        ),
        (
            "expired",
            format!("/{expired}/hls/file-1/master.m3u8"),
            Err(Reject::Unauthorized),
            None,
        ),
        (
            "other file",
            format!("/{other_file}/hls/file-1/master.m3u8"),
            Err(Reject::Forbidden),
            None,
        ),
        (
            "no protocol",
            format!("/{valid}"),
            Err(Reject::Forbidden),
            None,
        ),
        (
            "success",
            format!("/{valid}/hls/file-1/master.m3u8"),
            Ok(()),
            Some("/hls/file-1/master.m3u8".to_string()),
        ),
    ];

    for (name, path, want, want_path) in cases {
        let got = signer.authorize(&path, now);
        match want {
            Err(reject) => assert_eq!(got.unwrap_err(), reject, "{name}"),
            Ok(()) => {
                let authorized = got.unwrap_or_else(|e| panic!("{name}: {e:?}"));
                assert_eq!(authorized.path, want_path.unwrap(), "{name}");
                assert_eq!(authorized.escaped_path, "/hls/file-1/master.m3u8", "{name}");
            }
        }
    }
}

#[test]
fn token_charset() {
    let signer = new_signer();
    // A small deterministic generator stands in for Go's math/rand.
    let alphabet: Vec<char> = "abcdefghijklmnopqrstuvwxyz0123456789:/._%-+= "
        .chars()
        .collect();
    let mut state: u64 = 1;
    let mut next = move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as usize
    };
    for i in 0..1000 {
        let len = next() % 40;
        let id: String = (0..len)
            .map(|_| alphabet[next() % alphabet.len()])
            .collect();
        let token = signer.issue(
            &id,
            secs(60),
            base_time().add(Duration(i as i64 * 1_000_000_000)),
        );
        assert!(
            !token.contains('.') && !token.contains('/') && !token.contains('%'),
            "token {token:?} contains a reserved character"
        );
    }
}

/// Go's `FuzzVerify`: only the absence of a panic matters, so the port runs a
/// seeded corpus of well-formed, truncated and garbage tokens through `verify`.
#[test]
fn fuzz_verify() {
    let signer = new_signer();
    let issued = issue(&signer, "file-1", MINUTE.nanos());
    let short = issue(&signer, "", HOUR.nanos());
    let mut seeds: Vec<String> = vec![
        String::new(),
        "garbage".to_string(),
        issued,
        short[..short.len().min(10)].to_string(),
    ];

    // Deterministic pseudo-random strings over an alphabet that includes the
    // base64url alphabet, separators and bytes Go's decoder rejects.
    let alphabet: Vec<char> =
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_:/.+=% \u{7f}\u{0}é"
            .chars()
            .collect();
    let mut state: u64 = 0x9e3779b97f4a7c15;
    let mut next = move || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        (state >> 33) as usize
    };
    for _ in 0..5000 {
        let len = next() % 80;
        seeds.push(
            (0..len)
                .map(|_| alphabet[next() % alphabet.len()])
                .collect(),
        );
    }

    for token in &seeds {
        // A panic would fail the test; every answer is one of the three
        // refusals or a valid claim.
        if let Ok(claims) = signer.verify(token, base_time()) {
            assert!(base_time().0 < claims.expires.saturating_mul(1000));
        }
    }
}

#[test]
fn session_claim_round_trip() {
    let signer = new_signer();
    for (file_id, session_id) in [
        ("file-42", "0123456789abcdef0123456789abcdef"),
        ("file-42", ""),
        ("a:12:b", "fedcba98"),
    ] {
        let token = signer.issue_session(file_id, session_id, secs(60), base_time());
        let claims = signer.verify(&token, base_time()).expect("verify");
        assert_eq!(claims.file_id, file_id);
        assert_eq!(claims.session_id, session_id);
    }
}

#[test]
fn middleware_exposes_session_id() {
    let signer = new_signer();
    let token = signer.issue_session("file-1", "sess-9", secs(60), Timestamp::now());
    let path = format!("/{token}/hls/file-1/master.m3u8");
    let authorized = signer
        .authorize(&path, Timestamp::now())
        .expect("authorize");
    assert_eq!(authorized.session_id, "sess-9");
}

// RFC 4231's HMAC-SHA256 vectors, so the construction is pinned independently
// of Go.
#[test]
fn hmac_sha256_matches_rfc_4231() {
    let cases: [(&[u8], &[u8], &str); 4] = [
        (
            &[0x0b; 20],
            b"Hi There",
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
        ),
        (
            b"Jefe",
            b"what do ya want for nothing?",
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
        ),
        (
            &[0xaa; 20],
            &[0xdd; 50],
            "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe",
        ),
        (
            &[0xaa; 131],
            b"Test Using Larger Than Block-Size Key - Hash Key First",
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
        ),
    ];
    for (key, message, want) in cases {
        assert_eq!(hex::encode(hmac_sha256(key, message)), want);
    }
}

/// Compatibility data, never regenerated: every link that the old Go server
/// issued verifies here, and the same inputs still give the same token.
#[test]
fn go_issued_links_verify_and_rust_issues_the_same_token() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/signed-links.json"
    );
    let raw = std::fs::read(path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    let fixture: serde_json::Value = serde_json::from_slice(&raw).expect("fixture json");

    let key = fixture["signing_key"].as_str().expect("signing_key");
    let signer = Signer::new(&Secret::new(key)).expect("signer");

    for link in fixture["links"].as_array().expect("links") {
        let file_id = link["file_id"].as_str().expect("file_id");
        let session_id = link["session_id"].as_str().expect("session_id");
        let expires = link["expires_unix"].as_i64().expect("expires_unix");
        let token = link["token"].as_str().expect("token");

        let claims = signer
            .verify(token, Timestamp(expires * 1000 - 1000))
            .unwrap_or_else(|e| panic!("verify Go token for {file_id:?}: {e}"));
        assert_eq!(claims.file_id, file_id);
        assert_eq!(claims.session_id, session_id);
        assert_eq!(claims.expires, expires);
        assert_eq!(
            signer.verify(token, Timestamp(expires * 1000)).unwrap_err(),
            VerifyError::Expired,
            "a token is dead at its expiry second"
        );

        let issued = signer.issue_session(
            file_id,
            session_id,
            secs(3600),
            Timestamp((expires - 3600) * 1000),
        );
        assert_eq!(issued, token, "Rust must issue Go's bytes for {file_id:?}");
    }

    for reject in fixture["rejects"].as_array().expect("rejects") {
        let token = reject["token"].as_str().expect("token");
        let reason = reject["reason"].as_str().expect("reason");
        let got = signer
            .verify(token, Timestamp(1_700_000_000_000))
            .expect_err("a rejected vector verified");
        let want = match reason {
            "malformed" => VerifyError::Malformed,
            "bad_signature" => VerifyError::BadSignature,
            "expired" => VerifyError::Expired,
            other => panic!("unknown reject reason {other:?}"),
        };
        assert_eq!(got, want, "vector {token:?}");
    }
}
