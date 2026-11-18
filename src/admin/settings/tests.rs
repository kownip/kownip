//! The Go tests of `internal/admin/settings`, ported.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::connect_info::ConnectInfo;
use http::{Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::value::RawValue;
use serde_json::{json, Value};

use super::http::Handler;
use super::service::{Applier, BoxFuture, HardwareSettings, Options, Service, Stored};
use super::store::Store;
use super::workdir::{LibraryRoots, WORK_DIR_KEY};
use super::Error;
use crate::platform::api::{self, Failure};
use crate::platform::config::{Config, Resolved, SettingValue, Source};
use crate::platform::db::dbtest;
use crate::platform::logging::Level;
use crate::platform::secrets::Secret;
use crate::timestamp::{Duration, HOUR, MINUTE};

// --- fixtures ---------------------------------------------------------

#[derive(Default)]
struct FakeStoreState {
    values: HashMap<String, String>,
    all_error: Option<String>,
    applied: usize,
}

#[derive(Clone, Default)]
struct FakeStore {
    state: Arc<Mutex<FakeStoreState>>,
}

impl FakeStore {
    fn new(values: Option<HashMap<String, String>>) -> FakeStore {
        let store = FakeStore::default();
        store.state.lock().unwrap().values = values.unwrap_or_default();
        store
    }

    fn values(&self) -> HashMap<String, String> {
        self.state.lock().unwrap().values.clone()
    }

    fn applied(&self) -> usize {
        self.state.lock().unwrap().applied
    }

    fn fail_all(&self) {
        self.state.lock().unwrap().all_error = Some("boom".to_string());
    }
}

impl Stored for FakeStore {
    fn all(&self) -> BoxFuture<'_, Result<BTreeMap<String, String>, Error>> {
        Box::pin(async move {
            let state = self.state.lock().unwrap();
            if let Some(error) = &state.all_error {
                return Err(Error::new(error.clone()));
            }
            Ok(state.values.clone().into_iter().collect())
        })
    }

    fn apply(
        &self,
        set: BTreeMap<String, String>,
        remove: Vec<String>,
    ) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            let mut state = self.state.lock().unwrap();
            state.applied += 1;
            for (key, value) in set {
                state.values.insert(key, value);
            }
            for key in remove {
                state.values.remove(&key);
            }
            Ok(())
        })
    }
}

#[derive(Default)]
struct FakeApplier {
    log_level: Mutex<Option<Level>>,
    max_streams: Mutex<Option<i64>>,
    max_concurrent: Mutex<Option<i64>>,
    ttl: Mutex<Option<Duration>>,
    applied: Mutex<Vec<String>>,
    tasks: Mutex<HashMap<String, SettingValue>>,
    hardware: Mutex<Vec<HardwareSettings>>,
    search: Mutex<HashMap<String, SettingValue>>,
    servers: Mutex<HashMap<String, SettingValue>>,
    playback: Mutex<HashMap<String, SettingValue>>,
}

impl FakeApplier {
    fn applied(&self) -> Vec<String> {
        self.applied.lock().unwrap().clone()
    }

    fn hardware(&self) -> Vec<HardwareSettings> {
        self.hardware.lock().unwrap().clone()
    }

    fn tasks(&self) -> HashMap<String, SettingValue> {
        self.tasks.lock().unwrap().clone()
    }

    fn log_level(&self) -> Option<Level> {
        *self.log_level.lock().unwrap()
    }

    fn max_streams(&self) -> Option<i64> {
        *self.max_streams.lock().unwrap()
    }
}

impl Applier for FakeApplier {
    fn set_log_level(&self, level: Level) {
        *self.log_level.lock().unwrap() = Some(level);
        self.applied.lock().unwrap().push("MOSS_LOG_LEVEL".into());
    }

    fn set_transcode_max_streams(&self, n: i64) {
        *self.max_streams.lock().unwrap() = Some(n);
        self.applied
            .lock()
            .unwrap()
            .push("MOSS_TRANSCODE_MAX_STREAMS".into());
    }

    fn set_transcode_max_concurrent(&self, n: i64) {
        *self.max_concurrent.lock().unwrap() = Some(n);
        self.applied
            .lock()
            .unwrap()
            .push("MOSS_TRANSCODE_MAX_CONCURRENT".into());
    }

    fn set_playback_link_ttl(&self, ttl: Duration) {
        *self.ttl.lock().unwrap() = Some(ttl);
        self.applied
            .lock()
            .unwrap()
            .push("MOSS_PLAYBACK_LINK_TTL".into());
    }

    fn set_playback_setting(&self, key: &str, value: &SettingValue) {
        self.playback
            .lock()
            .unwrap()
            .insert(key.to_string(), value.clone());
    }

    fn set_server_setting(&self, key: &str, value: &SettingValue) {
        self.servers
            .lock()
            .unwrap()
            .insert(key.to_string(), value.clone());
    }

    fn set_task_setting(&self, key: &str, value: &SettingValue) {
        self.tasks
            .lock()
            .unwrap()
            .insert(key.to_string(), value.clone());
    }

    fn set_search_setting(&self, key: &str, value: &SettingValue) {
        self.search
            .lock()
            .unwrap()
            .insert(key.to_string(), value.clone());
    }

    fn set_hardware(&self, settings: HardwareSettings) {
        self.hardware.lock().unwrap().push(settings);
    }
}

fn test_config() -> Config {
    Config {
        http_addr: "127.0.0.1:8080".into(),
        data_dir: "data".into(),
        db_driver: "sqlite".into(),
        db_dsn: "data/moss.db".into(),
        log_level: "info".into(),
        playback_link_ttl: 6 * HOUR,
        ..Config::default()
    }
}

fn raw(value: Value) -> Box<RawValue> {
    RawValue::from_string(serde_json::to_string(&value).unwrap()).unwrap()
}

fn patch(pairs: &[(&str, Value)]) -> BTreeMap<String, Box<RawValue>> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), raw(value.clone())))
        .collect()
}

fn service(
    cfg: Config,
    store: Arc<FakeStore>,
    applier: Arc<FakeApplier>,
    opts: Options,
) -> Arc<Service> {
    Arc::new(Service::new(cfg, store, Some(applier), opts))
}

fn want_api_error(failure: Failure, status: StatusCode, code: &str) -> api::Error {
    match failure {
        Failure::Api(error) => {
            assert_eq!(
                (error.status, error.code.as_str()),
                (status, code),
                "error = {} {}",
                error.status,
                error.code
            );
            error
        }
        Failure::Internal(error) => panic!("error = {error}, want an API error"),
    }
}

fn details(error: &api::Error) -> HashMap<String, Value> {
    let Some(details) = &error.details else {
        return HashMap::new();
    };
    match serde_json::from_str::<Value>(details.get()) {
        Ok(Value::Object(map)) => map.into_iter().collect(),
        _ => HashMap::new(),
    }
}

fn resolved_value(resolved: &[Resolved], key: &str) -> Resolved {
    resolved
        .iter()
        .find(|r| r.key() == key)
        .unwrap_or_else(|| panic!("{key} missing from result"))
        .clone()
}

// --- the store contract -----------------------------------------------

#[tokio::test]
async fn store_contract() {
    let db = dbtest::open_test_db().await;
    let store = Store::new(db.db().clone());

    assert!(store.all().await.unwrap().is_empty(), "new store");

    store
        .apply(
            &[
                ("MOSS_TRANSCODE_MAX_STREAMS".to_string(), "3".to_string()),
                ("MOSS_LOG_LEVEL".to_string(), "debug".to_string()),
            ]
            .into_iter()
            .collect(),
            &[],
        )
        .await
        .unwrap();
    let all = store.all().await.unwrap();
    assert_eq!(all["MOSS_TRANSCODE_MAX_STREAMS"], "3");
    assert_eq!(all["MOSS_LOG_LEVEL"], "debug");

    // Upsert overwrites, and a removal in the same call lands too.
    store
        .apply(
            &[("MOSS_TRANSCODE_MAX_STREAMS".to_string(), "5".to_string())]
                .into_iter()
                .collect(),
            &["MOSS_LOG_LEVEL".to_string()],
        )
        .await
        .unwrap();
    let all = store.all().await.unwrap();
    assert_eq!(all["MOSS_TRANSCODE_MAX_STREAMS"], "5");
    assert!(
        !all.contains_key("MOSS_LOG_LEVEL"),
        "log level still stored"
    );
}

// --- the service ------------------------------------------------------

#[tokio::test]
async fn patch_applies_every_writable_key() {
    let store = Arc::new(FakeStore::new(None));
    let applier = Arc::new(FakeApplier::default());
    let svc = service(
        test_config(),
        store,
        Arc::clone(&applier),
        Options::default(),
    );

    let resolved = svc
        .patch(patch(&[
            ("MOSS_LOG_LEVEL", json!("debug")),
            ("MOSS_TRANSCODE_MAX_STREAMS", json!(4)),
            ("MOSS_TRANSCODE_MAX_CONCURRENT", json!(5)),
            ("MOSS_PLAYBACK_LINK_TTL", json!("30m")),
        ]))
        .await
        .unwrap();

    assert_eq!(applier.log_level(), Some(Level::Debug));
    assert_eq!(applier.max_streams(), Some(4));
    assert_eq!(*applier.max_concurrent.lock().unwrap(), Some(5));
    assert_eq!(*applier.ttl.lock().unwrap(), Some(30 * MINUTE));
    assert_eq!(applier.applied().len(), 4, "want all four keys");

    let ttl = resolved_value(&resolved, "MOSS_PLAYBACK_LINK_TTL");
    assert_eq!(ttl.source, Source::Stored);
    assert_eq!(ttl.value.text(), "30m0s");
}

#[tokio::test]
async fn patch_null_resets_to_env_or_default() {
    let store = Arc::new(FakeStore::new(Some(
        [("MOSS_LOG_LEVEL".to_string(), "debug".to_string())]
            .into_iter()
            .collect(),
    )));
    let applier = Arc::new(FakeApplier::default());
    let svc = service(
        test_config(),
        Arc::clone(&store),
        Arc::clone(&applier),
        Options::default(),
    );

    let resolved = svc
        .patch(patch(&[("MOSS_LOG_LEVEL", Value::Null)]))
        .await
        .unwrap();
    assert!(!store.values().contains_key("MOSS_LOG_LEVEL"));
    assert_eq!(applier.log_level(), Some(Level::Info));
    let level = resolved_value(&resolved, "MOSS_LOG_LEVEL");
    assert_eq!(level.source, Source::Default);
    assert_eq!(level.value.text(), "info");
}

#[tokio::test]
async fn patch_rejects_unknown_and_read_only_keys() {
    for key in ["MOSS_BOGUS", "MOSS_FFMPEG_PATH", "MOSS_SIGNING_KEY"] {
        let store = Arc::new(FakeStore::new(None));
        let applier = Arc::new(FakeApplier::default());
        let svc = service(
            test_config(),
            Arc::clone(&store),
            Arc::clone(&applier),
            Options::default(),
        );
        let error = want_api_error(
            svc.patch(patch(&[(key, json!("x"))])).await.unwrap_err(),
            StatusCode::BAD_REQUEST,
            "invalid_setting",
        );
        assert_eq!(details(&error)["key"], json!(key), "details = {error:?}");
        assert_eq!(store.applied(), 0, "a rejected patch changed something");
        assert!(applier.applied().is_empty());
    }
}

#[tokio::test]
async fn patch_rejects_bad_values() {
    let cases: &[(&str, &str, Value)] = &[
        (
            "streams string",
            "MOSS_TRANSCODE_MAX_STREAMS",
            json!("three"),
        ),
        ("log level", "MOSS_LOG_LEVEL", json!("verbose")),
        ("duration", "MOSS_PLAYBACK_LINK_TTL", json!("long")),
        ("streams negative", "MOSS_TRANSCODE_MAX_STREAMS", json!(-1)),
        ("streams float", "MOSS_TRANSCODE_MAX_STREAMS", json!(1.5)),
        ("streams exponent", "MOSS_TRANSCODE_MAX_STREAMS", json!(1e2)),
    ];
    for (name, key, value) in cases {
        let store = Arc::new(FakeStore::new(None));
        let svc = Arc::new(Service::new(
            test_config(),
            Arc::clone(&store) as Arc<dyn Stored>,
            None,
            Options::default(),
        ));
        let error = want_api_error(
            svc.patch(patch(&[(key, value.clone())])).await.unwrap_err(),
            StatusCode::BAD_REQUEST,
            "invalid_value",
        );
        let details = details(&error);
        assert_eq!(details["key"], json!(key), "{name}");
        assert!(
            details["reason"].as_str().map(|r| !r.is_empty()) == Some(true),
            "{name}: details = {details:?}"
        );
        assert_eq!(store.applied(), 0, "{name}: a rejected value was stored");
    }
}

#[tokio::test]
async fn patch_is_all_or_nothing() {
    let store = Arc::new(FakeStore::new(Some(
        [("MOSS_TRANSCODE_MAX_STREAMS".to_string(), "2".to_string())]
            .into_iter()
            .collect(),
    )));
    let applier = Arc::new(FakeApplier::default());
    let svc = service(
        test_config(),
        Arc::clone(&store),
        Arc::clone(&applier),
        Options::default(),
    );

    want_api_error(
        svc.patch(patch(&[
            ("MOSS_TRANSCODE_MAX_STREAMS", json!(5)),
            ("MOSS_LOG_LEVEL", json!("verbose")),
        ]))
        .await
        .unwrap_err(),
        StatusCode::BAD_REQUEST,
        "invalid_value",
    );
    assert_eq!(store.values()["MOSS_TRANSCODE_MAX_STREAMS"], "2");
    assert!(applier.applied().is_empty());
}

#[tokio::test]
async fn patch_rejects_empty_object() {
    let svc = Arc::new(Service::new(
        test_config(),
        Arc::new(FakeStore::new(None)),
        None,
        Options::default(),
    ));
    let error = want_api_error(
        svc.patch(BTreeMap::new()).await.unwrap_err(),
        StatusCode::BAD_REQUEST,
        "invalid_setting",
    );
    assert_eq!(details(&error)["keys"], json!([]));
}

#[tokio::test]
async fn patch_applies_task_settings_live() {
    let store = Arc::new(FakeStore::new(None));
    let applier = Arc::new(FakeApplier::default());
    let svc = service(
        test_config(),
        store,
        Arc::clone(&applier),
        Options::default(),
    );

    svc.patch(patch(&[
        ("MOSS_TASK_WORKERS", json!(6)),
        ("MOSS_TASK_AGE_AFTER", json!("2h")),
        ("MOSS_JOB_KEEP", json!(10)),
        ("MOSS_JOB_MAX_AGE", json!("48h")),
        ("MOSS_JOB_LOG_MAX_AGE", json!("24h")),
        ("MOSS_TMDB_RATE", json!(20)),
        ("MOSS_TMDB_BURST", json!(25)),
        ("MOSS_TMDB_TASK_SHARE", json!(50)),
    ]))
    .await
    .unwrap();

    let want: HashMap<String, SettingValue> = [
        ("MOSS_TASK_WORKERS".to_string(), SettingValue::Integer(6)),
        (
            "MOSS_TASK_AGE_AFTER".to_string(),
            SettingValue::Text("2h0m0s".into()),
        ),
        ("MOSS_JOB_KEEP".to_string(), SettingValue::Integer(10)),
        (
            "MOSS_JOB_MAX_AGE".to_string(),
            SettingValue::Text("48h0m0s".into()),
        ),
        (
            "MOSS_JOB_LOG_MAX_AGE".to_string(),
            SettingValue::Text("24h0m0s".into()),
        ),
        ("MOSS_TMDB_RATE".to_string(), SettingValue::Integer(20)),
        ("MOSS_TMDB_BURST".to_string(), SettingValue::Integer(25)),
        (
            "MOSS_TMDB_TASK_SHARE".to_string(),
            SettingValue::Integer(50),
        ),
    ]
    .into_iter()
    .collect();
    assert_eq!(applier.tasks(), want);
}

#[tokio::test]
async fn patch_rejects_bad_task_settings() {
    let cases: &[(&str, &str, Value)] = &[
        ("share over 100", "MOSS_TMDB_TASK_SHARE", json!(101)),
        ("rate zero", "MOSS_TMDB_RATE", json!(0)),
        ("keep zero", "MOSS_JOB_KEEP", json!(0)),
        ("age word", "MOSS_JOB_MAX_AGE", json!("long")),
        ("workers minus", "MOSS_TASK_WORKERS", json!(-1)),
    ];
    for (name, key, value) in cases {
        let applier = Arc::new(FakeApplier::default());
        let svc = service(
            test_config(),
            Arc::new(FakeStore::new(None)),
            Arc::clone(&applier),
            Options::default(),
        );
        want_api_error(
            svc.patch(patch(&[(key, value.clone())])).await.unwrap_err(),
            StatusCode::BAD_REQUEST,
            "invalid_value",
        );
        assert!(
            applier.tasks().is_empty(),
            "{name}: a rejected patch applied"
        );
    }
}

#[tokio::test]
async fn hardware_settings_apply_live_together() {
    let applier = Arc::new(FakeApplier::default());
    let mut cfg = test_config();
    cfg.hw_accel_device = "/dev/dri/renderD128".into();
    cfg.hw_accel_max_sessions = 2;
    cfg.hw_accel_decode = "off".into();
    let svc = Arc::new(
        Service::new(
            cfg,
            Arc::new(FakeStore::new(None)),
            Some(Arc::clone(&applier) as Arc<dyn Applier>),
            Options::default(),
        )
        .with_env_lookup(|_| None),
    );

    svc.patch(patch(&[
        ("MOSS_HWACCEL", json!("vaapi")),
        ("MOSS_HWACCEL_PREFER", json!("speed")),
    ]))
    .await
    .unwrap();
    let got = applier.hardware();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].mode, "vaapi");
    assert_eq!(got[0].prefer, "speed");
    assert_eq!(got[0].decode, "off");
    assert_eq!(got[0].device, "/dev/dri/renderD128");
    assert_eq!(got[0].max_sessions, 2);

    let resolved = svc.get().await.unwrap();
    for r in &resolved {
        assert!(!r.restart_required, "{} reports restart_required", r.key());
    }

    svc.patch(patch(&[("MOSS_TASK_WORKERS", json!(2))]))
        .await
        .unwrap();
    assert_eq!(applier.hardware().len(), 1, "another patch set hardware");
}

// --- the work dir -----------------------------------------------------

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: std::path::PathBuf,
}

impl TempDir {
    fn new() -> TempDir {
        let base = std::env::temp_dir().join(format!(
            "moss-settings-{}-{}",
            std::process::id(),
            TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        // The form a stored work dir takes on macOS, where the temp dir sits
        // behind a symlink.
        let path = std::fs::canonicalize(&base).unwrap();
        TempDir { path }
    }

    fn path(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    fn join(&self, name: &str) -> String {
        self.path.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn write_file(path: &str) {
    std::fs::write(path, b"x").unwrap();
}

fn real_path(path: &str) -> String {
    std::fs::canonicalize(path)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

struct FakeLibraries {
    roots: Vec<String>,
}

impl LibraryRoots for FakeLibraries {
    fn root_paths(
        &self,
    ) -> crate::admin::settings::workdir::BoxFuture<'_, Result<Vec<String>, String>> {
        let roots = self.roots.clone();
        Box::pin(async move { Ok(roots) })
    }
}

/// A service whose process runs with `running` as its work dir and whose
/// libraries are `roots`.
fn work_dir_service(running: &str, roots: Vec<String>) -> (Arc<Service>, Arc<FakeStore>) {
    let mut cfg = test_config();
    cfg.transcode_work_dir = running.to_string();
    let store = Arc::new(FakeStore::new(None));
    let opts = Options {
        running_work_dir: running.to_string(),
        libraries: Some(Arc::new(FakeLibraries { roots })),
        ..Options::default()
    };
    (
        service(
            cfg,
            Arc::clone(&store),
            Arc::new(FakeApplier::default()),
            opts,
        ),
        store,
    )
}

fn new_test_handler() -> (Handler, Arc<FakeStore>, Arc<FakeApplier>) {
    let mut cfg = test_config();
    cfg.signing_key = Secret::new("secret");
    let store = Arc::new(FakeStore::new(None));
    let applier = Arc::new(FakeApplier::default());
    let svc = service(
        cfg,
        Arc::clone(&store),
        Arc::clone(&applier),
        Options::default(),
    );
    (Handler::new(svc), store, applier)
}

fn request(method: Method, uri: &str, body: Option<&str>, peer: Option<&str>) -> Request<Body> {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::from(body.unwrap_or_default().to_string()))
        .unwrap();
    if let Some(peer) = peer {
        request
            .extensions_mut()
            .insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
    }
    request
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

async fn config_items(response: axum::response::Response) -> Vec<Value> {
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    body["items"].as_array().unwrap().clone()
}

fn find_setting(items: &[Value], key: &str) -> Option<Value> {
    items.iter().find(|item| item["key"] == json!(key)).cloned()
}

#[tokio::test]
async fn work_dir_is_writable_in_list() {
    let (handler, _, _) = new_test_handler();
    let items = config_items(
        handler
            .get(request(Method::GET, "/api/v1/admin/config", None, None))
            .await,
    )
    .await;
    let item = find_setting(&items, WORK_DIR_KEY).expect("work dir missing");
    assert_eq!(item["writable"], json!(true));
}

#[tokio::test]
async fn work_dir_patch_creates_resolves_and_stores() {
    let base = TempDir::new();
    let running = base.join("running");
    let want = base.join("cache");
    let (svc, store) = work_dir_service(&running, Vec::new());

    let resolved = svc
        .patch(patch(&[(WORK_DIR_KEY, json!(want))]))
        .await
        .unwrap();

    let meta = std::fs::metadata(&want).expect("directory not created");
    use std::os::unix::fs::PermissionsExt as _;
    assert!(meta.is_dir());
    assert_eq!(meta.permissions().mode() & 0o777, 0o700, "mode");
    let got = resolved_value(&resolved, WORK_DIR_KEY);
    assert_eq!(got.source, Source::Stored);
    assert_eq!(got.value.text(), want);
    assert!(got.restart_required, "the process still uses its old dir");
    assert_eq!(store.values()[WORK_DIR_KEY], want);
}

#[tokio::test]
async fn work_dir_patch_resolves_symlinks_and_dot_dot() {
    // symlink to an existing directory
    {
        let base = TempDir::new();
        let target = base.join("real");
        std::fs::create_dir(&target).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let (svc, _) = work_dir_service(&base.join("running"), Vec::new());
        let resolved = svc
            .patch(patch(&[(WORK_DIR_KEY, json!(link))]))
            .await
            .unwrap();
        assert_eq!(
            resolved_value(&resolved, WORK_DIR_KEY).value.text(),
            real_path(&target)
        );
    }
    // dot-dot through a symlink
    {
        let base = TempDir::new();
        let target = format!("{}/inner", base.join("real"));
        std::fs::create_dir_all(&target).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let input = format!("{link}/../cache");
        let want = std::path::Path::new(&base.join("real"))
            .join("cache")
            .to_string_lossy()
            .into_owned();
        let (svc, _) = work_dir_service(&base.join("running"), Vec::new());
        let resolved = svc
            .patch(patch(&[(WORK_DIR_KEY, json!(input))]))
            .await
            .unwrap();
        assert_eq!(resolved_value(&resolved, WORK_DIR_KEY).value.text(), want);
    }
    // dot-dot in a missing path
    {
        let base = TempDir::new();
        std::fs::create_dir(base.join("real")).unwrap();
        let input = format!("{}/real/../cache", base.path());
        let want = base.join("cache");
        let (svc, _) = work_dir_service(&base.join("running"), Vec::new());
        let resolved = svc
            .patch(patch(&[(WORK_DIR_KEY, json!(input))]))
            .await
            .unwrap();
        assert_eq!(resolved_value(&resolved, WORK_DIR_KEY).value.text(), want);
    }
}

#[tokio::test]
async fn work_dir_patch_rejects_bad_paths() {
    // (name, setup returns (path, roots), reason substring)
    type Setup = fn(&TempDir) -> (String, Vec<String>);
    let relative: Setup = |_base| ("transcode".to_string(), Vec::new());
    let empty: Setup = |_base| (String::new(), Vec::new());
    let parent_is_file: Setup = |base| {
        let file = base.join("file");
        write_file(&file);
        (format!("{file}/cache"), Vec::new())
    };
    let existing_file: Setup = |base| {
        let file = base.join("file");
        write_file(&file);
        (file, Vec::new())
    };
    let non_empty: Setup = |base| {
        let dir = base.join("full");
        std::fs::create_dir(&dir).unwrap();
        write_file(&format!("{dir}/keep.ts"));
        (dir, Vec::new())
    };
    let inside_library: Setup = |base| {
        let library = base.join("library");
        (format!("{library}/cache"), vec![library])
    };
    let library_itself: Setup = |base| {
        let library = base.join("library");
        (library.clone(), vec![library])
    };
    let inside_via_symlink: Setup = |base| {
        let library = base.join("library");
        std::fs::create_dir(&library).unwrap();
        let alias = base.join("alias");
        std::os::unix::fs::symlink(&library, &alias).unwrap();
        (format!("{alias}/cache"), vec![library])
    };
    let contains_library: Setup = |base| (base.path(), vec![base.join("library")]);
    let differing_spelling: Setup = |base| {
        let library = base.join("library");
        (
            format!("{}/library/../library/cache", base.path()),
            vec![format!("{library}/")],
        )
    };

    let cases: &[(&str, Setup, &str)] = &[
        ("relative path", relative, "absolute path"),
        ("empty path", empty, "absolute path"),
        (
            "parent is a file",
            parent_is_file,
            "cannot resolve the path",
        ),
        ("existing file", existing_file, "not a directory"),
        ("non-empty directory", non_empty, "not empty"),
        (
            "inside a library root",
            inside_library,
            "inside a library root",
        ),
        (
            "the library root itself",
            library_itself,
            "inside a library root",
        ),
        (
            "inside a library root reached through a symlink",
            inside_via_symlink,
            "inside a library root",
        ),
        (
            "contains a library root",
            contains_library,
            "contain a library root",
        ),
        (
            "library root whose spelling differs",
            differing_spelling,
            "inside a library root",
        ),
    ];
    for (name, setup, reason) in cases {
        let base = TempDir::new();
        let (path, roots) = setup(&base);
        let (svc, store) = work_dir_service(&base.join("running"), roots);
        let error = want_api_error(
            svc.patch(patch(&[(WORK_DIR_KEY, json!(path))]))
                .await
                .unwrap_err(),
            StatusCode::BAD_REQUEST,
            "invalid_value",
        );
        let details = details(&error);
        assert!(
            details["reason"]
                .as_str()
                .unwrap_or_default()
                .contains(reason),
            "{name}: reason = {:?}",
            details["reason"]
        );
        assert!(error.message.contains(WORK_DIR_KEY), "{name}");
        assert!(
            !store.values().contains_key(WORK_DIR_KEY),
            "{name}: a rejected path was stored"
        );
    }

    // Permission-based cases: a read-only directory can be written by root, so
    // they are skipped there, as Go's `os.Geteuid() == 0` skips them.
    for (name, nested) in [
        ("missing under a read-only directory", true),
        ("unwritable directory", false),
    ] {
        let base = TempDir::new();
        let locked = base.join("locked");
        std::fs::create_dir(&locked).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
        if std::fs::write(format!("{locked}/probe"), b"x").is_ok() {
            let _ = std::fs::remove_file(format!("{locked}/probe"));
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
            eprintln!("skip {name}: root ignores directory permissions");
            continue;
        }
        let path = if nested {
            format!("{locked}/cache")
        } else {
            locked.clone()
        };
        let (svc, _) = work_dir_service(&base.join("running"), Vec::new());
        let error = want_api_error(
            svc.patch(patch(&[(WORK_DIR_KEY, json!(path))]))
                .await
                .unwrap_err(),
            StatusCode::BAD_REQUEST,
            "invalid_value",
        );
        let want = if nested {
            "cannot create the directory"
        } else {
            "not writable"
        };
        assert!(
            details(&error)["reason"]
                .as_str()
                .unwrap_or_default()
                .contains(want),
            "{name}: reason = {:?}",
            details(&error)["reason"]
        );
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}

#[tokio::test]
async fn work_dir_rejected_creation_leaves_no_directory() {
    let base = TempDir::new();
    let library = base.join("library");
    let (svc, _) = work_dir_service(&base.join("running"), vec![library.clone()]);

    // The library check runs before anything is created.
    want_api_error(
        svc.patch(patch(&[(WORK_DIR_KEY, json!(format!("{library}/a/b")))]))
            .await
            .unwrap_err(),
        StatusCode::BAD_REQUEST,
        "invalid_value",
    );
    assert!(
        std::fs::metadata(format!("{library}/a")).is_err(),
        "a rejected path created directories"
    );
}

#[tokio::test]
async fn work_dir_restart_required_follows_running_dir() {
    let base = TempDir::new();
    let running = base.join("running");
    std::fs::create_dir(&running).unwrap();
    let (svc, _) = work_dir_service(&running, Vec::new());

    // The running dir is non-empty after a real run, yet naming it again is
    // accepted and needs no restart.
    write_file(&format!("{running}/seg-1.ts"));
    let resolved = svc
        .patch(patch(&[(WORK_DIR_KEY, json!(running))]))
        .await
        .unwrap();
    let got = resolved_value(&resolved, WORK_DIR_KEY);
    assert!(!got.restart_required);
    assert_eq!(got.source, Source::Stored);

    let other = base.join("other");
    let resolved = svc
        .patch(patch(&[(WORK_DIR_KEY, json!(other))]))
        .await
        .unwrap();
    assert!(resolved_value(&resolved, WORK_DIR_KEY).restart_required);
}

#[tokio::test]
async fn work_dir_reset_falls_back_to_env_then_default() {
    let base = TempDir::new();

    // default
    {
        let running = base.join("running");
        let (svc, _) = work_dir_service(&running, Vec::new());
        svc.patch(patch(&[(WORK_DIR_KEY, json!(base.join("x")))]))
            .await
            .unwrap();
        let resolved = svc
            .patch(patch(&[(WORK_DIR_KEY, Value::Null)]))
            .await
            .unwrap();
        let got = resolved_value(&resolved, WORK_DIR_KEY);
        assert_eq!(got.source, Source::Default);
        assert_eq!(got.value.text(), running);
        assert!(!got.restart_required);
    }

    // env: the process was started with the env value, so it is the config.
    {
        let running = "/env/moss-transcode".to_string();
        let mut cfg = test_config();
        cfg.transcode_work_dir = running.clone();
        let svc = Arc::new(
            Service::new(
                cfg,
                Arc::new(FakeStore::new(None)),
                None,
                Options {
                    running_work_dir: running.clone(),
                    ..Options::default()
                },
            )
            .with_env_lookup(move |key| {
                if key == WORK_DIR_KEY {
                    Some("/env/moss-transcode".to_string())
                } else {
                    None
                }
            }),
        );
        svc.patch(patch(&[(WORK_DIR_KEY, json!(base.join("x")))]))
            .await
            .unwrap();
        let resolved = svc
            .patch(patch(&[(WORK_DIR_KEY, Value::Null)]))
            .await
            .unwrap();
        let got = resolved_value(&resolved, WORK_DIR_KEY);
        assert_eq!(got.source, Source::Env);
        assert_eq!(got.value.text(), "/env/moss-transcode");
    }
}

#[tokio::test]
async fn work_dir_relative_default_is_not_a_restart() {
    // The default is <data dir>/transcode, which is relative when the data dir
    // is. The running dir and the same value must still compare equal.
    let cwd = std::env::current_dir().unwrap();
    let running = "data/transcode".to_string();
    let stored = cwd.join(&running).to_string_lossy().into_owned();
    let mut cfg = test_config();
    cfg.transcode_work_dir = running.clone();
    let store = Arc::new(FakeStore::new(Some(
        [(WORK_DIR_KEY.to_string(), stored)].into_iter().collect(),
    )));
    let svc = service(
        cfg,
        store,
        Arc::new(FakeApplier::default()),
        Options {
            running_work_dir: running,
            ..Options::default()
        },
    );
    let resolved = svc.get().await.unwrap();
    assert!(!resolved_value(&resolved, WORK_DIR_KEY).restart_required);
}

#[tokio::test]
async fn work_dir_source_without_stored_value() {
    let base = TempDir::new();
    let running = format!("{}/transcode", base.path());
    let (svc, _) = work_dir_service(&running, Vec::new());
    let resolved = svc.get().await.unwrap();
    let got = resolved_value(&resolved, WORK_DIR_KEY);
    assert_eq!(got.source, Source::Default);
    assert_eq!(got.value.text(), running);
    assert!(!got.restart_required);
}

#[test]
fn check_stored_work_dir() {
    // accepted: an empty directory
    {
        let base = TempDir::new();
        let dir = base.join("empty");
        std::fs::create_dir(&dir).unwrap();
        assert!(super::workdir::check_stored_work_dir(&dir, &[]).is_ok());
    }
    // accepted: a missing directory
    {
        let base = TempDir::new();
        let dir = format!("{}/segments", base.join("new"));
        assert!(super::workdir::check_stored_work_dir(&dir, &[]).is_ok());
    }
    // refused: a relative path
    assert!(super::workdir::check_stored_work_dir("transcode", &[])
        .unwrap_err()
        .contains("absolute path"));
    // refused: a file
    {
        let base = TempDir::new();
        let file = base.join("file");
        write_file(&file);
        assert!(super::workdir::check_stored_work_dir(&file, &[])
            .unwrap_err()
            .contains("is not a directory"));
    }
    // refused: a non-empty directory vod did not create
    {
        let base = TempDir::new();
        let dir = base.join("other");
        std::fs::create_dir(&dir).unwrap();
        write_file(&format!("{dir}/notes.txt"));
        assert!(super::workdir::check_stored_work_dir(&dir, &[])
            .unwrap_err()
            .contains("not empty"));
    }
    // accepted: a non-empty directory carrying the vod marker
    {
        let base = TempDir::new();
        let dir = base.join("used");
        std::fs::create_dir(&dir).unwrap();
        write_file(&format!("{dir}/.vod-transcode"));
        write_file(&format!("{dir}/segment"));
        assert!(super::workdir::check_stored_work_dir(&dir, &[]).is_ok());
    }
    // refused: inside a library root
    {
        let base = TempDir::new();
        let root = base.join("films");
        assert!(
            super::workdir::check_stored_work_dir(&format!("{root}/cache"), &[root])
                .unwrap_err()
                .contains("inside a library root")
        );
    }
    // refused: containing a library root
    {
        let base = TempDir::new();
        assert!(
            super::workdir::check_stored_work_dir(&base.path(), &[base.join("films")])
                .unwrap_err()
                .contains("contain a library root")
        );
    }
}

#[test]
fn check_stored_work_dir_leaves_nothing_behind() {
    let base = TempDir::new();
    let dir = format!("{}/segments", base.join("new"));
    super::workdir::check_stored_work_dir(&dir, &[]).unwrap();
    assert!(
        std::fs::metadata(base.join("new")).is_err(),
        "check left a directory behind"
    );
}

// --- HTTP -------------------------------------------------------------

#[tokio::test]
async fn get_config_lists_every_setting() {
    let (handler, _, _) = new_test_handler();
    let items = config_items(
        handler
            .get(request(Method::GET, "/api/v1/admin/config", None, None))
            .await,
    )
    .await;
    assert_eq!(items.len(), 50, "got {} settings", items.len());
    for key in [
        "MOSS_TASK_WORKERS",
        "MOSS_TASK_DISK_SLOTS",
        "MOSS_TASK_CPU_SLOTS",
        "MOSS_TASK_TMDB_SLOTS",
        "MOSS_TASK_AGE_AFTER",
        "MOSS_JOB_KEEP",
        "MOSS_JOB_MAX_AGE",
        "MOSS_JOB_LOG_MAX_AGE",
        "MOSS_TMDB_RATE",
        "MOSS_TMDB_BURST",
        "MOSS_TMDB_TASK_SHARE",
    ] {
        let item = find_setting(&items, key).unwrap_or_else(|| panic!("{key} missing"));
        assert_eq!(item["writable"], json!(true), "{key}");
        assert_eq!(item["restart_required"], json!(false), "{key}");
        assert!(
            item["page"] == json!("jobs") || item["page"] == json!("metadata"),
            "{key}"
        );
    }

    let max_streams = find_setting(&items, "MOSS_TRANSCODE_MAX_STREAMS").unwrap();
    assert_eq!(max_streams["value"], json!(0));
    assert_eq!(max_streams["source"], json!("default"));
    assert_eq!(max_streams["writable"], json!(true));
    assert_eq!(max_streams["restart_required"], json!(false));
    assert_eq!(max_streams["minimum"], json!(0));
    assert_eq!(max_streams["type"], json!("integer"));

    let log_level = find_setting(&items, "MOSS_LOG_LEVEL").unwrap();
    assert_eq!(log_level["options"].as_array().unwrap().len(), 4);

    // An empty path is a real value, not an omitted one.
    let ffmpeg = find_setting(&items, "MOSS_FFMPEG_PATH").unwrap();
    assert_eq!(ffmpeg["value"], json!(""), "ffmpeg path");

    // A secret reports only whether it is set.
    let signing = find_setting(&items, "MOSS_SIGNING_KEY").unwrap();
    assert!(signing.get("value").is_none(), "secret carries a value");
    assert_eq!(signing["set"], json!(true));
    assert_eq!(signing["writable"], json!(false));
    assert!(signing.get("minimum").is_none(), "secret carries a minimum");

    let tmdb = find_setting(&items, "MOSS_TMDB_API_KEY").unwrap();
    assert!(tmdb.get("value").is_none());
    assert_eq!(tmdb["set"], json!(false));

    // The wire types re the registry's declarations.
    let ttl = find_setting(&items, "MOSS_PLAYBACK_LINK_TTL").unwrap();
    assert_eq!(ttl["type"], json!("duration"));
    let play = find_setting(&items, "MOSS_SUBTITLE_DEFAULT_MODE").unwrap();
    assert_eq!(play["type"], json!("enum"));
    let workers = find_setting(&items, "MOSS_TASK_WORKERS").unwrap();
    assert_eq!(workers["default"], json!(0));
    assert_eq!(workers["type"], json!("integer"));
}

#[tokio::test]
async fn patch_config_from_non_loopback_is_forbidden() {
    let (handler, store, applier) = new_test_handler();
    let response = handler
        .patch(request(
            Method::PATCH,
            "/api/v1/admin/config",
            Some(r#"{"MOSS_TRANSCODE_MAX_STREAMS":3}"#),
            Some("203.0.113.9:1234"),
        ))
        .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = body_json(response).await;
    assert_eq!(body["error"]["code"], json!("loopback_only"));
    assert_eq!(store.applied(), 0);
    assert!(applier.applied().is_empty());
}

#[tokio::test]
async fn get_config_from_non_loopback_is_open() {
    let (handler, _, _) = new_test_handler();
    let response = handler
        .get(request(
            Method::GET,
            "/api/v1/admin/config",
            None,
            Some("203.0.113.9:1234"),
        ))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn patch_config_from_loopback_applies() {
    let (handler, store, applier) = new_test_handler();
    let response = handler
        .patch(request(
            Method::PATCH,
            "/api/v1/admin/config",
            Some(r#"{"MOSS_TRANSCODE_MAX_STREAMS":4,"MOSS_LOG_LEVEL":null}"#),
            Some("127.0.0.1:5555"),
        ))
        .await;
    let items = config_items(response).await;
    let got = find_setting(&items, "MOSS_TRANSCODE_MAX_STREAMS").unwrap();
    assert_eq!(got["value"], json!(4));
    assert_eq!(got["source"], json!("stored"));
    assert_eq!(store.values()["MOSS_TRANSCODE_MAX_STREAMS"], "4");
    assert_eq!(applier.max_streams(), Some(4));
}

#[tokio::test]
async fn patch_config_rejects_invalid_json() {
    let (handler, _, _) = new_test_handler();
    let response = handler
        .patch(request(
            Method::PATCH,
            "/api/v1/admin/config",
            Some(r#"{"MOSS_TRANSCODE_MAX_STREAMS":"#),
            Some("127.0.0.1:5555"),
        ))
        .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn list_reports_a_store_failure_as_internal() {
    let store = Arc::new(FakeStore::new(None));
    store.fail_all();
    let svc = Arc::new(Service::new(
        test_config(),
        Arc::clone(&store) as Arc<dyn Stored>,
        None,
        Options::default(),
    ));
    let handler = Handler::new(svc);
    let response = handler
        .get(request(Method::GET, "/api/v1/admin/config", None, None))
        .await;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
}
