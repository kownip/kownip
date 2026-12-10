//! Key store tests, with a temp data dir and an injectable clock.

use std::os::unix::fs::PermissionsExt as _;
use std::sync::{Arc, Mutex};

use super::*;
use moss_platform::db::dbtest;
use moss_platform::timestamp::Timestamp;

const START: i64 = 1_772_600_767_000;

struct Harness {
    db: Db,
    data: tempfile::TempDir,
    clock: Arc<Mutex<Timestamp>>,
    _test_db: dbtest::TestDb,
}

impl Harness {
    async fn new() -> Harness {
        let test_db = dbtest::open_test_db().await;
        Harness {
            db: test_db.db().clone(),
            data: tempfile::tempdir().expect("tempdir"),
            clock: Arc::new(Mutex::new(Timestamp(START))),
            _test_db: test_db,
        }
    }

    fn now(&self) -> users::Clock {
        let read = Arc::clone(&self.clock);
        Arc::new(move || *read.lock().expect("clock"))
    }

    fn advance_ms(&self, ms: i64) {
        let mut clock = self.clock.lock().expect("clock");
        *clock = Timestamp(clock.0 + ms);
    }

    async fn open(&self) -> KeyStore {
        KeyStore::open(self.db.clone(), self.data.path(), self.now())
            .await
            .expect("open")
    }

    fn file(&self, kid: &str) -> std::path::PathBuf {
        self.data
            .path()
            .join("oidc")
            .join(format!("signing-{kid}.der"))
    }

    async fn rows(&self) -> i64 {
        self.db
            .query("SELECT COUNT(*) AS n FROM oidc_signing_keys")
            .fetch_one(&self.db)
            .await
            .expect("count")
            .get("n")
            .expect("n")
    }
}

#[tokio::test]
async fn first_open_creates_a_private_file_and_a_public_row() {
    let h = Harness::new().await;
    let store = h.open().await;
    let (kid, key) = store.signer();

    let dir = h.data.path().join("oidc");
    assert_eq!(
        std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let file = h.file(&kid);
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let der = std::fs::read(&file).unwrap();
    assert!(KeyPair::from_pkcs8(&der).is_ok());
    assert_eq!(key.public_modulus_len(), 256);

    let row =
        h.db.query("SELECT kid, alg, public_jwk, created_at, retired_at FROM oidc_signing_keys")
            .fetch_one(&h.db)
            .await
            .unwrap();
    let jwk: String = row.get("public_jwk").unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&jwk).unwrap();
    for private in ["d", "p", "q", "dp", "dq", "qi"] {
        assert!(parsed.get(private).is_none(), "{private} stored");
    }
    assert_eq!(parsed["kid"], kid);
    let alg: String = row.get("alg").unwrap();
    assert_eq!(alg, "RS256");
    // No column holds the key bytes.
    let all = format!("{}{}{}", row.get::<String>("kid").unwrap(), alg, jwk);
    let needle = URL_SAFE_NO_PAD.encode(&der[der.len() - 32..]);
    assert!(!all.contains(&needle));
    assert_eq!(store.published().len(), 1);
}

#[tokio::test]
async fn second_open_reuses_the_key() {
    let h = Harness::new().await;
    let first = h.open().await.signer().0;
    let second = h.open().await.signer().0;
    assert_eq!(first, second);
    assert_eq!(h.rows().await, 1);
}

#[tokio::test]
async fn rotate_publishes_both_and_prunes_old_ones() {
    let h = Harness::new().await;
    let store = h.open().await;
    let first = store.signer().0;

    let second = store.rotate().await.unwrap();
    assert_ne!(first, second);
    assert_eq!(store.signer().0, second);
    let kids: Vec<String> = store.published().into_iter().map(|k| k.kid).collect();
    assert_eq!(kids, vec![second.clone(), first.clone()]);
    assert!(h.file(&first).exists());

    h.advance_ms(RETAIN_MS + 1);
    let third = store.rotate().await.unwrap();
    let kids: Vec<String> = store.published().into_iter().map(|k| k.kid).collect();
    assert_eq!(kids, vec![third, second]);
    assert!(!h.file(&first).exists());
    assert_eq!(h.rows().await, 2);
    let gone =
        h.db.query("SELECT kid FROM oidc_signing_keys WHERE kid = ?")
            .bind(first)
            .fetch_optional(&h.db)
            .await
            .unwrap();
    assert!(gone.is_none());
}

#[tokio::test]
async fn a_missing_key_file_is_replaced() {
    let h = Harness::new().await;
    let old = h.open().await.signer().0;
    std::fs::remove_file(h.file(&old)).unwrap();

    let store = h.open().await;
    let new = store.signer().0;
    assert_ne!(old, new);
    let retired =
        h.db.query("SELECT retired_at FROM oidc_signing_keys WHERE kid = ?")
            .bind(old.clone())
            .fetch_one(&h.db)
            .await
            .unwrap();
    assert_eq!(
        retired.get::<Option<i64>>("retired_at").unwrap(),
        Some(START)
    );
    assert!(h.file(&new).exists());
    assert_eq!(store.published().len(), 2);
}

#[tokio::test]
async fn concurrent_rotations_leave_one_active_key() {
    let h = Harness::new().await;
    let store = h.open().await;
    let (a, b) = tokio::join!(store.rotate(), store.rotate());
    a.unwrap();
    b.unwrap();
    let rows =
        h.db.query("SELECT kid FROM oidc_signing_keys WHERE retired_at IS NULL")
            .fetch_all(&h.db)
            .await
            .unwrap();
    assert_eq!(rows.len(), 1);
    let kid: String = rows[0].get("kid").unwrap();
    assert_eq!(store.signer().0, kid);
}
