//! The fast start routes of a download client, and deleting a client's
//! store folder with its last client. Hosts end in `.invalid`, and no
//! connection is kept open, so no provider is ever reached.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::Value;
use tower::ServiceExt as _;

use super::Handler;
use moss_acquisition::clients::model::{ClientSettings, FastStartFields};
use moss_acquisition::clients::store::Store;
use moss_download::engine_usenet::{Server, UsenetRuntime};
use moss_download::fast_start::{self, store_dir};
use moss_platform::api;
use moss_platform::db::dbtest;
use moss_platform::identity::{with_user, User};
use moss_platform::secrets::Secret;
use moss_platform::timestamp::Timestamp;

const KIB: u64 = 1024;
/// Smaller than head and tail: a whole file is in scope.
const SMALL: u64 = 512 * KIB;
const BIG: u64 = 64 * 1024 * KIB;
const PIECE: u64 = 256 * KIB;

struct Env {
    _db: dbtest::TestDb,
    _folder: tempfile::TempDir,
    usenet: Arc<UsenetRuntime>,
    store: Store,
    app: axum::Router,
}

async fn env() -> Env {
    let folder = tempfile::tempdir().unwrap();
    let usenet = Arc::new(UsenetRuntime::new(folder.path().to_path_buf()));
    let db = dbtest::open_test_db().await;
    let mut mux = api::Mux::new();
    Handler::new(
        Store::new(db.db().clone()),
        moss_acquisition::quality::Store::new(db.db().clone()),
        moss_acquisition::poll::PollWaker::default(),
    )
    .with_usenet(Arc::clone(&usenet))
    .routes(&mut mux);
    Env {
        store: Store::new(db.db().clone()),
        app: mux.router(),
        usenet,
        _folder: folder,
        _db: db,
    }
}

fn settings(kind: &str, host: &str) -> ClientSettings {
    ClientSettings {
        name: format!("{kind} {host}"),
        kind: kind.into(),
        host: host.into(),
        port: 563,
        use_tls: false,
        url_base: String::new(),
        username: "u".into(),
        category: "kownip".into(),
        priority: 1,
        enabled: true,
        remove_completed: true,
        remove_failed: true,
        watch_folder: String::new(),
        completed_folder: String::new(),
        on_demand: kind == "usenet",
        seed_ratio: None,
        seed_minutes: None,
        connections: (kind == "usenet").then_some(4),
        verify: None,
        on_unhealthy: None,
        on_import_failure: None,
        redownload_failed: None,
        repair: None,
        tags: Vec::new(),
        fast_start: FastStartFields {
            idle_connections: Some(0),
            ..FastStartFields::default()
        },
    }
}

impl Env {
    async fn client(&self, id: &str, s: &ClientSettings) {
        self.store
            .create_client(id, s, &Secret::new("p"), Timestamp(1_700_000_000_000))
            .await
            .unwrap();
    }

    async fn call(&self, method: Method, uri: &str, admin: Option<bool>) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .body(Body::empty())
            .unwrap();
        if let Some(is_admin) = admin {
            with_user(
                request.extensions_mut(),
                User {
                    id: "u1".into(),
                    username: "u".into(),
                    display_name: "U".into(),
                    is_admin,
                },
            );
        }
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, value)
    }

    async fn stats(&self, id: &str) -> Value {
        let uri = format!("/api/v1/admin/download-clients/{id}/fast-start");
        let (status, body) = self.call(Method::GET, &uri, Some(true)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn clear(&self, id: &str) {
        let uri = format!("/api/v1/admin/download-clients/{id}/fast-start");
        let (status, body) = self.call(Method::DELETE, &uri, Some(true)).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }

    fn dir_of(&self, s: &ClientSettings) -> PathBuf {
        store_dir(self.usenet.folder(), &server(s).key())
    }

    /// Fills the store of `s` on disk with no engine running.
    async fn fill_on_disk(&self, s: &ClientSettings) {
        let dir = self.dir_of(s);
        let store = fast_start::Store::open(dir.clone(), s.fast_start_settings()).unwrap();
        put_two(&store);
        drop(store);
        // The writer handles the queue, writes the metas and ends.
        until("metas written", || {
            dir.join("aa01.meta").exists() && dir.join("bb02.meta").exists()
        })
        .await;
    }
}

fn server(s: &ClientSettings) -> Server {
    Server::of(&s.connection(&Secret::new("p")))
}

/// A whole small file and part of a big one, both download ahead.
fn put_two(store: &fast_start::Store) {
    let data = vec![7u8; PIECE as usize];
    for at in (0..SMALL).step_by(PIECE as usize) {
        store.put("aa01", SMALL, at, &data);
    }
    store.put("bb02", BIG, 0, &data);
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn files_in(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |r| r.count())
}

fn assert_two(body: &Value) {
    assert_eq!(body["entries"], 2, "{body}");
    assert_eq!(body["full_entries"], 1, "{body}");
    assert_eq!(body["ahead_entries"], 2, "{body}");
    assert_eq!(body["bytes_used"], SMALL + PIECE, "{body}");
    assert_eq!(body["enabled"], true, "{body}");
    assert_eq!(
        body["bytes_limit"],
        fast_start::Settings::default().fast_start_bytes
    );
    assert!(body["ceiling_bytes"].is_u64(), "{body}");
}

#[tokio::test]
async fn stats_and_clear_with_a_running_engine() {
    let env = env().await;
    let s = settings("usenet", "fs-running.invalid");
    env.client("c", &s).await;
    let engine = env.usenet.engine(&server(&s)).await.unwrap();
    let store = Arc::clone(engine.fast_start().unwrap());
    put_two(&store);
    until("stored", || store.stats().bytes == SMALL + PIECE).await;

    let body = env.stats("c").await;
    assert_two(&body);
    assert_eq!(body["running"], true);

    env.clear("c").await;
    let body = env.stats("c").await;
    assert_eq!(body["entries"], 0, "{body}");
    assert_eq!(body["bytes_used"], 0, "{body}");
    let dir = env.dir_of(&s);
    until("files deleted", || files_in(&dir) == 0).await;
    // The store fills again.
    put_two(&store);
    until("stored again", || store.stats().files == 2).await;
    env.usenet.stop(&server(&s).key()).await;
}

#[tokio::test]
async fn stats_and_clear_without_an_engine_read_the_disk() {
    let env = env().await;
    let s = settings("usenet", "fs-disk.invalid");
    env.client("c", &s).await;
    env.fill_on_disk(&s).await;

    let body = env.stats("c").await;
    assert_two(&body);
    assert_eq!(body["running"], false);
    assert_eq!(body["hits_bytes"], 0);
    let key = server(&s).key();
    assert!(env.usenet.running(&key).await.is_none(), "not started");

    env.clear("c").await;
    assert_eq!(files_in(&env.dir_of(&s)), 0);
    assert_eq!(env.stats("c").await["entries"], 0);
    assert!(env.usenet.running(&key).await.is_none(), "not started");
}
