//! The signed-link tests, ported from `internal/playback/signedlink/signedlink_test.go`,
//! plus the Go-issued vectors in `tests/fixtures/signed-links.json`.

use super::*;

const TEST_KEY: &str = "test-signing-key-0123456789";

fn secs(n: i64) -> Duration {
    Duration(n * 1_000_000_000)
}

fn new_signer() -> Signer {
    Signer::new(&Secret::new(TEST_KEY)).expect("signer")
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
