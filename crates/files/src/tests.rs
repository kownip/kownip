//! Access keys, per-file URLs and the `/x/` mount.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::Request;
use http::StatusCode;
use http_body_util::BodyExt as _;

use super::{url_for, Exports};
use crate::core::keys::{self, Credential, Keys, MacKey};
use crate::core::tree::Entry;
use moss_catalog::Store;
use moss_platform::db::dbtest::TestDb;
use moss_platform::identity;
use moss_platform::secrets::Secret;
use moss_platform::timestamp::Timestamp;
use moss_playback::mediabytes::Counter;

#[test]
fn the_url_carries_the_key_the_mac_the_file_and_the_name() {
    let key = Credential {
        id: "k1".to_string(),
        key: MacKey::of(&Secret::new("ksk_test")),
    };
    let entry = Entry {
        file_id: "f1".to_string(),
        path: "Films/Heat (1995).mkv".to_string(),
        size: 9,
        modified: Timestamp(0),
        version: "v1".to_string(),
        library_id: "lib".to_string(),
        on_demand: false,
    };
    let mac = keys::mac(&key.key, "f1");
    assert_eq!(
        url_for(&key, &entry, "https://media.example/"),
        format!("https://media.example/x/k1/{mac}/f1/Heat%20%281995%29.mkv")
    );
}

#[test]
fn a_mac_is_16_bytes_of_the_hmac_and_checks_the_file() {
    let secret = MacKey::of(&Secret::new("ksk_test"));
    let mac = keys::mac(&secret, "f1");
    assert_eq!(mac.len(), 22, "16 bytes in unpadded base64url");
    assert!(keys::verify(&secret, "f1", &mac));
    assert!(!keys::verify(&secret, "f2", &mac));
    assert!(!keys::verify(
        &MacKey::of(&Secret::new("ksk_other")),
        "f1",
        &mac
    ));
    assert!(!keys::verify(&secret, "f1", &mac[..21]));
    assert!(!keys::verify(&secret, "f1", "not base64!"));
    // A longer value that starts with the mac is not accepted.
    let longer = format!("{mac}AAAAAAAAAAAAAAAAAAAAAA");
    assert!(!keys::verify(&secret, "f1", &longer));
}

/// Libraries per user; every other user sees none.
struct Grants(HashMap<String, Vec<String>>);

#[async_trait::async_trait]
impl identity::Access for Grants {
    async fn libraries(&self, user_id: &str) -> Result<Vec<String>, identity::Error> {
        Ok(self.0.get(user_id).cloned().unwrap_or_default())
    }
}

/// A database with two users (`u-admin`, an admin, and `u-bob`, who may see
/// only the "Films" library), two libraries with one file each on disk, and
/// the `/x/` mount on a settable clock.
struct Fixture {
    db: TestDb,
    store: Arc<Store>,
    keys: Keys,
    exports: Arc<Exports>,
    now: Arc<Mutex<i64>>,
    _films_root: tempfile::TempDir,
    _shows_root: tempfile::TempDir,
    /// The file in "Films", which bob may see.
    film: String,
    /// The file in "Shows", which bob may not see.
    show: String,
}

impl Fixture {
    async fn new() -> Fixture {
        let db = moss_platform::db::dbtest::open_test_db().await;
        for (id, username, admin) in [("u-admin", "admin", true), ("u-bob", "bob", false)] {
            db.db()
                .query(
                    "INSERT INTO users (id, username, display_name, is_admin, created_at, updated_at) \
                     VALUES (?, ?, ?, ?, 0, 0)",
                )
                .bind(id)
                .bind(username)
                .bind(username)
                .bind(admin)
                .execute(db.db())
                .await
                .expect("user");
        }
        let store = Arc::new(Store::new(db.db().clone()));
        let films_root = tempfile::tempdir().expect("root");
        let shows_root = tempfile::tempdir().expect("root");
        let (films, film) = add_file(&store, "Films", films_root.path(), "Heat.mkv").await;
        let (_, show) = add_file(&store, "Shows", shows_root.path(), "Lost.mkv").await;
        let grants = Grants(HashMap::from([("u-bob".to_string(), vec![films])]));
        let now = Arc::new(Mutex::new(1_000_000));
        let clock = {
            let now = Arc::clone(&now);
            Arc::new(move || Timestamp(*now.lock().expect("clock")))
        };
        let exports = Arc::new(
            Exports::new(Arc::clone(&store), Counter::new(None))
                .with_access(Arc::new(grants))
                .with_clock(clock),
        );
        Fixture {
            keys: Keys::new(db.db().clone()),
            db,
            store,
            exports,
            now,
            _films_root: films_root,
            _shows_root: shows_root,
            film,
            show,
        }
    }

    async fn key(&self, user_id: &str) -> Credential {
        let (key, secret) = self
            .keys
            .create("player", user_id, self.at())
            .await
            .expect("key");
        Credential {
            id: key.id,
            key: MacKey::of(&secret),
        }
    }

    fn at(&self) -> Timestamp {
        Timestamp(*self.now.lock().expect("clock"))
    }

    fn advance(&self, ms: i64) {
        *self.now.lock().expect("clock") += ms;
    }

    /// GETs `path` on the mount; returns the status and body.
    async fn get_path(&self, path: &str) -> (StatusCode, Vec<u8>) {
        let request = Request::builder()
            .uri(path)
            .body(Body::empty())
            .expect("request");
        let response = self.exports.handle(request).await;
        let status = response.status();
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec();
        (status, body)
    }

    /// GETs `file` with a good mac for `key`.
    async fn get(&self, key: &Credential, file: &str) -> (StatusCode, Vec<u8>) {
        let mac = keys::mac(&key.key, file);
        self.get_path(&format!("/x/{}/{mac}/{file}/any-name.mkv", key.id))
            .await
    }

    async fn last_used(&self, key: &Credential) -> Option<Timestamp> {
        self.keys
            .get(&key.id)
            .await
            .expect("get")
            .expect("key")
            .last_used_at
    }
}

/// A library `name` at `root` with one movie file `rel` holding `rel`'s
/// bytes; returns the library and file ids.
async fn add_file(
    store: &Store,
    name: &str,
    root: &std::path::Path,
    rel: &str,
) -> (String, String) {
    let mut library = moss_catalog::Library {
        name: name.to_string(),
        kind: moss_catalog::KIND_MOVIES.to_string(),
        root_path: root.to_string_lossy().into_owned(),
        ..moss_catalog::Library::default()
    };
    store.create_library(&mut library).await.expect("library");
    std::fs::write(root.join(rel), rel.as_bytes()).expect("write");
    let mut movie = moss_catalog::Movie {
        library_id: library.id.clone(),
        title: rel.to_string(),
        sort_title: rel.to_string(),
        ..moss_catalog::Movie::default()
    };
    store.create_movie(&mut movie).await.expect("movie");
    let mut file = moss_catalog::VideoFile {
        owner_kind: moss_catalog::OWNER_MOVIE.to_string(),
        owner_id: movie.id.clone(),
        library_id: library.id.clone(),
        rel_path: rel.to_string(),
        size: rel.len() as i64,
        mtime: Timestamp(1_000),
        version: "v1".to_string(),
        ..moss_catalog::VideoFile::default()
    };
    store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("file");
    (library.id, file.id)
}

#[tokio::test]
async fn a_good_url_serves_the_file_inline() {
    let fx = Fixture::new().await;
    let key = fx.key("u-bob").await;
    let mac = keys::mac(&key.key, &fx.film);
    let request = Request::builder()
        .uri(format!("/x/{}/{mac}/{}/Heat.mkv", key.id, fx.film))
        .body(Body::empty())
        .expect("request");
    let response = fx.exports.handle(request).await;
    assert_eq!(response.status(), StatusCode::OK);
    let disposition = response.headers()[http::header::CONTENT_DISPOSITION]
        .to_str()
        .expect("ascii")
        .to_string();
    assert!(disposition.starts_with("inline; "), "{disposition}");
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    assert_eq!(&body[..], b"Heat.mkv");
}

#[tokio::test]
async fn the_name_segment_is_ignored() {
    let fx = Fixture::new().await;
    let key = fx.key("u-bob").await;
    let mac = keys::mac(&key.key, &fx.film);
    for name in ["", "/", "/Other.mp4", "/a/b/c"] {
        let path = format!("/x/{}/{mac}/{}{name}", key.id, fx.film);
        assert_eq!(fx.get_path(&path).await.0, StatusCode::OK, "{path}");
    }
}

#[tokio::test]
async fn a_bad_mac_or_an_unknown_key_is_401() {
    let fx = Fixture::new().await;
    let key = fx.key("u-bob").await;
    // The mac of another file.
    let other = keys::mac(&key.key, &fx.show);
    let path = format!("/x/{}/{other}/{}/Heat.mkv", key.id, fx.film);
    assert_eq!(fx.get_path(&path).await.0, StatusCode::UNAUTHORIZED);
    let path = format!("/x/{}/garbage/{}/Heat.mkv", key.id, fx.film);
    assert_eq!(fx.get_path(&path).await.0, StatusCode::UNAUTHORIZED);

    let unknown = Credential {
        id: "no-such-key".to_string(),
        key: key.key.clone(),
    };
    assert_eq!(fx.get(&unknown, &fx.film).await.0, StatusCode::UNAUTHORIZED);
    // A short path names no file.
    let path = format!("/x/{}/{other}", key.id);
    assert_eq!(fx.get_path(&path).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_revoked_key_and_a_disabled_user_are_401() {
    let fx = Fixture::new().await;
    let key = fx.key("u-bob").await;
    assert_eq!(fx.get(&key, &fx.film).await.0, StatusCode::OK);
    fx.keys.revoke(&key.id, fx.at()).await.expect("revoke");
    assert_eq!(fx.get(&key, &fx.film).await.0, StatusCode::UNAUTHORIZED);

    let key = fx.key("u-bob").await;
    fx.db
        .db()
        .query("UPDATE users SET disabled = ? WHERE id = ?")
        .bind(true)
        .bind("u-bob")
        .execute(fx.db.db())
        .await
        .expect("disable");
    assert_eq!(fx.get(&key, &fx.film).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_library_the_user_cannot_see_is_404() {
    let fx = Fixture::new().await;
    let bob = fx.key("u-bob").await;
    assert_eq!(fx.get(&bob, &fx.show).await.0, StatusCode::NOT_FOUND);
    // The admin sees every library.
    let admin = fx.key("u-admin").await;
    assert_eq!(fx.get(&admin, &fx.show).await.0, StatusCode::OK);
}

#[tokio::test]
async fn a_removed_or_unknown_file_is_404() {
    let fx = Fixture::new().await;
    let key = fx.key("u-bob").await;
    fx.store
        .mark_file_removed(&fx.film, fx.at())
        .await
        .expect("remove");
    assert_eq!(fx.get(&key, &fx.film).await.0, StatusCode::NOT_FOUND);
    assert_eq!(fx.get(&key, "no-such-file").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn last_used_is_written_at_most_once_a_minute() {
    let fx = Fixture::new().await;
    let key = fx.key("u-bob").await;
    assert_eq!(fx.last_used(&key).await, None);

    let first = fx.at();
    fx.get(&key, &fx.film).await;
    assert_eq!(fx.last_used(&key).await, Some(first));

    fx.advance(keys::LAST_USED_EVERY_MS - 1);
    fx.get(&key, &fx.film).await;
    assert_eq!(fx.last_used(&key).await, Some(first), "within the minute");

    fx.advance(1);
    fx.get(&key, &fx.film).await;
    let second = fx.at();
    assert_eq!(fx.last_used(&key).await, Some(second));

    // A refused request is not a use.
    fx.advance(keys::LAST_USED_EVERY_MS);
    let path = format!("/x/{}/garbage/{}/x", key.id, fx.film);
    fx.get_path(&path).await;
    assert_eq!(fx.last_used(&key).await, Some(second));
}

#[tokio::test]
async fn a_key_shows_its_secret_once_and_is_kept_when_revoked() {
    let fx = Fixture::new().await;
    let (key, secret) = fx
        .keys
        .create("Jellyfin", "u-bob", Timestamp(5_000))
        .await
        .expect("create");
    assert!(secret.reveal().starts_with(keys::SECRET_PREFIX));
    assert_eq!(secret.reveal().len(), keys::SECRET_PREFIX.len() + 43);
    assert_eq!(
        (key.name.as_str(), key.username.as_str()),
        ("Jellyfin", "bob")
    );
    let listed = serde_json::to_string(&fx.keys.list().await.expect("list")).expect("json");
    assert!(
        !listed.contains(secret.reveal()),
        "the list hides the secret"
    );
    assert!(!listed.contains("secret"));

    let revoked = fx
        .keys
        .revoke(&key.id, Timestamp(6_000))
        .await
        .expect("revoke")
        .expect("key");
    assert_eq!(revoked.revoked_at, Some(Timestamp(6_000)));
    // Revoking again keeps the first time.
    let again = fx
        .keys
        .revoke(&key.id, Timestamp(7_000))
        .await
        .expect("revoke")
        .expect("key");
    assert_eq!(again.revoked_at, Some(Timestamp(6_000)));
    assert_eq!(fx.keys.list().await.expect("list").len(), 1, "kept");
    assert!(fx.keys.holder(&key.id).await.expect("holder").is_none());
    assert!(fx
        .keys
        .revoke("no-such-key", Timestamp(7_000))
        .await
        .expect("revoke")
        .is_none());
}

#[tokio::test]
async fn a_key_for_an_unknown_user_is_refused_and_a_deleted_user_drops_its_keys() {
    let fx = Fixture::new().await;
    assert!(matches!(
        fx.keys.create("x", "no-such-user", Timestamp(0)).await,
        Err(keys::CreateError::UnknownUser)
    ));
    fx.key("u-bob").await;
    fx.key("u-admin").await;
    fx.db
        .db()
        .query("DELETE FROM users WHERE id = ?")
        .bind("u-bob")
        .execute(fx.db.db())
        .await
        .expect("delete");
    let left = fx.keys.list().await.expect("list");
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].user_id, "u-admin");
}
