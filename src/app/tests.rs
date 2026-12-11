//! The Go tests of `internal/app`, ported. The contract tests that need the
//! real vod engine are in `contract_tests.rs` and skip without
//! `KOWNIP_TEST_CORPUS`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::value::RawValue;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use moss_admin::settings::store::Store as SettingsStore;
use moss_config::Config;
use moss_jobs::tasks::{JobState, LaneSizes, NewJob, NewTask, Priority, PrunePolicy};
use moss_mock::vod as stub;
use moss_platform::config;
use moss_platform::logging::Memory;
use moss_platform::secrets::Secret;

use super::*;

/// Collects the app's log lines so a test can read them, as Go's
/// `syncBuffer` did.
#[derive(Default)]
pub struct TestLog(Mutex<String>);

impl TestLog {
    /// Everything logged so far.
    pub fn captured(&self) -> String {
        self.0.lock().expect("log lock").clone()
    }
}

impl Log for TestLog {
    fn info(&self, message: &str, fields: &[(&str, String)]) {
        let mut out = self.0.lock().expect("log lock");
        out.push_str(&line(message, fields));
        out.push('\n');
    }
    fn warn(&self, message: &str, fields: &[(&str, String)]) {
        self.info(message, fields);
    }
    fn error(&self, message: &str, fields: &[(&str, String)]) {
        self.info(message, fields);
    }
}

/// A valid configuration over `dir`, as the Go tests built one by hand: no
/// ffmpeg, so transcoding stays off.
pub fn test_config(dir: &std::path::Path) -> Config {
    Config {
        http_addr: "127.0.0.1:8080".to_string(),
        data_dir: dir.to_string_lossy().into_owned(),
        db_driver: "sqlite".to_string(),
        db_dsn: dir.join("moss.db").to_string_lossy().into_owned(),
        log_level: "info".to_string(),
        session_idle: moss_config::DEFAULT_SESSION_IDLE,
        session_drop: moss_config::DEFAULT_SESSION_DROP,
        auth_session_ttl: config::DEFAULT_AUTH_SESSION_TTL,
        auth_session_max_age: config::DEFAULT_AUTH_SESSION_MAX_AGE,
        playback_link_ttl: moss_config::DEFAULT_PLAYBACK_LINK_TTL,
        library_scan_schedule: "manual".to_string(),
        metadata_language: "en-US".to_string(),
        metadata_country: "US".to_string(),
        search_alias_languages: "en".to_string(),
        search_alias_countries: "US".to_string(),
        acquisition_enabled: Some(true),
        ..Config::default()
    }
}

/// The fake engine: it probes every id successfully, as Go's `fakeEngine`
/// did, and answers the rest from the stub.
pub fn fake_engine() -> Arc<dyn moss_vodengine::Engine> {
    Arc::new(ProbeAnything::new(|id| moss_vodengine::MediaInfo {
        id: moss_vodengine::Id::new(id),
        container: "matroska".to_string(),
        duration_ms: 60_000,
        ..moss_vodengine::MediaInfo::default()
    }))
}

/// Probes any id; the scan needs no fixture to finish. The stub serves the
/// manifests of what was probed.
pub struct ProbeAnything {
    stub: stub::Engine,
    info: fn(&str) -> moss_vodengine::MediaInfo,
    /// A probe waits while a test holds this, and then fails when it is true.
    pub broken: tokio::sync::Mutex<bool>,
    /// What [`moss_vodengine::Engine::capabilities`] says about transcoding.
    pub transcode: Option<moss_vodengine::TranscodeCapabilities>,
}

impl ProbeAnything {
    /// An engine that finds `info(id)` in every file.
    pub fn new(info: fn(&str) -> moss_vodengine::MediaInfo) -> ProbeAnything {
        ProbeAnything {
            stub: stub::new(BTreeMap::new()).build(),
            info,
            broken: tokio::sync::Mutex::new(false),
            transcode: None,
        }
    }
}

#[async_trait::async_trait]
impl moss_vodengine::Engine for ProbeAnything {
    async fn serve(&self, request: moss_vodengine::VodRequest) -> moss_vodengine::VodResponse {
        self.stub.serve(request).await
    }

    async fn probe(
        &self,
        id: &str,
        _cancel: &CancellationToken,
    ) -> moss_vodengine::Result<moss_vodengine::MediaInfo> {
        if *self.broken.lock().await {
            return Err(moss_vodengine::Error::new("the file is broken"));
        }
        let info = (self.info)(id);
        self.stub.add(id, info.clone());
        Ok(info)
    }

    async fn capabilities(&self) -> moss_vodengine::Capabilities {
        moss_vodengine::Capabilities {
            transcode: self.transcode.clone(),
            ..self.stub.capabilities().await
        }
    }

    async fn can_serve(
        &self,
        info: &moss_vodengine::MediaInfo,
        target: &moss_vodengine::Target,
    ) -> moss_vodengine::Result<moss_vodengine::Verdict> {
        self.stub.can_serve(info, target).await
    }

    async fn location(
        &self,
        id: &str,
        target: &moss_vodengine::Target,
    ) -> moss_vodengine::Result<String> {
        self.stub.location(id, target).await
    }

    async fn with_engine(
        &self,
        task: moss_vodengine::EngineTask,
    ) -> moss_vodengine::Result<moss_vodengine::TaskOutput> {
        // Everything but the probe is the stub's, and the stub answers inline.
        self.stub.with_engine(task).await
    }

    async fn invalidate(&self, id: &str) {
        self.stub.invalidate(id).await
    }

    async fn set_hardware(
        &self,
        settings: &moss_vodengine::HWSettings,
    ) -> moss_vodengine::Result<()> {
        self.stub.set_hardware(settings).await
    }

    async fn close(&self) -> moss_vodengine::Result<()> {
        self.stub.close().await
    }
}

/// A running app and what its tests read from it.
pub struct Env {
    /// Keeps the temp directory (and so the database) alive with the app.
    _base: tempfile::TempDir,
    pub app: Arc<App>,
    /// The library directory.
    pub root: std::path::PathBuf,
}

impl Env {
    /// Adds a file under the library root and creates a movies library over
    /// it, as the Go `env.addMovieFile` did.
    pub async fn add_movie_file(&self, rel: &str) -> moss_catalog::Library {
        let path = self.root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, b"video").expect("write");
        let mut library = moss_catalog::Library {
            name: "Films".to_string(),
            kind: moss_catalog::KIND_MOVIES.to_string(),
            root_path: self.root.to_string_lossy().into_owned(),
            ..moss_catalog::Library::default()
        };
        self.app
            .store
            .create_library(&mut library)
            .await
            .expect("create library");
        library
    }

    /// Applies settings the way `PATCH /api/v1/admin/config` does.
    pub async fn patch(&self, settings: Value) {
        let mut patch: BTreeMap<String, Box<RawValue>> = BTreeMap::new();
        for (key, value) in settings.as_object().expect("object").iter() {
            patch.insert(
                key.clone(),
                RawValue::from_string(value.to_string()).expect("raw value"),
            );
        }
        self.app
            .settings
            .patch(patch)
            .await
            .unwrap_or_else(|e| panic!("patch: {e}"));
    }

    fn lane_capacity(&self, name: &str) -> i64 {
        for lane in self.app.tasks.lanes() {
            if lane.name == name {
                return lane.capacity;
            }
        }
        -1
    }
}

/// Builds an app over a temp directory with the fake engine, as Go's
/// `newEnv` did.
pub async fn new_env(key: Secret) -> Env {
    new_env_with(key, |_cfg| {}).await
}

/// [`new_env`] with a hook to change the configuration first.
pub async fn new_env_with(key: Secret, mutate: impl FnOnce(&mut Config)) -> Env {
    let base = tempfile::tempdir().expect("temp dir");
    let data_dir = base.path().join("data");
    let root = base.path().join("library");
    std::fs::create_dir_all(&root).expect("library dir");
    let mut cfg = test_config(&data_dir);
    cfg.tmdb_api_key = key;
    mutate(&mut cfg);
    let logs = Arc::new(TestLog::default());
    let engine = fake_engine();
    let app = App::new(
        cfg,
        Deps {
            engine: Some(Arc::clone(&engine)),
            log: Some(Arc::clone(&logs) as Arc<dyn Log>),
            ..Deps::default()
        },
    )
    .await
    .unwrap_or_else(|e| panic!("app: {e}"));
    let _ = &logs;
    Env {
        _base: base,
        app,
        root,
    }
}

// --- New and Close -----------------------------------------------------

/// `TestNewRejectsBadInput`.
#[tokio::test]
async fn new_rejects_bad_input() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut cfg = test_config(dir.path());
    cfg.log_level = String::new();
    let error = App::new(
        cfg,
        Deps {
            engine: Some(fake_engine()),
            ..Deps::default()
        },
    )
    .await
    .err()
    .expect("New succeeded");
    assert!(
        error.to_string().contains("KOWNIP_SERVER_LOG_LEVEL"),
        "err = {error}, want one mentioning KOWNIP_SERVER_LOG_LEVEL"
    );
}

/// `TestNewCreatesTheDataDirectory`.
#[tokio::test]
async fn new_creates_the_data_directory() {
    let base = tempfile::tempdir().expect("temp dir");
    let dir = base.path().join("nested").join("data");
    let mut cfg = test_config(&dir);
    cfg.db_dsn = dir.join("moss.db").to_string_lossy().into_owned();
    let app = App::new(
        cfg,
        Deps {
            engine: Some(fake_engine()),
            ..Deps::default()
        },
    )
    .await
    .expect("new");
    assert!(
        dir.join("moss.db").exists(),
        "the database file was not created in the data dir"
    );
    let libraries = app.store.list_libraries().await.expect("fresh database");
    assert_eq!(libraries.len(), 0, "migrations not applied?");
    app.close().await.expect("close");
}

/// `TestCloseClosesTheDatabase`.
#[tokio::test]
async fn close_closes_the_database() {
    let env = new_env(Secret::default()).await;
    env.app.close().await.expect("close");
    let mut library = moss_catalog::Library {
        name: "L".to_string(),
        kind: moss_catalog::KIND_MOVIES.to_string(),
        root_path: env.root.to_string_lossy().into_owned(),
        ..moss_catalog::Library::default()
    };
    assert!(
        env.app.store.create_library(&mut library).await.is_err(),
        "the database still accepts writes after close"
    );
}

/// `TestActivityIsWiredAndClosed`. The recorder exists even with an injected
/// engine, and events fired after Close are dropped safely.
#[tokio::test]
async fn activity_is_wired_and_closed() {
    let env = new_env(Secret::default()).await;
    env.app
        .activity
        .hooks()
        .request(moss_vodengine::RequestEvent {
            id: moss_vodengine::Id::new("file-1"),
            kind: "segment".to_string(),
            status: 200,
            ..moss_vodengine::RequestEvent::default()
        });
    env.app.close().await.expect("close");
    env.app.activity.hooks().load(moss_vodengine::LoadEvent {
        id: moss_vodengine::Id::new("file-1"),
        source: "parse".to_string(),
        ..moss_vodengine::LoadEvent::default()
    });
    env.app.activity.close().await;
}

// --- library delete ----------------------------------------------------

/// A task kind nothing runs, so a job holding one stays active.
fn hold_task() -> NewTask {
    NewTask {
        kind: "test.hold".to_string(),
        key: "x".to_string(),
        payload: Some(json!({})),
        ..NewTask::default()
    }
}

/// `TestBusyReadsTheScheduler`.
#[tokio::test]
async fn busy_reads_the_scheduler() {
    let env = new_env(Secret::default()).await;
    let library = env.add_movie_file("Dune (2021).mkv").await;
    let store = env.app.tasks.store();

    assert!(!env.app.busy(&library.id).await, "no jobs, yet busy");
    for kind in [moss_scan::JOB_KIND, moss_metadata::JOB_KIND] {
        let (job, _, _) = store
            .insert_job(
                &NewJob {
                    kind: kind.to_string(),
                    key: library.id.clone(),
                    priority: Priority::Normal,
                    ..NewJob::default()
                },
                &[hold_task()],
            )
            .await
            .expect("insert job");
        assert!(
            env.app.busy(&library.id).await,
            "an active {kind} job does not make the library busy"
        );
        env.app.tasks.pause_job(&job.id).await.expect("pause");
        assert!(
            env.app.busy(&library.id).await,
            "a paused {kind} job does not make the library busy"
        );
        env.app.tasks.cancel_job(&job.id).await.expect("cancel");
        assert!(
            !env.app.busy(&library.id).await,
            "a canceled {kind} job still makes the library busy"
        );
    }
    assert!(
        !env.app.busy("another-library").await,
        "jobs of one library make another busy"
    );
}

/// `TestLibraryDeleteRefusedWhileScanActive`. `App` is the handler's Busy.
#[tokio::test]
async fn library_delete_refused_while_scan_active() {
    use moss_platform::api::Mux;

    let env = new_env(Secret::default()).await;
    let library = env.add_movie_file("Dune (2021).mkv").await;
    let mut mux = Mux::new();
    moss_catalog::routes_with(
        &mut mux,
        Arc::clone(&env.app.store),
        None,
        &env.app.config.data_dir,
        moss_catalog::RouteOptions {
            still_fetcher: None,
            busy: Some(Arc::clone(&env.app) as Arc<dyn moss_catalog::libraries::Busy>),
            invalidator: Some(
                Arc::new(IgnoreInvalidations) as Arc<dyn moss_catalog::libraries::Invalidator>
            ),
            default_scan_schedule: None,
            lounges: None,
        },
    );

    let (job, _, _) = env
        .app
        .tasks
        .store()
        .insert_job(
            &NewJob {
                kind: moss_scan::JOB_KIND.to_string(),
                key: library.id.clone(),
                priority: Priority::Requested,
                ..NewJob::default()
            },
            &[hold_task()],
        )
        .await
        .expect("insert job");

    let response = call(mux.clone(), &format!("/api/v1/libraries/{}", library.id)).await;
    assert_eq!(response.0, 409, "delete during a scan");
    assert_eq!(response.2, "library_busy");
    assert!(
        env.app.store.get_library(&library.id).await.is_ok(),
        "library deleted while busy"
    );

    env.app.tasks.cancel_job(&job.id).await.expect("cancel");
    let response = call(mux.clone(), &format!("/api/v1/libraries/{}", library.id)).await;
    assert_eq!(response.0, 204, "delete after the scan ended");
}

/// Answers one DELETE without an identity, as the Go test's httptest request
/// did.
async fn call(mux: moss_platform::api::Mux, path: &str) -> (u16, Vec<u8>, String) {
    let mut request = http::Request::builder()
        .method(http::Method::DELETE)
        .uri(path)
        .body(axum::body::Body::empty())
        .expect("request");
    // The handler's gate is the server's; this test mounts the catalog routes
    // directly, so it presents an administrator as the gate would have.
    moss_platform::identity::with_user(
        request.extensions_mut(),
        moss_platform::identity::User {
            id: "admin".to_string(),
            username: "admin".to_string(),
            display_name: "Admin".to_string(),
            is_admin: true,
        },
    );
    let response = mux
        .clone()
        .router()
        .oneshot(request)
        .await
        .expect("response");
    let status = response.status().as_u16();
    let body = http_body_util::BodyExt::collect(response.into_body())
        .await
        .expect("body")
        .to_bytes()
        .to_vec();
    let code = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|value| value["error"]["code"].as_str().map(str::to_string))
        .unwrap_or_default();
    (status, body, code)
}

use tower::ServiceExt as _;

/// Every engine invalidate is irrelevant to these tests.
struct IgnoreInvalidations;

impl moss_catalog::libraries::Invalidator for IgnoreInvalidations {
    fn invalidate<'a>(
        &'a self,
        _id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }
}

// --- metrics -----------------------------------------------------------

fn scrape(registry: &Arc<Registry>) -> String {
    registry.render()
}

/// `TestRecordTranscodes`.
#[test]
fn record_transcodes() {
    let registry = Arc::new(Registry::new());
    let transcode = metrics::record_transcodes(&registry);
    let on = Arc::clone(&transcode.on_transcode);
    on(&moss_vodengine::TranscodeEvent {
        kind: "start".to_string(),
        running: 2,
        ..moss_vodengine::TranscodeEvent::default()
    });
    on(&moss_vodengine::TranscodeEvent {
        kind: "reject".to_string(),
        reason: "busy".to_string(),
        running: 2,
        ..moss_vodengine::TranscodeEvent::default()
    });
    on(&moss_vodengine::TranscodeEvent {
        kind: "end".to_string(),
        running: 1,
        err: Some(moss_vodengine::Error::new("encoder failed")),
        ..moss_vodengine::TranscodeEvent::default()
    });
    on(&moss_vodengine::TranscodeEvent {
        kind: "end".to_string(),
        running: 0,
        ..moss_vodengine::TranscodeEvent::default()
    });
    (transcode.rejected)();

    let out = scrape(&registry);
    for want in [
        "kownip_transcodes_active 0\n",
        "kownip_transcode_rejections_total 2\n",
        "kownip_transcode_failures_total 1\n",
    ] {
        assert!(out.contains(want), "metrics lack {want:?}:\n{out}");
    }
}

/// `TestRecordMediaBytes`.
#[test]
fn record_media_bytes() {
    let registry = Arc::new(Registry::new());
    let media = metrics::record_media_bytes(&registry);
    media.add(1024);
    media.add(0);
    media.add(512);
    assert_eq!(media.total(), 1536);
    let out = scrape(&registry);
    assert!(
        out.contains("kownip_media_bytes_sent_total 1536\n"),
        "metrics lack the media byte total:\n{out}"
    );
}

/// `TestTranscodeRunsByEncoder`.
#[test]
fn transcode_runs_by_encoder() {
    let registry = Arc::new(Registry::new());
    let transcode = metrics::record_transcodes(&registry);
    for event in [
        moss_vodengine::TranscodeEvent {
            kind: "start".to_string(),
            encoder: "qsv".to_string(),
            ..moss_vodengine::TranscodeEvent::default()
        },
        moss_vodengine::TranscodeEvent {
            kind: "start".to_string(),
            ..moss_vodengine::TranscodeEvent::default()
        },
        moss_vodengine::TranscodeEvent {
            kind: "end".to_string(),
            encoder: "qsv".to_string(),
            ..moss_vodengine::TranscodeEvent::default()
        },
    ] {
        (transcode.on_transcode)(&event);
    }
    let out = scrape(&registry);
    for want in [
        "kownip_transcode_runs_total{encoder=\"qsv\"} 1",
        "kownip_transcode_runs_total{encoder=\"software\"} 1",
    ] {
        assert!(out.contains(want), "missing {want:?} in:\n{out}");
    }
}

/// `TestRecordTasksCountsOutcomesDurationAndQueueWait`.
#[test]
fn record_tasks_counts_outcomes_duration_and_queue_wait() {
    let registry = Arc::new(Registry::new());
    let hooks = metrics::record_tasks(&registry);
    (hooks.on_start)("probe", Duration(3 * moss_platform::timestamp::SECOND.0));
    (hooks.on_finish)(
        "probe",
        "succeeded",
        Duration(2 * moss_platform::timestamp::SECOND.0),
    );
    (hooks.on_finish)(
        "probe",
        "succeeded",
        Duration(moss_platform::timestamp::SECOND.0),
    );
    (hooks.on_finish)(
        "probe",
        "failed",
        Duration(moss_platform::timestamp::SECOND.0),
    );
    (hooks.on_finish)(
        "metadata.movie",
        "retried",
        Duration(moss_platform::timestamp::SECOND.0),
    );

    let out = scrape(&registry);
    for want in [
        "kownip_tasks_total{kind=\"probe\",outcome=\"succeeded\"} 2\n",
        "kownip_tasks_total{kind=\"probe\",outcome=\"failed\"} 1\n",
        "kownip_tasks_total{kind=\"metadata.movie\",outcome=\"retried\"} 1\n",
        "kownip_task_duration_seconds_count{kind=\"probe\"} 3\n",
        "kownip_task_queue_wait_seconds_count{kind=\"probe\"} 1\n",
        "kownip_task_queue_wait_seconds_sum{kind=\"probe\"} 3\n",
    ] {
        assert!(out.contains(want), "metrics lack {want:?}:\n{out}");
    }
}

/// `TestAppExportsLaneUsageAndCapacity`.
#[tokio::test]
async fn app_exports_lane_usage_and_capacity() {
    let env = new_env(Secret::default()).await;
    let out = scrape(&env.app.metrics);
    for want in [
        "# TYPE kownip_task_lane_used gauge",
        "kownip_task_lane_used{lane=\"workers\"} ",
        "kownip_task_lane_capacity{lane=\"disk\"} 4\n",
        "kownip_task_lane_capacity{lane=\"tmdb\"} 1\n",
        "# TYPE kownip_tasks_total counter",
    ] {
        assert!(out.contains(want), "metrics lack {want:?}:\n{out}");
    }
}

// --- live settings -----------------------------------------------------

/// `TestTaskSettingsApplyToTheRunningScheduler`.
#[tokio::test]
async fn task_settings_apply_to_the_running_scheduler() {
    let env = new_env(Secret::default()).await;
    env.patch(json!({
        "KOWNIP_JOBS_WORKERS": 7, "KOWNIP_JOBS_DISK_SLOTS": 2,
        "KOWNIP_JOBS_CPU_SLOTS": 3, "KOWNIP_JOBS_TMDB_SLOTS": 5,
        "KOWNIP_JOBS_AGE_AFTER": "2h",
    }))
    .await;
    let live = &env.app.task_live;
    assert_eq!(
        live.sizes(),
        LaneSizes {
            workers: 7,
            disk: 2,
            cpu: 3,
            tmdb: 5
        }
    );
    assert_eq!(
        live.age_after(),
        Duration(2 * moss_platform::timestamp::HOUR.0)
    );

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while env.lane_capacity("workers") != 7
        || env.lane_capacity("disk") != 2
        || env.lane_capacity("tmdb") != 5
    {
        assert!(
            std::time::Instant::now() < deadline,
            "lanes = {:?}, want workers 7, disk 2, tmdb 5 at the next round",
            env.app.tasks.lanes()
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }

    // Null resets to the default.
    env.patch(json!({"KOWNIP_JOBS_AGE_AFTER": null, "KOWNIP_JOBS_WORKERS": null}))
        .await;
    assert_eq!(
        live.age_after(),
        Duration(6 * moss_platform::timestamp::HOUR.0),
        "age after reset"
    );
    assert_eq!(live.sizes().workers, 0, "workers after reset");
}

/// `TestRetentionSettingsChangeThePrunePolicy`.
#[tokio::test]
async fn retention_settings_change_the_prune_policy() {
    let env = new_env(Secret::default()).await;
    let live = &env.app.task_live;
    assert_eq!(
        live.prune_policy(),
        PrunePolicy {
            keep_jobs: 200,
            max_age: Duration(720 * moss_platform::timestamp::HOUR.0),
            log_max_age: Duration(168 * moss_platform::timestamp::HOUR.0),
        }
    );
    env.patch(json!({
        "KOWNIP_JOBS_KEEP": 3, "KOWNIP_JOBS_MAX_AGE": "48h",
        "KOWNIP_JOBS_LOG_MAX_AGE": "96h",
    }))
    .await;
    let policy = live.prune_policy();
    assert_eq!(
        (policy.keep_jobs, policy.max_age, policy.log_max_age),
        (
            3,
            Duration(48 * moss_platform::timestamp::HOUR.0),
            Duration(48 * moss_platform::timestamp::HOUR.0)
        ),
        "keep 3, max age 48h and the log age capped by it"
    );
    env.patch(json!({"KOWNIP_JOBS_MAX_AGE": "240h", "KOWNIP_JOBS_LOG_MAX_AGE": "96h"}))
        .await;
    assert_eq!(
        live.prune_policy().log_max_age,
        Duration(96 * moss_platform::timestamp::HOUR.0)
    );
}

/// `TestRetentionSettingDrivesPruneOfFinishedJobs`.
#[tokio::test]
async fn retention_setting_drives_prune_of_finished_jobs() {
    let env = new_env(Secret::default()).await;
    let store = env.app.tasks.store().clone();
    // The app starts a metadata.changes job, and a finished job takes one of
    // the two slots the policy keeps: whether it had finished by the first
    // prune decided this test's answer. Wait for the scheduler to settle, then
    // clear the history so the two passes below see only what this test wrote.
    for _ in 0..1000 {
        let jobs = store.list_jobs(&[]).await.expect("list jobs");
        if jobs.iter().all(|job| {
            !matches!(
                job.state,
                JobState::Queued | JobState::Running | JobState::Paused
            )
        }) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    store
        .prune(PrunePolicy {
            keep_jobs: 0,
            max_age: moss_platform::timestamp::Duration(1),
            log_max_age: moss_platform::timestamp::Duration(0),
        })
        .await
        .expect("clear the history");
    assert_eq!(
        store.list_jobs(&[]).await.expect("list").len(),
        0,
        "the history is empty before the test seeds it"
    );
    for i in 0..5u8 {
        let key = ((b'a' + i) as char).to_string();
        let (job, _, _) = store
            .insert_job(
                &NewJob {
                    kind: "reindex".to_string(),
                    key,
                    priority: Priority::Normal,
                    ..NewJob::default()
                },
                &[hold_task()],
            )
            .await
            .expect("insert job");
        env.app.tasks.cancel_job(&job.id).await.expect("cancel");
    }
    let mut jobs = store
        .list_jobs(&[JobState::Canceled])
        .await
        .expect("list canceled");
    assert_eq!(jobs.len(), 5, "seeded finished jobs");
    // Timestamps have millisecond precision; retention breaks ties by job id.
    jobs.sort_by(|a, b| {
        if a.finished_at == b.finished_at {
            return a.id.cmp(&b.id);
        }
        a.finished_at.0.cmp(&b.finished_at.0)
    });

    env.patch(json!({"KOWNIP_JOBS_KEEP": 2})).await;
    // A prune pass reads the setting now, as the app's hourly loop does. It is
    // run twice: a second pass must not delete more than the policy keeps.
    let live = Arc::clone(&env.app.task_live);
    let policy = live.prune_policy();
    store.prune(policy).await.expect("prune");
    store.prune(policy).await.expect("prune again");

    let remaining = store
        .list_jobs(&[JobState::Canceled])
        .await
        .expect("list")
        .into_iter()
        .filter(|job| job.kind == "reindex")
        .count();
    assert_eq!(remaining, 2, "finished jobs after two passes");
    for old in &jobs[..3] {
        assert!(
            store.get_job(&old.id).await.is_err(),
            "old job {} survived the prune",
            old.id
        );
    }
    for kept in &jobs[3..] {
        assert!(
            store.get_job(&kept.id).await.is_ok(),
            "newest job {} was pruned",
            kept.id
        );
    }
}

/// `TestTMDBSettingsReachTheLimiter`.
#[tokio::test]
async fn tmdb_settings_reach_the_limiter() {
    let env = new_env(Secret::default()).await;
    let live = &env.app.task_live;
    env.patch(json!({"KOWNIP_METADATA_TMDB_RATE": 5, "KOWNIP_METADATA_TMDB_BURST": 9, "KOWNIP_METADATA_TMDB_TASK_SHARE": 50}))
        .await;
    assert_eq!(
        (live.rate(), live.burst(), live.share_percent()),
        (5, 9, 50)
    );
    // A burst of 9 at 5 per second lets 9 immediate user requests through.
    for i in 0..9 {
        let token = CancellationToken::new();
        let waited = tokio::time::timeout(
            std::time::Duration::from_millis(20),
            live.limiter.wait_cancelled(false, &token),
        )
        .await;
        assert!(
            matches!(waited, Ok(Ok(()))),
            "request {} of the burst waited",
            i + 1
        );
    }
}

/// `TestNewStartsMetadataAndReindexOnTheScheduler`.
#[tokio::test]
async fn new_starts_metadata_and_reindex_on_the_scheduler() {
    let env = new_env(Secret::default()).await;
    let (job, promoted) = env.app.reindex.start("").await.expect("reindex");
    assert!(!promoted, "a fresh reindex was promoted");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let job = env.app.tasks.store().get_job(&job.id).await.expect("job");
        if job.state == JobState::Completed {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "reindex job is {}",
            job.state.as_str()
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

/// A `request-search` task left pending by the last run runs as soon as
/// the scheduler starts, and finds the request service: the scheduler
/// starts only after every service its kinds need exists.
#[tokio::test]
async fn a_request_search_left_pending_runs_at_start() {
    use moss_acquisition::requests::{JOB_KIND, KIND_RUN};
    let base = tempfile::tempdir().expect("temp dir");
    let data_dir = base.path().join("data");
    std::fs::create_dir_all(&data_dir).expect("data dir");
    let cfg = test_config(&data_dir);
    let job_id = {
        let database = db::open(&cfg.db_driver, &cfg.db_dsn).await.expect("open");
        db::migrate(&database).await.expect("migrate");
        let earlier = Arc::new(Scheduler::new(
            Arc::new(tasks::Store::new(database.clone())),
            tasks::Options::default(),
        ));
        earlier
            .register(tasks::Kind::new(KIND_RUN, |_task, _rt| {
                Box::pin(async { Ok(()) })
            }))
            .expect("register");
        let payload = json!({ "request_id": "missing-request" });
        let (job, _) = earlier
            .start_job(
                &tasks::JobSpec {
                    kind: JOB_KIND.to_string(),
                    key: "missing-request".to_string(),
                    subject: None,
                    priority: Priority::Requested,
                    created_by: String::new(),
                    params: Some(payload.clone()),
                },
                vec![NewTask {
                    payload: Some(payload),
                    ..NewTask::new(KIND_RUN, "missing-request")
                }],
            )
            .await
            .expect("start job");
        database.close().await;
        job.id
    };
    let app = App::new(
        cfg,
        Deps {
            engine: Some(fake_engine()),
            log: Some(Arc::new(TestLog::default()) as Arc<dyn Log>),
            ..Deps::default()
        },
    )
    .await
    .unwrap_or_else(|e| panic!("app: {e}"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let job = loop {
        let job = app.tasks.store().get_job(&job_id).await.expect("job");
        if matches!(
            job.state,
            JobState::Completed | JobState::Failed | JobState::Canceled
        ) {
            break job;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the request search is {}",
            job.state.as_str()
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    };
    assert_eq!(job.state, JobState::Completed, "{job:?}");
    app.close().await.expect("close");
}

// --- live settings plumbing --------------------------------------------

/// A patch reaches each applier group: the log level, the link TTL, the
/// server name, the search policy and the hardware settings. Each is read on
/// the next use, so no restart is needed.
#[tokio::test]
async fn a_patch_applies_to_each_applier_group() {
    let handle = Arc::new(Memory::new());
    let base = tempfile::tempdir().expect("temp dir");
    let data_dir = base.path().join("data");
    let mut cfg = test_config(&data_dir);
    cfg.server_name = "Before".to_string();
    let app = App::new(
        cfg,
        Deps {
            engine: Some(fake_engine()),
            log_handle: Some(Arc::clone(&handle) as Arc<dyn logging::Handle>),
            ..Deps::default()
        },
    )
    .await
    .expect("new");
    assert_eq!(app.server_name(), "Before");

    let mut patch: BTreeMap<String, Box<RawValue>> = BTreeMap::new();
    for (key, value) in [
        ("KOWNIP_SERVER_LOG_LEVEL", json!("debug")),
        ("KOWNIP_PLAYBACK_LINK_TTL", json!("2h")),
        ("KOWNIP_SERVER_NAME", json!("After")),
        ("KOWNIP_SEARCH_ONLINE_FOR_USERS", json!("false")),
        ("KOWNIP_SEARCH_ONLINE_PER_MINUTE", json!(3)),
        ("KOWNIP_LIBRARIES_DEFAULT_SCAN_SCHEDULE", json!("1h")),
        ("KOWNIP_METADATA_SWEEP_SCHEDULE", json!("0 4 * * *")),
        ("KOWNIP_JOBS_PRUNE_SCHEDULE", json!("6h")),
    ] {
        patch.insert(
            key.to_string(),
            RawValue::from_string(value.to_string()).expect("raw"),
        );
    }
    app.settings.patch(patch).await.expect("patch");

    assert_eq!(handle.level(), Some(Level::Debug));
    assert_eq!(
        app.playback_link_ttl(),
        Duration(2 * moss_platform::timestamp::HOUR.0)
    );
    assert_eq!(app.server_name(), "After");
    assert_eq!(app.library_scan_schedule_default(), "1h0m0s");
    // The timers take the new schedules.
    let timers = app.schedules.snapshot();
    let text = |id: &str| {
        timers
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.schedule.clone())
    };
    assert_eq!(text("metadata.sweep").as_deref(), Some("0 4 * * *"));
    assert_eq!(text("tasks.prune").as_deref(), Some("6h0m0s"));
    assert_eq!(app.online_policy().per_minute, 3);
    assert!(!app.online_policy().users_allowed);
    app.close().await.expect("close");
}

// --- work dir ----------------------------------------------------------

fn work_dir_config(data_dir: &std::path::Path) -> Config {
    let mut cfg = test_config(data_dir);
    cfg.transcode_work_dir = data_dir.join("transcode").to_string_lossy().into_owned();
    cfg
}

async fn new_work_dir_app(cfg: Config, log: Arc<dyn Log>) -> Arc<App> {
    App::new(
        cfg,
        Deps {
            engine: Some(fake_engine()),
            log: Some(log),
            ..Deps::default()
        },
    )
    .await
    .expect("new")
}

async fn patch_work_dir(app: &Arc<App>, work: &str) {
    let mut patch: BTreeMap<String, Box<RawValue>> = BTreeMap::new();
    patch.insert(
        "KOWNIP_TRANSCODE_WORK_DIR".to_string(),
        RawValue::from_string(json!(work).to_string()).expect("raw"),
    );
    app.settings.patch(patch).await.expect("patch work dir");
}

fn work_dir_setting(resolved: &[config::Resolved]) -> &config::Resolved {
    resolved
        .iter()
        .find(|r| r.key() == "KOWNIP_TRANSCODE_WORK_DIR")
        .expect("work dir setting")
}

/// `TestTranscodeWorkDirPersistsAcrossRestart`.
#[tokio::test]
async fn transcode_work_dir_persists_across_restart() {
    let base = tempfile::tempdir().expect("temp dir");
    let data_dir = base.path().join("data");
    let cfg = work_dir_config(&data_dir);

    let first = new_work_dir_app(cfg.clone(), Arc::new(TestLog::default())).await;
    let work = base.path().join("segments");
    patch_work_dir(&first, &work.to_string_lossy()).await;
    let resolved = std::fs::canonicalize(&work).expect("resolve");
    first.close().await.expect("close");

    let second = new_work_dir_app(cfg, Arc::new(TestLog::default())).await;
    assert_eq!(
        second.config.transcode_work_dir,
        resolved.to_string_lossy(),
        "restart did not pick up the stored work dir"
    );
    let resolved_settings = second.settings.get().await.expect("settings");
    let setting = work_dir_setting(&resolved_settings);
    assert_eq!(
        setting.value.text(),
        resolved.to_string_lossy(),
        "the setting reports the stored value"
    );
    assert!(!setting.restart_required);
    second.close().await.expect("close");
}

/// `TestTranscodeWorkDirRefusesLibraryRoot`.
#[tokio::test]
async fn transcode_work_dir_refuses_library_root() {
    let base = tempfile::tempdir().expect("temp dir");
    let data_dir = base.path().join("data");
    let app = new_work_dir_app(work_dir_config(&data_dir), Arc::new(TestLog::default())).await;
    let root = base.path().join("library");
    std::fs::create_dir_all(&root).expect("library");
    let mut library = moss_catalog::Library {
        name: "Films".to_string(),
        kind: moss_catalog::KIND_MOVIES.to_string(),
        root_path: root.to_string_lossy().into_owned(),
        ..moss_catalog::Library::default()
    };
    app.store
        .create_library(&mut library)
        .await
        .expect("library");

    for candidate in [root.clone(), root.join("segments")] {
        let mut patch: BTreeMap<String, Box<RawValue>> = BTreeMap::new();
        patch.insert(
            "KOWNIP_TRANSCODE_WORK_DIR".to_string(),
            RawValue::from_string(json!(candidate.to_string_lossy()).to_string()).expect("raw"),
        );
        let error = app.settings.patch(patch).await.expect_err("accepted");
        let code = match &error {
            moss_platform::api::Failure::Api(e) => e.code,
            other => panic!("not an API error: {other}"),
        };
        assert_eq!(code, "invalid_value", "work dir inside a library root");
    }
    // Nothing was stored.
    let stored = SettingsStore::new(app.db.clone())
        .all()
        .await
        .expect("stored");
    assert!(!stored.contains_key("KOWNIP_TRANSCODE_WORK_DIR"));
    app.close().await.expect("close");
}

/// `TestUnusableStoredWorkDirFallsBack`.
#[tokio::test]
async fn unusable_stored_work_dir_falls_back() {
    struct Case {
        name: &'static str,
        reason: &'static str,
        mutate: fn(std::path::PathBuf, std::path::PathBuf) -> Mutate,
    }
    enum Mutate {
        Relative,
        File,
        NonEmpty,
        InsideLibrary,
    }
    let cases = [
        Case {
            name: "relative path",
            reason: "absolute path",
            mutate: |_work, _root| Mutate::Relative,
        },
        Case {
            name: "file in place of the directory",
            reason: "is not a directory",
            mutate: |_work, _root| Mutate::File,
        },
        Case {
            name: "non-empty directory vod did not create",
            reason: "not empty",
            mutate: |_work, _root| Mutate::NonEmpty,
        },
        Case {
            name: "directory inside a library root",
            reason: "inside a library root",
            mutate: |_work, _root| Mutate::InsideLibrary,
        },
    ];
    for case in cases {
        let base = tempfile::tempdir().expect("temp dir");
        let data_dir = base.path().join("data");
        let cfg = work_dir_config(&data_dir);
        let work = base.path().join("segments");
        let root = base.path().join("library");
        std::fs::create_dir_all(&root).expect("library dir");

        let first = new_work_dir_app(cfg.clone(), Arc::new(TestLog::default())).await;
        patch_work_dir(&first, &work.to_string_lossy()).await;
        match (case.mutate)(work.clone(), root.clone()) {
            Mutate::Relative => {
                std::fs::write(
                    std::path::Path::new(&cfg.data_dir).join("settings.toml"),
                    "[transcode]\nwork_dir = \"transcode\"\n",
                )
                .expect("settings file");
            }
            Mutate::File => {
                std::fs::remove_dir_all(&work).expect("remove");
                std::fs::write(&work, b"x").expect("write");
            }
            Mutate::NonEmpty => {
                std::fs::write(work.join("notes.txt"), b"x").expect("write");
            }
            Mutate::InsideLibrary => {
                let mut library = moss_catalog::Library {
                    name: "Films".to_string(),
                    kind: moss_catalog::KIND_MOVIES.to_string(),
                    root_path: work.parent().unwrap().to_string_lossy().into_owned(),
                    ..moss_catalog::Library::default()
                };
                first
                    .store
                    .create_library(&mut library)
                    .await
                    .expect("library");
            }
        }
        first.close().await.expect("close");

        let logs = Arc::new(TestLog::default());
        let second = new_work_dir_app(cfg.clone(), Arc::clone(&logs) as Arc<dyn Log>).await;
        assert_eq!(
            second.config.transcode_work_dir, cfg.transcode_work_dir,
            "{}: restarted with the stored value instead of the environment default",
            case.name
        );
        let out = logs.captured();
        assert!(
            out.contains("KOWNIP_TRANSCODE_WORK_DIR") && out.contains(case.reason),
            "{}: warning does not name the key and reason {:?}: {out}",
            case.name,
            case.reason
        );
        let resolved = second.settings.get().await.expect("settings");
        let setting = work_dir_setting(&resolved);
        assert_ne!(
            setting.source,
            config::Source::Stored,
            "{}: source after restart",
            case.name
        );
        assert!(!setting.restart_required, "{}", case.name);
        let stored = moss_admin::settings::file::FileStore::open(
            std::path::Path::new(&cfg.data_dir).join("settings.toml"),
            Arc::new(moss_config::Registry::new(cfg.clone())),
        )
        .expect("settings file")
        .all();
        assert!(
            stored.contains_key("KOWNIP_TRANSCODE_WORK_DIR"),
            "{}: the stored value was deleted",
            case.name
        );
        second.close().await.expect("close");
    }
}

/// `TestStoredWorkDirWithVodMarkerIsAdopted`.
#[tokio::test]
async fn stored_work_dir_with_vod_marker_is_adopted() {
    let base = tempfile::tempdir().expect("temp dir");
    let data_dir = base.path().join("data");
    let cfg = work_dir_config(&data_dir);
    let work = base.path().join("segments");

    let first = new_work_dir_app(cfg.clone(), Arc::new(TestLog::default())).await;
    patch_work_dir(&first, &work.to_string_lossy()).await;
    let resolved = std::fs::canonicalize(&work).expect("resolve");
    std::fs::write(work.join(".vod-transcode"), b"x").expect("marker");
    std::fs::write(work.join("segment"), b"x").expect("segment");
    first.close().await.expect("close");

    let logs = Arc::new(TestLog::default());
    let second = new_work_dir_app(cfg, Arc::clone(&logs) as Arc<dyn Log>).await;
    assert_eq!(
        second.config.transcode_work_dir,
        resolved.to_string_lossy(),
        "the marked directory was not adopted"
    );
    assert!(
        !logs.captured().contains("KOWNIP_TRANSCODE_WORK_DIR"),
        "a marked directory was reported: {}",
        logs.captured()
    );
    second.close().await.expect("close");
}

#[test]
fn a_signing_key_is_random_per_call() {
    let first = generate_signing_key();
    let second = generate_signing_key();
    assert_eq!(first.reveal().len(), 64);
    assert!(first.reveal().chars().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(first.reveal(), second.reveal());
}

/// The snapshot files in a data directory's backups folder.
fn snapshot_names(data_dir: &std::path::Path) -> Vec<String> {
    match std::fs::read_dir(data_dir.join(db::backup::DIR)) {
        Ok(entries) => entries
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn sqlite_file_config(data_dir: &std::path::Path) -> Config {
    Config {
        data_dir: data_dir.to_string_lossy().into_owned(),
        db_driver: "sqlite".to_string(),
        db_dsn: data_dir.join("moss.db").to_string_lossy().into_owned(),
        ..Config::default()
    }
}

#[tokio::test]
async fn pending_migrations_on_an_old_database_write_a_snapshot_first() {
    let data = tempfile::tempdir().unwrap();
    let cfg = sqlite_file_config(data.path());
    let database = db::open(&cfg.db_driver, &cfg.db_dsn).await.unwrap();
    // A database one migration behind a build that has one more.
    database.migrate().await.unwrap();
    let mut migrations = db::MIGRATIONS.to_vec();
    migrations.push(("0002_test_marker", "CREATE TABLE test_marker (id INTEGER)"));

    migrate_with_snapshot(&cfg, &database, &migrations)
        .await
        .unwrap();
    database
        .execute("SELECT COUNT(*) FROM test_marker")
        .await
        .expect("the new migration ran");
    database.close().await;

    let names = snapshot_names(data.path());
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(names[0].ends_with("-pre-migrate.db"), "{names:?}");
}

#[tokio::test]
async fn a_fresh_or_current_database_writes_no_snapshot() {
    let data = tempfile::tempdir().unwrap();
    let cfg = sqlite_file_config(data.path());
    let database = db::open(&cfg.db_driver, &cfg.db_dsn).await.unwrap();
    migrate_with_snapshot(&cfg, &database, db::MIGRATIONS)
        .await
        .unwrap();
    migrate_with_snapshot(&cfg, &database, db::MIGRATIONS)
        .await
        .unwrap();
    database.close().await;
    assert!(snapshot_names(data.path()).is_empty());
}

/// A log handle with a debug window, as the stored log has.
#[derive(Default)]
struct Window(Mutex<Option<Timestamp>>);

impl logging::Handle for Window {
    fn set_level(&self, _level: Level) {}

    fn set_logs_setting(&self, key: &str, value: &SettingValue) {
        if key == config::LOGS_DEBUG_UNTIL {
            *self.0.lock().unwrap() = Timestamp::parse_rfc3339(value.text());
        }
    }

    fn debug_until(&self) -> Option<Timestamp> {
        *self.0.lock().unwrap()
    }
}

struct WindowApplier {
    handle: Arc<Window>,
    changed: Arc<tokio::sync::Notify>,
}

impl moss_admin::settings::service::Applier for WindowApplier {
    fn apply(&self, resolved: &[config::Resolved], changed: &[&str]) {
        for r in resolved.iter().filter(|r| changed.contains(&r.key())) {
            logging::Handle::set_logs_setting(&*self.handle, r.key(), &r.value);
            if r.key() == config::LOGS_DEBUG_UNTIL {
                self.changed.notify_one();
            }
        }
    }

    fn set_secret(&self, _key: &str, _secret: &Secret) {}
}

#[tokio::test]
async fn the_debug_window_setting_is_cleared_when_the_window_ends() {
    let base = tempfile::tempdir().expect("temp dir");
    let cfg = test_config(base.path());
    let database = db::open(&cfg.db_driver, &cfg.db_dsn).await.expect("open");
    db::migrate(&database).await.expect("migrate");
    let handle = Arc::new(Window::default());
    let changed = Arc::new(tokio::sync::Notify::new());
    let settings = Arc::new(Settings::new(
        Arc::new(moss_config::Registry::new(cfg)),
        Arc::new(SettingsStore::new(database.clone())),
        Some(Arc::new(WindowApplier {
            handle: Arc::clone(&handle),
            changed: Arc::clone(&changed),
        })),
        moss_admin::settings::service::Options::default(),
    ));
    let token = CancellationToken::new();
    let clearing = tokio::spawn(clear_debug_window(
        Arc::clone(&handle) as Arc<dyn logging::Handle>,
        Arc::clone(&settings),
        changed,
        token.clone(),
    ));
    let until = Timestamp(Timestamp::now().0 / 1000 * 1000 + 2000);
    let value = serde_json::to_string(&until.rfc3339()).unwrap();
    settings
        .patch(BTreeMap::from([(
            config::LOGS_DEBUG_UNTIL.to_string(),
            RawValue::from_string(value).unwrap(),
        )]))
        .await
        .expect("set the window");
    assert_eq!(logging::Handle::debug_until(&*handle), Some(until));
    let cleared = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while logging::Handle::debug_until(&*handle).is_some() {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        Timestamp::now()
    })
    .await
    .expect("the window is cleared");
    assert!(
        cleared.0 >= until.0,
        "cleared at the end of the window, not before"
    );
    token.cancel();
    clearing.await.unwrap();
}
