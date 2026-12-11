//! Access keys, per-file URLs and the `/x/` mount.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::Request;
use http::StatusCode;
use http_body_util::BodyExt as _;

use super::Exports;
use crate::keys::{self, Credential, Keys, MacKey};
use moss_catalog::Store;
use moss_platform::db::dbtest::TestDb;
use moss_platform::identity;
use moss_platform::timestamp::Timestamp;
use moss_playback::mediabytes::Counter;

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
    keys: Keys,
    exports: Arc<Exports>,
    now: Arc<Mutex<i64>>,
    _films_root: tempfile::TempDir,
    _shows_root: tempfile::TempDir,
    /// The file in "Films", which bob may see.
    film: String,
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
        add_file(&store, "Shows", shows_root.path(), "Lost.mkv").await;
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

            exports,
            now,
            _films_root: films_root,
            _shows_root: shows_root,
            film,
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
