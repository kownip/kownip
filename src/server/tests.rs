//! The Go tests of `internal/server/openapi_test.go`,
//! `internal/server/openapi_serve_test.go` and the HTTP half of the sign-in
//! tests, ported.

use std::sync::Arc;

use axum::body::Body;
use http::{header, Method, Request};
use http_body_util::BodyExt as _;
use tower::ServiceExt as _;

use super::*;
use crate::accounts::access;
use crate::accounts::{auth, preferences};
use moss_platform::config;
use moss_platform::db::dbtest;
use moss_platform::metrics::Registry;

mod spec_gate;

/// The hand-written OpenAPI contract, relative to the crate's own directory.
pub const SPEC_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/api/openapi.yaml");

/// Spec operations that no ported package registers yet. Every entry is a
/// route a later step brings; the test below fails both when a pending route
/// appears in the route table (remove it here) and when a spec operation is
/// neither registered nor pending, so the check becomes strict as the port
/// completes.
const PENDING_ROUTES: &[&str] = &[];

/// The metrics token of the test servers.
pub(crate) const TEST_METRICS_TOKEN: &str = "test-metrics-token";

/// Suffix routes that carry no method map to the spec path that documents them.
const SPEC_ROUTES: &[(&str, &str)] = &[
    ("/video/", "GET /video/{token}/{path}"),
    ("/x/", "GET /x/{key}/{mac}/{file}/{name}"),
    // The redirect to the mount.
    ("/dav", "GET /dav/library/{path}"),
    ("/dav/", "GET /dav/library/{path}"),
];

const HTTP_METHODS: &[&str] = &[
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

struct Spec {
    doc: serde_yaml::Value,
    /// `METHOD /path` to its operation object.
    ops: std::collections::HashMap<String, serde_yaml::Value>,
}

fn load_spec() -> Spec {
    let raw = std::fs::read_to_string(SPEC_PATH).expect("read spec");
    let doc: serde_yaml::Value = serde_yaml::from_str(&raw).expect("parse spec");
    let mut ops = std::collections::HashMap::new();
    if let Some(paths) = lookup(&doc, &["paths"]).and_then(|v| v.as_mapping()) {
        for (path, item) in paths {
            let Some(path) = path.as_str() else { continue };
            let Some(item) = item.as_mapping() else {
                continue;
            };
            for (method, op) in item {
                let Some(method) = method.as_str() else {
                    continue;
                };
                if !HTTP_METHODS.contains(&method) {
                    continue;
                }
                ops.insert(format!("{} {path}", method.to_uppercase()), op.clone());
            }
        }
    }
    Spec { doc, ops }
}

fn lookup<'a>(value: &'a serde_yaml::Value, path: &[&str]) -> Option<&'a serde_yaml::Value> {
    let mut current = value;
    for part in path {
        current = current
            .as_mapping()?
            .get(serde_yaml::Value::String((*part).to_string()))?;
    }
    Some(current)
}

fn string_field<'a>(value: &'a serde_yaml::Value, name: &str) -> Option<&'a str> {
    value
        .as_mapping()?
        .get(serde_yaml::Value::String(name.to_string()))?
        .as_str()
}

// --- spec tests --------------------------------------------------------

#[test]
fn spec_version_matches_const() {
    let spec = load_spec();
    let info = lookup(&spec.doc, &["info"]).expect("info object");
    let version = string_field(info, "version").expect("info.version");
    assert_eq!(version, SPEC_VERSION, "api/openapi.yaml info.version");
}

/// `patchConfig` accepts the writable settings of the registry, no others.
#[test]
fn spec_config_patch_matches_the_registry() {
    let spec: serde_json::Value =
        serde_json::from_slice(openapi::json().expect("json")).expect("spec");
    let listed = &spec["components"]["schemas"]["ConfigPatch"]["properties"];
    let mut listed = listed.as_object().expect("properties").clone();
    for setting in moss_platform::config::settings() {
        if !setting.writable {
            continue;
        }
        let key = &setting.key;
        let mut entry = listed
            .remove(key)
            .unwrap_or_else(|| panic!("ConfigPatch lacks {key}"));
        entry.as_object_mut().expect("entry").remove("description");
        let mut want = match setting.setting_type {
            config::SettingType::Integer => {
                serde_json::json!({"type": ["integer", "null"], "minimum": setting.min})
            }
            _ => serde_json::json!({"type": ["string", "null"]}),
        };
        if setting.setting_type == config::SettingType::Secret {
            want["maxLength"] = 512.into();
        }
        if setting.max > 0 {
            want["maximum"] = setting.max.into();
        }
        if !setting.options.is_empty() {
            let mut options: Vec<_> = setting.options.iter().map(|o| Some(o.as_str())).collect();
            options.push(None);
            want["enum"] = serde_json::json!(options);
        }
        assert_eq!(entry, want, "{key}");
    }
    let extra: Vec<&String> = listed.keys().collect();
    assert!(extra.is_empty(), "not writable settings: {extra:?}");
}

/// In `{ type: string, description: One, two }` the comma ends the
/// description and "two" becomes a key without a value.
#[test]
fn spec_has_no_cut_off_descriptions() {
    fn walk(at: &str, value: &serde_yaml::Value, found: &mut Vec<String>) {
        match value {
            serde_yaml::Value::Mapping(map) => {
                for (key, value) in map {
                    let at = format!("{at}/{}", key.as_str().unwrap_or("?"));
                    if value.is_null() {
                        found.push(at);
                    } else {
                        walk(&at, value, found);
                    }
                }
            }
            serde_yaml::Value::Sequence(items) => {
                for item in items {
                    walk(at, item, found);
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    walk("", &load_spec().doc, &mut found);
    found.retain(|at| !at.contains("/example"));
    assert!(found.is_empty(), "keys without a value: {found:#?}");
}

#[test]
fn openapi_yaml_is_embedded_byte_for_byte() {
    let disk = std::fs::read(SPEC_PATH).expect("read spec");
    assert_eq!(openapi::YAML.as_bytes(), disk.as_slice());
}

#[tokio::test]
async fn spec_matches_routes() {
    let spec = load_spec();
    let fixture = test_deps().await;
    let server = Server::new(fixture.deps);
    let registered: std::collections::BTreeSet<String> = server
        .routes()
        .into_iter()
        .filter(|route| route != "/api/")
        .map(|route| {
            SPEC_ROUTES
                .iter()
                .find(|(prefix, _)| *prefix == route)
                .map(|(_, mapped)| (*mapped).to_string())
                .unwrap_or(route)
        })
        .collect();
    let pending: std::collections::BTreeSet<String> =
        PENDING_ROUTES.iter().map(|r| (*r).to_string()).collect();

    for route in &registered {
        let Some(op) = spec.ops.get(route) else {
            panic!("route {route:?} is not in {SPEC_PATH}");
        };
        assert_ne!(
            string_field(op, "x-status"),
            Some("proposed"),
            "route {route:?} is registered but the spec still marks it proposed"
        );
        assert!(
            !pending.contains(route),
            "route {route:?} is registered, so remove it from PENDING_ROUTES"
        );
    }
    for (key, op) in &spec.ops {
        if registered.contains(key) || string_field(op, "x-status") == Some("proposed") {
            continue;
        }
        assert!(
            pending.contains(key),
            "spec lists {key:?} but no such route is registered (add it to PENDING_ROUTES \
             while the step that builds it is still to come)"
        );
    }
    for key in &pending {
        assert!(
            spec.ops.contains_key(key),
            "PENDING_ROUTES lists {key:?}, which the spec does not"
        );
    }
}

#[test]
fn spec_operations_are_tagged_and_secured() {
    let spec = load_spec();
    let mut keys: Vec<&String> = spec.ops.keys().collect();
    keys.sort();
    for key in keys {
        let op = &spec.ops[key];
        let tags: Vec<&str> = op
            .as_mapping()
            .and_then(|m| m.get(serde_yaml::Value::String("tags".to_string())))
            .and_then(|t| t.as_sequence())
            .map(|tags| tags.iter().filter_map(|t| t.as_str()).collect())
            .unwrap_or_default();
        let admin = tags.contains(&"admin");
        let user = tags.contains(&"user");
        let provider = tags.contains(&"oidc-provider");
        assert!(
            admin || user || provider,
            "{key}: needs the tag admin, user, oidc-provider or both of the first two"
        );
        let security = op
            .as_mapping()
            .and_then(|m| m.get(serde_yaml::Value::String("security".to_string())));
        let security = match security {
            Some(serde_yaml::Value::Null) | None => {
                panic!("{key}: needs an explicit security entry")
            }
            Some(value) => value,
        };
        if let Some(requirements) = security.as_sequence() {
            for requirement in requirements {
                if let Some(schemes) = requirement.as_mapping() {
                    for scheme in schemes.keys().filter_map(|k| k.as_str()) {
                        if scheme == "userToken" {
                            assert!(user, "{key}: admin-only operation accepts userToken");
                        }
                        if scheme == "metricsToken" {
                            assert!(admin, "{key}: user-only operation lists metricsToken");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn spec_refs_resolve() {
    let spec = load_spec();
    fn walk(doc: &serde_yaml::Value, value: &serde_yaml::Value) {
        match value {
            serde_yaml::Value::Mapping(mapping) => {
                for (key, child) in mapping {
                    if key.as_str() == Some("$ref") {
                        if let Some(reference) = child.as_str() {
                            resolve_ref(doc, reference);
                        }
                        continue;
                    }
                    walk(doc, child);
                }
            }
            serde_yaml::Value::Sequence(items) => {
                for child in items {
                    walk(doc, child);
                }
            }
            _ => {}
        }
    }
    walk(&spec.doc, &spec.doc);
}

fn resolve_ref(doc: &serde_yaml::Value, reference: &str) {
    let Some(rest) = reference.strip_prefix("#/") else {
        panic!("$ref {reference:?}: only local references are supported");
    };
    let mut current = doc;
    for part in rest.split('/') {
        current = current
            .as_mapping()
            .and_then(|m| m.get(serde_yaml::Value::String(part.to_string())))
            .unwrap_or_else(|| panic!("$ref {reference:?} does not resolve"));
    }
}

#[test]
fn spec_job_queued_state_and_created_at() {
    let spec = load_spec();
    let job = lookup(&spec.doc, &["components", "schemas", "Job"]).expect("Job schema");
    let required: Vec<&str> = job
        .as_mapping()
        .and_then(|m| m.get(serde_yaml::Value::String("required".to_string())))
        .and_then(|r| r.as_sequence())
        .map(|r| r.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    assert!(
        required.contains(&"created_at"),
        "Job schema does not require created_at"
    );
    assert!(
        !required.contains(&"started_at"),
        "Job schema still requires started_at, which queued jobs omit"
    );
    let state = lookup(job, &["properties", "state"]).expect("Job.state");
    let has_queued = state
        .as_mapping()
        .and_then(|m| m.get(serde_yaml::Value::String("enum".to_string())))
        .and_then(|e| e.as_sequence())
        .map(|e| e.iter().any(|v| v.as_str() == Some("queued")))
        .unwrap_or(false);
    assert!(has_queued, "Job.state enum has no queued");
    let format = lookup(job, &["properties", "created_at"]).and_then(|v| string_field(v, "format"));
    assert_eq!(format, Some("date-time"));
}

// --- HTTP harness ------------------------------------------------------

/// The hardware section over the test engine's capabilities.
struct FakeCapabilities(Arc<dyn crate::vodengine::Engine>);

impl crate::admin::hardware::Source for FakeCapabilities {
    fn capabilities(
        &self,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = crate::vodengine::Capabilities> + Send + '_>,
    > {
        let engine = Arc::clone(&self.0);
        Box::pin(async move { engine.capabilities().await })
    }
}

/// A library is never busy in the route-table fixture.
struct NotBusy;

impl crate::catalog::libraries::Busy for NotBusy {
    fn busy<'a>(
        &'a self,
        _library_id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
        Box::pin(async { false })
    }
}

/// Drops nothing; the fixture never deletes a library through the engine.
struct IgnoreInvalidations;

impl crate::catalog::libraries::Invalidator for IgnoreInvalidations {
    fn invalidate<'a>(
        &'a self,
        _id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }
}

pub(crate) struct TestServer {
    pub(crate) router: axum::routing::Router,
    pub(crate) users: Arc<users::Service>,
    pub(crate) _db: dbtest::TestDb,
}

/// A server over `deps`, with the user service its tests sign in through.
pub(crate) fn from_deps(deps: Deps, users: Arc<users::Service>, db: dbtest::TestDb) -> TestServer {
    TestServer {
        router: Server::new(deps).into_router(),
        users,
        _db: db,
    }
}

/// A scheduler over `db`, with no kinds: enough for the routes to exist.
fn test_scheduler(db: moss_platform::db::Db) -> Arc<moss_platform::tasks::Scheduler> {
    let store = Arc::new(moss_platform::tasks::Store::new(db));
    Arc::new(moss_platform::tasks::Scheduler::new(
        store,
        moss_platform::tasks::Options::default(),
    ))
}

/// No library roots, for the `.strm` export the route table needs.
struct NoRoots;

impl crate::admin::settings::workdir::LibraryRoots for NoRoots {
    fn root_paths(
        &self,
    ) -> crate::admin::settings::workdir::BoxFuture<'_, Result<Vec<String>, String>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

/// A server's deps plus the handles its playback tests need to drive them.
pub(crate) struct DepsFixture {
    pub(crate) deps: Deps,
    pub(crate) db: dbtest::TestDb,
    pub(crate) store: Arc<crate::catalog::Store>,
    pub(crate) signer: Arc<crate::playback::signedlink::Signer>,
    pub(crate) sessions: Arc<crate::playback::sessions::Registry>,
    pub(crate) users: Arc<users::Service>,
}

pub(crate) async fn test_deps() -> DepsFixture {
    let db = dbtest::open_test_db().await;
    let users = Arc::new(users::Service::new(users::Store::new(db.db().clone())));
    let access_service = Arc::new(access::Service::new(
        access::Store::new(db.db().clone()),
        Arc::clone(&users),
    ));
    let cfg = auth::Config::new(
        config::DEFAULT_AUTH_SESSION_TTL,
        config::DEFAULT_AUTH_SESSION_MAX_AGE,
        false,
    );
    let auth_service = Arc::new(auth::Service::new(Arc::clone(&users), cfg));
    let prefs = Arc::new(preferences::Handler::new(preferences::Store::new(
        db.db().clone(),
        None,
    )));
    let scheduler = test_scheduler(db.db().clone());
    let store = Arc::new(crate::catalog::Store::new(db.db().clone()));
    // The app composition (step 8) hands the metadata tasks in; the server
    // mounts the metadata routes whenever they are set (handoff O16).
    let service = Arc::new(
        crate::metadata::Service::new(
            Arc::clone(&store) as Arc<dyn crate::metadata::Store>,
            Vec::new(),
            crate::metadata::ServiceConfig::default(),
        )
        .expect("metadata service"),
    );
    let metadata = crate::metadata::register(&scheduler, service, crate::metadata::Deps::default());
    // Step 6: the search routes, the admin search box and the reindex starter,
    // as the app composition (step 8) mounts them.
    let mut catalog = crate::catalog::Store::new(db.db().clone());
    let index = Arc::new(crate::search::Index::new(db.db().clone()));
    index.ensure_schema().await.expect("search schema");
    catalog.set_indexer(Some(Arc::clone(&index) as Arc<dyn crate::catalog::Indexer>));
    let store = Arc::new(catalog);
    let store_for_fixture = Arc::clone(&store);
    crate::search::tasks::register(&scheduler, &index).expect("register reindex");
    let scheduler_holder = Arc::clone(&scheduler);
    let online = Arc::new(crate::search::Online::new(
        Arc::clone(&index),
        Arc::clone(&store) as Arc<dyn crate::search::OnlineStore>,
        Vec::new(),
        None,
    ));
    let search = Arc::new(
        crate::search::Handler::new(Arc::clone(&index))
            .with_access(Some(
                Arc::clone(&access_service) as Arc<dyn moss_platform::identity::Access>
            ))
            .with_titles(Arc::clone(&store) as Arc<dyn crate::search::Titles>)
            .with_online(online),
    );
    let admin_search = Arc::new(crate::admin::adminsearch::Handler::new(
        crate::admin::adminsearch::Sources {
            settings: Vec::new(),
            pages: crate::admin::adminsearch::pages(),
            ..crate::admin::adminsearch::Sources::default()
        },
    ));
    // Step 7: the playback stack, as the app composition (step 8) mounts it.
    let access_trait: Arc<dyn moss_platform::identity::Access> =
        Arc::clone(&access_service) as Arc<dyn moss_platform::identity::Access>;
    let signer = Arc::new(
        crate::playback::signedlink::Signer::new(&moss_platform::secrets::Secret::new(
            "test-signing-key-0123456789",
        ))
        .expect("signer"),
    );
    let session_registry = Arc::new(crate::playback::sessions::Registry::new(
        config::DEFAULT_SESSION_IDLE,
        config::DEFAULT_SESSION_DROP,
    ));
    let media_bytes = crate::playback::mediabytes::Counter::new(None);
    let thresholds = crate::playback::progress::Thresholds::new(
        0,
        crate::playback::progress::DEFAULT_RESUME_MAX_PERCENT,
    );
    let progress_store = Arc::new(crate::playback::progress::Store::new(db.db().clone(), None));
    let progress = Arc::new(
        crate::playback::progress::http::Handler::new(
            Arc::clone(&progress_store),
            Arc::new(crate::playback::progress::items::CatalogItems::new(
                Arc::clone(&store),
            )),
        )
        .with_access(
            Arc::clone(&access_trait),
            Arc::clone(&store) as Arc<dyn crate::playback::progress::http::OwnerLibraries>,
        )
        .with_thresholds(Some(Arc::clone(&thresholds))),
    );
    let prefs_store = Arc::new(preferences::Store::new(db.db().clone(), None));
    let engine = Arc::new(FakeVodEngine);
    let playback = Arc::new(
        crate::playback::start::Handler::new(
            Arc::clone(&store) as Arc<dyn crate::playback::start::Items>,
            Arc::clone(&engine) as Arc<dyn crate::playback::start::Engine>,
            Arc::clone(&signer) as Arc<dyn crate::playback::start::Signer>,
            config::DEFAULT_PLAYBACK_LINK_TTL,
        )
        .with_progress(Arc::new(
            crate::playback::progress::resume::ResumeLookup::new(Arc::clone(&progress_store))
                .with_thresholds(Some(Arc::clone(&thresholds))),
        ))
        .with_defaults(Arc::new(crate::playback::selection::DefaultsHolder::new(
            crate::playback::selection::Defaults::default(),
        )))
        .with_user_preferences(Arc::new(crate::playback::start::StoredPreferences::new(
            Arc::clone(&prefs_store),
        )))
        .with_access(
            Arc::clone(&access_trait),
            Arc::clone(&store) as Arc<dyn crate::playback::start::OwnerLibraries>,
        )
        .with_admission(Arc::new(crate::playback::admission::Limiter::new(
            0,
            0,
            config::DEFAULT_PLAYBACK_LINK_TTL,
        )))
        .with_sessions(Arc::new(crate::server::playback::StartSessions::new(
            Arc::clone(&session_registry),
        ))),
    );
    let activity =
        crate::playback::activity::new(None, crate::playback::activity::Options::default());
    let downloads = Arc::new(
        crate::export::download::Downloads::new(
            Arc::clone(&store),
            Arc::clone(&signer),
            Arc::new(|| moss_platform::timestamp::HOUR),
        )
        .with_access(Arc::clone(&access_trait)),
    );
    let video = Arc::new(
        crate::server::video::VideoMount::new(
            Arc::clone(&signer),
            Arc::clone(&engine) as Arc<dyn crate::vodengine::Engine>,
            Arc::clone(&media_bytes),
            Some(Arc::clone(&session_registry)),
        )
        .with_downloads(Arc::clone(&downloads)),
    );
    let exports = Arc::new(
        crate::export::Exports::new(Arc::clone(&store), media_bytes)
            .with_access(Arc::clone(&access_trait)),
    );
    let users_for_fixture = Arc::clone(&users);
    let store_for_hardware: Arc<dyn crate::vodengine::Engine> =
        Arc::new(FakeVodEngine) as Arc<dyn crate::vodengine::Engine>;
    let diagnostics = Arc::new(crate::admin::diagnostics::Diagnostics::new(
        Arc::new(moss_platform::logging::Memory::new()),
        db.db().clone(),
        "test".to_string(),
        Timestamp::now(),
    ));
    let passkeys_service = Arc::new(crate::accounts::passkeys::Service::new(
        db.db().clone(),
        Arc::clone(&users),
        Arc::new(crate::accounts::signin::SignIn::fixed(None, None)),
        Arc::new(Timestamp::now),
    ));
    let login_codes_service = Arc::new(crate::accounts::logincodes::Service::new(
        db.db().clone(),
        Arc::clone(&users),
        Arc::new(Timestamp::now),
    ));
    let deps = Deps {
        passkeys: passkeys_service,
        login_codes: login_codes_service,
        signin: Arc::new(crate::accounts::signin::SignIn::fixed(None, None)),
        oidc_clients: Arc::new(crate::accounts::oidc::clients::Clients::new(
            db.db().clone(),
            Arc::new(Timestamp::now),
        )),
        external: Arc::new(crate::accounts::external::Service::new(
            db.db().clone(),
            Arc::new(crate::accounts::signin::SignIn::fixed(None, None)),
            Arc::clone(&users),
            Arc::new(moss_platform::timestamp::Timestamp::now),
        )),
        playback: Some(playback),
        progress: Some(progress),
        activity: Some(activity),
        video: Some(video),
        downloads: Some(downloads),
        exports: Some(exports),
        db: db.db().clone(),
        users,
        auth: auth_service,
        preferences: prefs,
        catalog: Some(Arc::clone(&store)),
        still_fetcher: None,
        scheduler: Some(scheduler),
        metadata: Some(metadata),
        search: Some(search),
        admin_search: Some(admin_search),
        reindex: Some(Arc::new(crate::search::Starter::new(Arc::clone(
            &scheduler_holder,
        )))),
        strm: Some(Arc::new(crate::export::strm::Starter::new(
            Arc::new(crate::export::strm::Export::new(
                db.db().clone(),
                Arc::new(NoRoots),
                String::new(),
                crate::export::strm::Settings::default(),
            )),
            Arc::clone(&scheduler_holder),
        ))),
        access: Some(access_service),
        data_dir: String::new(),
        web_dir: String::new(),
        server_name: Arc::new(String::new) as Arc<dyn Fn() -> String + Send + Sync>,
        started_at: Timestamp::now(),
        metadata_providers: Arc::new(Vec::new),
        memory: None,
        settings: Some(Arc::new(crate::admin::settings::service::Service::new(
            config::Config::default(),
            Arc::new(crate::admin::settings::store::Store::new(db.db().clone())),
            None,
            crate::admin::settings::service::Options::default(),
        ))),
        metrics_history: Some(Arc::new(crate::admin::metricshistory::Ring::new())),
        fs: true,
        schedules: Some((
            Arc::new(moss_platform::schedules::Registry::new()),
            Arc::clone(&store) as Arc<dyn crate::scan::LibraryLister>,
        )),
        hardware_source: Some(Arc::new(FakeCapabilities(Arc::clone(&store_for_hardware)))
            as Arc<dyn crate::admin::hardware::Source>),
        streams_source: Some(Arc::new(crate::server::playback::SessionViews::new(
            Arc::clone(&session_registry),
            Arc::new(|id: String| {
                Box::pin(async move { Some(id) })
                    as crate::admin::streams::BoxFuture<'static, Option<String>>
            }),
        )) as Arc<dyn crate::admin::streams::Source>),
        streams_positions: Some(Arc::new(crate::server::playback::ProgressPositions::new(
            Arc::clone(&progress_store),
        )) as Arc<dyn crate::admin::streams::Positions>),
        useradmin: true,
        lounges: Some(crate::lounge::registry::Registry::new(
            Arc::new(crate::lounge::store::Store::new(db.db().clone())),
            Arc::new(crate::lounge::deps::fake::FakeDeps::default()),
            Arc::new(Timestamp::now),
            tokio_util::sync::CancellationToken::new(),
        )),
        accessadmin: true,
        libraries_busy: Some(Arc::new(NotBusy) as Arc<dyn crate::catalog::libraries::Busy>),
        libraries_invalidator: Some(
            Arc::new(IgnoreInvalidations) as Arc<dyn crate::catalog::libraries::Invalidator>
        ),
        library_scan_schedule: Some(Arc::new(|| "manual".to_string())),
        diagnostics: Some(Arc::clone(&diagnostics)),
        attributions: Vec::new(),
        segments: Some(Arc::new(crate::segments::http::Handler::new(
            db.db().clone(),
            None,
        ))),
        download_clients_changed: None,
        fast_start: Some(Arc::new(crate::acquisition::fast_start_http::Handler::new(
            Arc::new(crate::acquisition::fast_start::FastStart::new(
                db.db().clone(),
                Arc::clone(&progress_store),
                Arc::clone(&store),
                Some(Arc::clone(&access_trait)),
                Arc::clone(&thresholds),
            )),
            Arc::clone(&scheduler_holder),
        ))),
        poll_waker: crate::acquisition::poll::PollWaker::default(),
        background: moss_platform::background::Background::new(),
        usenet_health: Some(Arc::new(
            crate::acquisition::usenet_health::UsenetHealth::new(
                db.db().clone(),
                Arc::clone(&store),
                None,
                &moss_platform::background::Background::new(),
            ),
        )),
        requests: Some(Arc::new(crate::acquisition::requests::Requests::from_db(
            db.db().clone(),
            Arc::clone(&store),
            moss_platform::background::Background::new(),
            crate::acquisition::poll::PollWaker::default(),
        ))),
        issues: Some(Arc::new(crate::admin::issues::Service::new(
            crate::admin::issues::Store::new(db.db().clone()),
            Arc::clone(&diagnostics),
        ))),
        version: "test".to_string(),
        metrics: Arc::new(Registry::new()),
        tls: Arc::default(),
        trusted_proxies: Arc::new(moss_platform::http::client_addr::TrustedProxies::from_text(
            moss_platform::http::client_addr::DEFAULT_TRUSTED_PROXIES,
        )),
        scrape_access: Arc::new(moss_platform::metrics::scrape::ScrapeAccess::new(
            moss_platform::secrets::Secret::new(TEST_METRICS_TOKEN),
        )),
    };
    DepsFixture {
        deps,
        db,
        store: Arc::clone(&store_for_fixture),
        signer,
        sessions: session_registry,
        users: users_for_fixture,
    }
}

pub(super) async fn test_server(secure_cookie: bool) -> TestServer {
    test_server_with(secure_cookie, None).await
}

pub(super) async fn test_server_with(
    secure_cookie: bool,
    public_url: Option<config::publicurl::PublicUrl>,
) -> TestServer {
    test_server_with_oidc(secure_cookie, public_url, None).await
}

/// Like `test_server_with`, with an OpenID Connect provider when `oidc` is set.
pub(super) async fn test_server_with_oidc(
    secure_cookie: bool,
    public_url: Option<config::publicurl::PublicUrl>,
    oidc: Option<Arc<crate::accounts::oidc::Provider>>,
) -> TestServer {
    let db = dbtest::open_test_db().await;
    test_server_on(db, secure_cookie, public_url, oidc).await
}

/// Like `test_server_with_oidc`, over a test database the caller opened, so
/// a provider built on it shares the server's data.
pub(super) async fn test_server_on(
    db: dbtest::TestDb,
    secure_cookie: bool,
    public_url: Option<config::publicurl::PublicUrl>,
    oidc: Option<Arc<crate::accounts::oidc::Provider>>,
) -> TestServer {
    test_server_logging_to(
        db,
        secure_cookie,
        public_url,
        oidc,
        Arc::new(TracingRequestLog),
        Arc::new(Timestamp::now),
    )
}

/// A server whose sign-in clock is `now`, for tests of session ages.
pub(super) async fn test_server_at(
    public_url: Option<config::publicurl::PublicUrl>,
    now: users::Clock,
) -> TestServer {
    let db = dbtest::open_test_db().await;
    test_server_logging_to(
        db,
        false,
        public_url,
        None,
        Arc::new(TracingRequestLog),
        now,
    )
}

/// Like `test_server_on`, with `log` as the request log.
fn test_server_logging_to(
    db: dbtest::TestDb,
    secure_cookie: bool,
    public_url: Option<config::publicurl::PublicUrl>,
    oidc: Option<Arc<crate::accounts::oidc::Provider>>,
    log: Arc<dyn RequestLog>,
    now: users::Clock,
) -> TestServer {
    let users = Arc::new(users::Service::with_clock(
        users::Store::new(db.db().clone()),
        Arc::clone(&now),
    ));
    let access_service = Arc::new(access::Service::new(
        access::Store::new(db.db().clone()),
        Arc::clone(&users),
    ));
    let cfg = auth::Config {
        now: Arc::clone(&now),
        ..auth::Config::new(
            config::DEFAULT_AUTH_SESSION_TTL,
            config::DEFAULT_AUTH_SESSION_MAX_AGE,
            secure_cookie,
        )
    };
    let auth_service = Arc::new(auth::Service::new(Arc::clone(&users), cfg));
    let prefs = Arc::new(preferences::Handler::new(preferences::Store::new(
        db.db().clone(),
        None,
    )));
    let signin = Arc::new(crate::accounts::signin::SignIn::fixed(public_url, oidc));
    let passkeys_service = Arc::new(crate::accounts::passkeys::Service::new(
        db.db().clone(),
        Arc::clone(&users),
        Arc::clone(&signin),
        Arc::clone(&now),
    ));
    let login_codes_service = Arc::new(crate::accounts::logincodes::Service::new(
        db.db().clone(),
        Arc::clone(&users),
        Arc::new(Timestamp::now),
    ));
    let deps = Deps {
        passkeys: passkeys_service,
        login_codes: login_codes_service,
        signin: Arc::clone(&signin),
        oidc_clients: Arc::new(crate::accounts::oidc::clients::Clients::new(
            db.db().clone(),
            Arc::new(Timestamp::now),
        )),
        external: Arc::new(crate::accounts::external::Service::new(
            db.db().clone(),
            Arc::clone(&signin),
            Arc::clone(&users),
            Arc::new(moss_platform::timestamp::Timestamp::now),
        )),
        db: db.db().clone(),
        users: Arc::clone(&users),
        auth: auth_service,
        preferences: prefs,
        catalog: Some(Arc::new(crate::catalog::Store::new(db.db().clone()))),
        still_fetcher: None,
        scheduler: Some(test_scheduler(db.db().clone())),
        metadata: None,
        search: None,
        admin_search: None,
        reindex: None,
        strm: None,
        playback: None,
        progress: None,
        activity: None,
        video: None,
        downloads: None,
        exports: None,
        access: Some(Arc::clone(&access_service)),
        data_dir: String::new(),
        web_dir: String::new(),
        server_name: Arc::new(String::new) as Arc<dyn Fn() -> String + Send + Sync>,
        started_at: Timestamp::now(),
        metadata_providers: Arc::new(Vec::new),
        memory: None,
        settings: None,
        metrics_history: None,
        fs: false,
        schedules: None,
        hardware_source: None,
        streams_source: None,
        streams_positions: None,
        useradmin: false,
        lounges: None,
        accessadmin: false,
        libraries_busy: None,
        libraries_invalidator: None,
        library_scan_schedule: None,
        diagnostics: None,
        segments: None,
        attributions: Vec::new(),
        download_clients_changed: None,
        fast_start: None,
        requests: None,
        usenet_health: None,
        poll_waker: crate::acquisition::poll::PollWaker::default(),
        background: moss_platform::background::Background::new(),
        issues: None,
        version: "test".to_string(),
        metrics: Arc::new(Registry::new()),
        tls: Arc::default(),
        trusted_proxies: Arc::new(moss_platform::http::client_addr::TrustedProxies::from_text(
            moss_platform::http::client_addr::DEFAULT_TRUSTED_PROXIES,
        )),
        scrape_access: Arc::new(moss_platform::metrics::scrape::ScrapeAccess::new(
            moss_platform::secrets::Secret::new(TEST_METRICS_TOKEN),
        )),
    };
    let _ = access_service;
    TestServer {
        router: Server::new(deps).into_router_with(log),
        users,
        _db: db,
    }
}

pub(crate) struct TestResponse {
    pub(crate) status: u16,
    pub(crate) headers: http::HeaderMap,
    pub(crate) body: Vec<u8>,
}

impl TestResponse {
    pub(crate) fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }

    pub(super) fn header(&self, name: header::HeaderName) -> String {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    }

    pub(crate) fn error_code(&self) -> String {
        self.json()
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .to_string()
    }
}

impl TestServer {
    pub(crate) async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<&str>,
        bearer: Option<&str>,
        cookie: Option<&str>,
    ) -> TestResponse {
        let mut builder = Request::builder().method(method).uri(path);
        if body.is_some() {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
        }
        if let Some(token) = bearer {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(token) = cookie {
            builder = builder.header(header::COOKIE, format!("moss_session={token}"));
        }
        let request = builder
            .body(Body::from(body.unwrap_or_default().to_string()))
            .expect("request");
        self.send(request).await
    }

    /// Sends `request` as a connection from `peer` would, with
    /// `X-Forwarded-For: forwarded_for` when it is set.
    pub(crate) async fn send_from(
        &self,
        peer: &str,
        forwarded_for: Option<&str>,
        mut request: Request<Body>,
    ) -> TestResponse {
        request
            .extensions_mut()
            .insert(axum::extract::connect_info::ConnectInfo(
                peer.parse::<std::net::SocketAddr>().expect("peer"),
            ));
        if let Some(chain) = forwarded_for {
            request.headers_mut().insert(
                "x-forwarded-for",
                http::HeaderValue::from_str(chain).expect("header"),
            );
        }
        self.send(request).await
    }

    pub(crate) async fn send(&self, request: Request<Body>) -> TestResponse {
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("response");
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec();
        TestResponse {
            status,
            headers,
            body,
        }
    }

    pub(crate) async fn get(&self, path: &str, bearer: Option<&str>) -> TestResponse {
        self.call(Method::GET, path, None, bearer, None).await
    }

    pub(super) async fn login(&self, username: &str, password: &str) -> TestResponse {
        let body = format!(r#"{{"username":"{username}","password":"{password}"}}"#);
        self.call(Method::POST, "/api/v1/auth/login", Some(&body), None, None)
            .await
    }

    pub(crate) async fn create_user(&self, username: &str, admin: bool) -> users::User {
        self.users
            .create(username, "", "correct horse battery", admin)
            .await
            .expect("create user")
    }

    pub(crate) async fn token(&self, username: &str) -> String {
        let response = self.login(username, "correct horse battery").await;
        assert_eq!(response.status, 200, "login {username}");
        response.json()["token"]
            .as_str()
            .expect("token")
            .to_string()
    }
}

pub(super) fn session_cookie(response: &TestResponse) -> Option<String> {
    response
        .headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with("moss_session="))
        .map(|v| v.to_string())
}

// --- HTTP tests --------------------------------------------------------

#[tokio::test]
async fn spec_documents_agree_and_match_the_build() {
    let server = test_server(false).await;
    server.create_user("root", true).await;
    let token = server.token("root").await;

    let yaml_response = server.get("/openapi.yaml", Some(&token)).await;
    assert_eq!(yaml_response.status, 200);
    assert!(yaml_response
        .header(header::CONTENT_TYPE)
        .starts_with("application/yaml"));
    assert_eq!(yaml_response.header(header::CACHE_CONTROL), "no-cache");
    let disk = std::fs::read(SPEC_PATH).expect("read spec");
    assert_eq!(
        yaml_response.body, disk,
        "/openapi.yaml is not api/openapi.yaml byte for byte"
    );

    let json_response = server.get("/openapi.json", Some(&token)).await;
    assert_eq!(json_response.status, 200);
    assert!(json_response
        .header(header::CONTENT_TYPE)
        .starts_with("application/json"));
    let from_yaml: serde_yaml::Value =
        serde_yaml::from_slice(&yaml_response.body).expect("served YAML parses");
    let from_json: serde_json::Value =
        serde_json::from_slice(&json_response.body).expect("served JSON parses");
    let yaml_version = lookup(&from_yaml, &["info"]).and_then(|i| string_field(i, "version"));
    let json_version = from_json["info"]["version"].as_str();
    assert_eq!(yaml_version, Some(SPEC_VERSION));
    assert_eq!(json_version, Some(SPEC_VERSION));
    assert_eq!(
        from_json["paths"].as_object().map(|p| p.len()),
        from_yaml
            .as_mapping()
            .and_then(|m| m.get(serde_yaml::Value::String("paths".to_string())))
            .and_then(|p| p.as_mapping())
            .map(|p| p.len())
    );
}

#[tokio::test]
async fn spec_documents_are_admin_only() {
    let server = test_server(false).await;
    server.create_user("member", false).await;
    let member = server.token("member").await;
    for path in ["/openapi.yaml", "/openapi.json"] {
        let anonymous = server.get(path, None).await;
        assert_eq!(anonymous.status, 401, "{path}");
        assert_eq!(anonymous.error_code(), "unauthenticated");
        let user = server.get(path, Some(&member)).await;
        assert_eq!(user.status, 403, "{path}");
        assert_eq!(user.error_code(), "forbidden");
    }
}

#[tokio::test]
async fn login_sets_the_session_cookie_and_returns_the_user() {
    let server = test_server(false).await;
    let alice = server.create_user("alice", true).await;
    let response = server.login("alice", "correct horse battery").await;
    assert_eq!(response.status, 200);
    let body = response.json();
    let token = body["token"].as_str().expect("token");
    assert_eq!(token.len(), 43);
    assert_eq!(body["user"]["id"], alice.id);
    assert_eq!(body["user"]["username"], "alice");
    assert_eq!(body["user"]["is_admin"], true);
    assert!(body["expires_at"].as_str().expect("expires").ends_with('Z'));
    let cookie = session_cookie(&response).expect("session cookie");
    assert!(cookie.starts_with(&format!("moss_session={token}")));
    assert!(cookie.contains("; Path=/; Expires="));
    assert!(cookie.contains("; HttpOnly"));
    assert!(cookie.contains("; SameSite=Lax"));
    assert!(!cookie.contains("; Secure"));
}

#[tokio::test]
async fn login_cookie_secure_when_configured() {
    let server = test_server(true).await;
    server.create_user("alice", false).await;
    let response = server.login("alice", "correct horse battery").await;
    let cookie = session_cookie(&response).expect("cookie");
    assert!(cookie.contains("; Secure"));
}

#[tokio::test]
async fn login_failures_are_identical_and_limited() {
    // A fixed clock: the lock's time left is then exactly its length,
    // however long the password checks take.
    let server = test_server_at(None, Arc::new(|| Timestamp(1_772_600_767_000))).await;
    server.create_user("alice", false).await;
    let bob = server.create_user("bob", false).await;
    server
        .users
        .set_disabled(&bob.id, true)
        .await
        .expect("disable");

    let mut bodies = Vec::new();
    for (username, password) in [
        ("alice", "wrong password"),
        ("ghost", "correct horse battery"),
        ("bob", "correct horse battery"),
    ] {
        let response = server.login(username, password).await;
        assert_eq!(response.status, 401);
        assert_eq!(response.error_code(), "invalid_credentials");
        assert!(session_cookie(&response).is_none());
        // Each request has its own id; the rest of the body must match.
        let mut body = response.json();
        body["error"]
            .as_object_mut()
            .expect("error object")
            .remove("request_id");
        bodies.push(body);
    }
    assert_eq!(bodies[0], bodies[1]);
    assert_eq!(bodies[0], bodies[2]);

    // Ten failures lock the username: 429 with Go's Retry-After.
    for _ in 0..10 {
        let _ = server.login("alice", "wrong password").await;
    }
    let limited = server.login("alice", "correct horse battery").await;
    assert_eq!(limited.status, 429);
    assert_eq!(limited.error_code(), "too_many_attempts");
    assert_eq!(limited.header(header::RETRY_AFTER), "60");
}

fn login_request(username: &str, password: &str) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(format!(
            r#"{{"username":"{username}","password":"{password}"}}"#
        )))
        .expect("request")
}

#[tokio::test]
async fn clients_behind_one_trusted_proxy_have_their_own_address_limit() {
    let server = test_server(false).await;
    server.create_user("alice", false).await;
    for n in 0..30 {
        let response = server
            .send_from(
                "127.0.0.1:40000",
                Some("203.0.113.9"),
                login_request(&format!("guess{n}"), "wrong password"),
            )
            .await;
        assert_eq!(response.status, 401, "guess {n}");
    }
    let limited = server
        .send_from(
            "127.0.0.1:40000",
            Some("203.0.113.9"),
            login_request("alice", "correct horse battery"),
        )
        .await;
    assert_eq!(limited.status, 429);
    assert_eq!(limited.error_code(), "too_many_attempts");
    let other = server
        .send_from(
            "127.0.0.1:40000",
            Some("198.51.100.4"),
            login_request("alice", "correct horse battery"),
        )
        .await;
    assert_eq!(
        other.status,
        200,
        "{}",
        String::from_utf8_lossy(&other.body)
    );
    let spoofed = server
        .send_from(
            "203.0.113.9:5555",
            Some("192.0.2.1"),
            login_request("alice", "correct horse battery"),
        )
        .await;
    assert_eq!(
        spoofed.status, 429,
        "a direct client cannot pick its address"
    );
}

#[tokio::test]
async fn login_bad_json() {
    let server = test_server(false).await;
    let response = server
        .call(Method::POST, "/api/v1/auth/login", Some("{"), None, None)
        .await;
    assert_eq!(response.status, 400);
    assert_eq!(response.error_code(), "invalid_json");
    let unknown = server
        .call(
            Method::POST,
            "/api/v1/auth/login",
            Some(r#"{"username":"a","password":"b","extra":1}"#),
            None,
            None,
        )
        .await;
    assert_eq!(unknown.status, 400);
    assert_eq!(unknown.error_code(), "invalid_json");
}

#[tokio::test]
async fn me_without_session() {
    let server = test_server(false).await;
    let anonymous = server.get("/api/v1/auth/me", None).await;
    assert_eq!(anonymous.status, 401);
    assert_eq!(anonymous.error_code(), "unauthenticated");
    let alice = server.create_user("alice", false).await;
    let token = server.token("alice").await;
    let me = server.get("/api/v1/auth/me", Some(&token)).await;
    assert_eq!(me.status, 200);
    assert_eq!(me.json()["id"], alice.id);
    assert_eq!(me.json()["is_admin"], false);
}

#[tokio::test]
async fn bearer_and_cookie_both_work() {
    let server = test_server(false).await;
    server.create_user("alice", false).await;
    let token = server.token("alice").await;
    let by_bearer = server.get("/api/v1/auth/me", Some(&token)).await;
    assert_eq!(by_bearer.status, 200);
    let by_cookie = server
        .call(Method::GET, "/api/v1/auth/me", None, None, Some(&token))
        .await;
    assert_eq!(by_cookie.status, 200);
    // A malformed Bearer header is not retried against the cookie.
    let both = server
        .call(
            Method::GET,
            "/api/v1/auth/me",
            None,
            Some("not-bearer"),
            Some(&token),
        )
        .await;
    assert_eq!(both.status, 401);
}

#[tokio::test]
async fn logout_revokes_and_clears_the_cookie() {
    let server = test_server(false).await;
    server.create_user("alice", false).await;
    let token = server.token("alice").await;
    let response = server
        .call(
            Method::POST,
            "/api/v1/auth/logout",
            None,
            Some(&token),
            None,
        )
        .await;
    assert_eq!(response.status, 204);
    let cookie = session_cookie(&response).expect("cleared cookie");
    assert!(cookie.contains("Max-Age=0"));
    assert_eq!(
        server.get("/api/v1/auth/me", Some(&token)).await.status,
        401
    );
    let anonymous = server
        .call(Method::POST, "/api/v1/auth/logout", None, None, None)
        .await;
    assert_eq!(anonymous.status, 204);
}

#[tokio::test]
async fn password_change_keeps_this_session() {
    let server = test_server(false).await;
    server.create_user("alice", false).await;
    let token = server.token("alice").await;
    let other = server.token("alice").await;
    let wrong = server
        .call(
            Method::POST,
            "/api/v1/auth/password",
            Some(r#"{"current_password":"nope","new_password":"another long password"}"#),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(wrong.status, 401);
    assert_eq!(wrong.error_code(), "invalid_credentials");
    let short = server
        .call(
            Method::POST,
            "/api/v1/auth/password",
            Some(r#"{"current_password":"correct horse battery","new_password":"short"}"#),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(short.status, 400);
    assert_eq!(short.error_code(), "invalid_password");
    let ok = server
        .call(
            Method::POST,
            "/api/v1/auth/password",
            Some(
                r#"{"current_password":"correct horse battery","new_password":"another long password"}"#,
            ),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(ok.status, 204);
    assert_eq!(
        server.get("/api/v1/auth/me", Some(&token)).await.status,
        200
    );
    assert_eq!(
        server.get("/api/v1/auth/me", Some(&other)).await.status,
        401
    );
    assert_eq!(
        server.login("alice", "another long password").await.status,
        200
    );
}

#[tokio::test]
async fn setup_over_http() {
    let server = test_server(false).await;
    let state = server.get("/api/v1/auth/setup", None).await;
    assert_eq!(state.status, 200);
    assert_eq!(state.json()["needs_setup"], true);

    let ok = server
        .call(
            Method::POST,
            "/api/v1/auth/setup",
            Some(
                r#"{"username":"admin","display_name":"Admin","password":"correct horse battery"}"#,
            ),
            None,
            None,
        )
        .await;
    assert_eq!(ok.status, 200);
    let body = ok.json();
    let token = body["token"].as_str().expect("token").to_string();
    assert_eq!(body["user"]["is_admin"], true);
    assert!(session_cookie(&ok).is_some());
    assert_eq!(
        server.get("/api/v1/auth/me", Some(&token)).await.status,
        200
    );
    assert_eq!(
        server.get("/api/v1/auth/setup", None).await.json()["needs_setup"],
        false
    );

    let second = server
        .call(
            Method::POST,
            "/api/v1/auth/setup",
            Some(r#"{"username":"second","display_name":"","password":"correct horse battery"}"#),
            None,
            None,
        )
        .await;
    assert_eq!(second.status, 409);
    assert_eq!(second.error_code(), "already_set_up");
}

#[tokio::test]
async fn preferences_are_wired_to_the_user() {
    let server = test_server(false).await;
    server.create_user("alice", false).await;
    let token = server.token("alice").await;
    let path = "/api/v1/me/preferences/subtitle-style";
    let missing = server.get(path, Some(&token)).await;
    assert_eq!(missing.status, 404);
    assert_eq!(missing.error_code(), "no_preference");
    let put = server
        .call(
            Method::PUT,
            path,
            Some(r#"{"value":{"version":1,"preset":"cinema"}}"#),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(put.status, 200);
    assert_eq!(put.json()["value"]["preset"], "cinema");
    let settings = server.get("/api/v1/me/settings", Some(&token)).await;
    assert_eq!(settings.status, 200);
    assert_eq!(settings.json()["items"].as_array().expect("items").len(), 5);
    let anonymous = server.get(path, None).await;
    assert_eq!(anonymous.status, 401);
}

#[tokio::test]
async fn api_fallback_and_unknown_routes() {
    let server = test_server(false).await;
    let fallback = server.get("/api/v1/nope", None).await;
    assert_eq!(fallback.status, 404);
    assert_eq!(fallback.error_code(), "not_found");
    assert_eq!(fallback.json()["error"]["message"], "no such endpoint");
    // Outside /api/, Go's mux answers its own 404 page.
    let unknown = server.get("/nope", None).await;
    assert_eq!(unknown.status, 404);
    assert_eq!(
        String::from_utf8_lossy(&unknown.body),
        "404 page not found\n"
    );
    assert_eq!(unknown.header(header::X_CONTENT_TYPE_OPTIONS), "nosniff");
    // A known path with the wrong method is 405 with Allow.
    let wrong_method = server
        .call(Method::POST, "/healthz", Some("{}"), None, None)
        .await;
    assert_eq!(wrong_method.status, 405);
    assert!(wrong_method.header(header::ALLOW).contains("GET"));

    // Every answer carries a request id: the JSON one in the body too, the
    // plain-text 404 and 405 in the header only.
    let request_id = header::HeaderName::from_static("x-request-id");
    let id = fallback.header(request_id.clone());
    assert_eq!(id.len(), 32, "{id:?}");
    assert_eq!(fallback.json()["error"]["request_id"], id.as_str());
    assert_eq!(
        fallback.json()["error"]["details"],
        serde_json::json!({"resource": "endpoint"})
    );
    for plain in [&unknown, &wrong_method] {
        assert_eq!(plain.header(request_id.clone()).len(), 32);
    }
    // A wrong method under /api/ is the JSON 404, not a 405.
    let api_wrong_method = server
        .call(Method::DELETE, "/api/v1/server", None, None, None)
        .await;
    assert_eq!(api_wrong_method.status, 404);
    assert_eq!(api_wrong_method.error_code(), "not_found");
}

#[tokio::test]
async fn health() {
    let server = test_server(false).await;
    let health = server.get("/healthz", None).await;
    assert_eq!(health.status, 200);
    assert_eq!(health.json()["status"], "ok");
    // A database that is gone answers 503, not a stale 200.
    server._db.db().close().await;
    let health = server.get("/healthz", None).await;
    assert_eq!(health.status, 503, "healthz with a closed database");
    assert_eq!(health.error_code(), "unhealthy");
}

#[tokio::test]
async fn server_info_needs_no_sign_in() {
    let server = test_server(false).await;
    // Signed out, the server still answers: this is the public info the client
    // reads before it asks the user to sign in.
    let info = server.get("/api/v1/server", None).await;
    assert_eq!(info.status, 200, "{}", String::from_utf8_lossy(&info.body));
    assert_eq!(info.json()["name"], "");
    assert_eq!(info.json()["version"], "test");
    assert_eq!(info.json()["spec_version"], SPEC_VERSION);
    assert_eq!(
        info.json()["signin"]["methods"],
        serde_json::json!(["password"])
    );
    assert_eq!(info.json()["oidc_provider"], false);
    assert_eq!(
        info.json().as_object().expect("object").len(),
        6,
        "want exactly name, version, spec_version, signin, oidc_provider and attributions: {}",
        String::from_utf8_lossy(&info.body)
    );
}

#[tokio::test]
async fn server_info_reports_public_url_features() {
    let url = config::publicurl::PublicUrl::parse("https://media.example.com").unwrap();
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dbtest::open_test_db().await;
    let provider = crate::accounts::oidc::Provider::open(
        db.db().clone(),
        dir.path(),
        &url,
        Arc::new(Timestamp::now),
    )
    .await
    .expect("provider");
    let server = test_server_on(db, false, Some(url), Some(Arc::new(provider))).await;
    let info = server.get("/api/v1/server", None).await;
    assert_eq!(info.status, 200, "{}", String::from_utf8_lossy(&info.body));
    assert_eq!(
        info.json()["signin"]["methods"],
        serde_json::json!(["passkey", "password"])
    );
    assert_eq!(info.json()["oidc_provider"], true);
}

// --- the rest of internal/server, ported ---------------------------------

impl TestServer {
    /// A bearer token for a fresh administrator.
    async fn admin(&self) -> String {
        self.create_user("admin", true).await;
        self.token("admin").await
    }
}

#[tokio::test]
async fn auth_flow() {
    let server = test_server(false).await;
    server.create_user("alice", false).await;

    let login = server.login("alice", "correct horse battery").await;
    assert_eq!(
        login.status,
        200,
        "{}",
        String::from_utf8_lossy(&login.body)
    );
    let token = login.json()["token"].as_str().expect("token").to_string();
    assert!(!token.is_empty());

    let me = server.get("/api/v1/auth/me", Some(&token)).await;
    assert_eq!(me.status, 200);
    assert_eq!(me.json()["username"], "alice");
}

#[tokio::test]
async fn self_service_password_change() {
    let server = test_server(false).await;
    server.create_user("carol", false).await;
    let current = server.token("carol").await;
    let other = server.token("carol").await;

    let wrong = server
        .call(
            Method::POST,
            "/api/v1/auth/password",
            Some(r#"{"current_password":"wrong password here","new_password":"a fresh long password"}"#),
            Some(&current),
            None,
        )
        .await;
    assert_eq!(
        wrong.status,
        401,
        "{}",
        String::from_utf8_lossy(&wrong.body)
    );
    assert_eq!(wrong.error_code(), "invalid_credentials");

    let short = server
        .call(
            Method::POST,
            "/api/v1/auth/password",
            Some(r#"{"current_password":"correct horse battery","new_password":"short"}"#),
            Some(&current),
            None,
        )
        .await;
    assert_eq!(short.status, 400);

    let changed = server
        .call(
            Method::POST,
            "/api/v1/auth/password",
            Some(r#"{"current_password":"correct horse battery","new_password":"a fresh long password"}"#),
            Some(&current),
            None,
        )
        .await;
    assert_eq!(changed.status, 204);
    assert_eq!(
        server.get("/api/v1/auth/me", Some(&current)).await.status,
        200
    );
    assert_eq!(
        server.get("/api/v1/auth/me", Some(&other)).await.status,
        401
    );
    assert_eq!(
        server
            .call(
                Method::POST,
                "/api/v1/auth/password",
                Some("{}"),
                None,
                None
            )
            .await
            .status,
        401
    );
}

#[tokio::test]
async fn unknown_api_paths_are_json() {
    let server = test_server(false).await;
    for (method, path) in [
        (Method::GET, "/api/v1/nope"),
        (Method::GET, "/api/"),
        (Method::DELETE, "/api/v1/libraries"),
        (Method::GET, "/api/v2/libraries"),
    ] {
        let response = server.call(method.clone(), path, None, None, None).await;
        assert_eq!(response.status, 404, "{method} {path}");
        assert_eq!(response.error_code(), "not_found", "{method} {path}");
        assert_eq!(
            response.header(header::CONTENT_TYPE),
            "application/json",
            "{method} {path}"
        );
    }
}

#[tokio::test]
async fn create_and_read_libraries() {
    let server = test_server(false).await;
    let token = server.admin().await;
    let root = tempfile::tempdir().expect("root");
    let root_path = root.path().to_string_lossy().to_string();

    // A file where a folder is needed is invalid too.
    let file = root.path().join("a-file");
    std::fs::write(&file, b"").expect("file");
    let missing = root.path().join("nope");

    let invalid: Vec<(&str, String, &str, u16)> = vec![
        ("not json", "{".to_string(), "invalid_json", 400),
        (
            "unknown field",
            format!(r#"{{"name":"x","kind":"movies","root_path":"{root_path}","colour":"red"}}"#),
            "invalid_json",
            400,
        ),
        (
            "empty name",
            format!(r#"{{"name":"  ","kind":"movies","root_path":"{root_path}"}}"#),
            "invalid_name",
            400,
        ),
        (
            "long name",
            format!(
                r#"{{"name":"{}","kind":"movies","root_path":"{root_path}"}}"#,
                "n".repeat(201)
            ),
            "invalid_name",
            400,
        ),
        (
            "missing kind",
            format!(r#"{{"name":"x","root_path":"{root_path}"}}"#),
            "invalid_kind",
            400,
        ),
        (
            "unknown kind",
            format!(r#"{{"name":"x","kind":"music","root_path":"{root_path}"}}"#),
            "invalid_kind",
            400,
        ),
        (
            "scan interval",
            format!(
                r#"{{"name":"x","kind":"movies","root_path":"{root_path}","scan_interval_s":30}}"#
            ),
            "invalid_scan_interval",
            400,
        ),
        (
            "relative path",
            r#"{"name":"x","kind":"movies","root_path":"media/films"}"#.to_string(),
            "invalid_root_path",
            400,
        ),
        (
            "missing directory",
            format!(
                r#"{{"name":"x","kind":"movies","root_path":"{}"}}"#,
                missing.to_string_lossy()
            ),
            "invalid_root_path",
            400,
        ),
        (
            "a file, not a directory",
            format!(
                r#"{{"name":"x","kind":"movies","root_path":"{}"}}"#,
                file.to_string_lossy()
            ),
            "invalid_root_path",
            400,
        ),
    ];
    for (name, body, code, status) in invalid {
        let response = server
            .call(
                Method::POST,
                "/api/v1/libraries",
                Some(&body),
                Some(&token),
                None,
            )
            .await;
        assert_eq!(
            (response.status, response.error_code().as_str()),
            (status, code),
            "{name}: {}",
            String::from_utf8_lossy(&response.body)
        );
    }
    let list = server.get("/api/v1/libraries", Some(&token)).await;
    assert_eq!(
        list.json()["items"].as_array().expect("items").len(),
        0,
        "a rejected request created a library"
    );

    let create = server
        .call(
            Method::POST,
            "/api/v1/libraries",
            Some(&format!(
                r#"{{"name":" Films ","kind":"movies","root_path":"{root_path}/"}}"#
            )),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(
        create.status,
        201,
        "{}",
        String::from_utf8_lossy(&create.body)
    );
    let created = create.json();
    let id = created["id"].as_str().expect("id").to_string();
    assert!(!id.is_empty());
    assert_eq!(
        create.header(header::LOCATION),
        format!("/api/v1/libraries/{id}")
    );
    assert_eq!(created["name"], "Films");
    assert_eq!(created["kind"], "movies");
    assert_eq!(created["storage_type"], "local");
    assert_eq!(
        created["root_path"],
        std::path::Path::new(&root_path)
            .to_string_lossy()
            .to_string()
    );
    assert!(created["created_at"]
        .as_str()
        .is_some_and(|s| !s.is_empty()));
    assert!(
        created.get("last_scan_at").is_none(),
        "a never-scanned library reports last_scan_at"
    );

    let get = server
        .get(&format!("/api/v1/libraries/{id}"), Some(&token))
        .await;
    assert_eq!(get.status, 200);
    assert_eq!(get.json()["id"], id);
    let list = server.get("/api/v1/libraries", Some(&token)).await;
    assert_eq!(list.json()["items"].as_array().expect("items").len(), 1);
    let missing = server.get("/api/v1/libraries/nope", Some(&token)).await;
    assert_eq!(missing.status, 404);
    assert_eq!(missing.error_code(), "not_found");

    // The same directory cannot be indexed twice, however it is spelled.
    for path in [
        root_path.clone(),
        format!("{root_path}/"),
        root.path()
            .join("sub")
            .join("..")
            .to_string_lossy()
            .to_string(),
    ] {
        let response = server
            .call(
                Method::POST,
                "/api/v1/libraries",
                Some(&format!(
                    r#"{{"name":"Again","kind":"movies","root_path":"{path}"}}"#
                )),
                Some(&token),
                None,
            )
            .await;
        assert_eq!(response.status, 409, "duplicate root {path}");
        assert_eq!(response.error_code(), "library_exists");
        assert_eq!(response.json()["error"]["details"]["library_id"], id);
    }
}

/// Records the internal errors the server reports through its request log.
#[derive(Default)]
struct InternalErrors(std::sync::Mutex<Vec<(String, String, String)>>);

impl RequestLog for InternalErrors {
    fn api_request(
        &self,
        _ids: &RequestId,
        _method: &str,
        _path: &str,
        _status: u16,
        _code: Option<&str>,
        _duration_ms: i64,
    ) {
    }

    fn handler_panic(&self, _ids: &RequestId, _method: &str, _path: &str, _panic: &str) {}

    fn internal_error(&self, _ids: &RequestId, method: &str, path: &str, cause: &str) {
        self.0.lock().expect("internal errors").push((
            method.to_string(),
            path.to_string(),
            cause.to_string(),
        ));
    }
}

/// The client gets a bare "internal error"; the cause goes to the request
/// log. The request log is given to the server, not read back from a
/// `tracing` subscriber: a scoped subscriber shares the process-wide
/// callsite cache with every other test thread, so it can miss events.
#[tokio::test]
async fn internal_errors_do_not_leak() {
    let log = Arc::new(InternalErrors::default());
    let db = dbtest::open_test_db().await;
    let server = test_server_logging_to(
        db,
        false,
        None,
        None,
        Arc::clone(&log) as _,
        Arc::new(Timestamp::now),
    );
    let token = server.admin().await;

    server._db.db().close().await; // every store call now fails with a driver error
    let response = server.get("/api/v1/libraries", Some(&token)).await;
    assert_eq!(response.status, 500);
    assert_eq!(response.error_code(), "internal");
    assert_eq!(response.json()["error"]["message"], "internal error");
    let logged = log.0.lock().expect("internal errors").clone();
    assert_eq!(logged.len(), 1, "{logged:?}");
    let (method, path, cause) = &logged[0];
    assert_eq!(
        (method.as_str(), path.as_str()),
        ("GET", "/api/v1/libraries")
    );
    assert!(!cause.is_empty() && cause != "internal error", "{cause}");
    let body = String::from_utf8_lossy(&response.body);
    assert!(!body.contains(cause.as_str()), "the cause leaked: {body}");
}

#[tokio::test]
async fn metrics_endpoint() {
    let server = test_server(false).await;
    let token = server.admin().await;
    server.get("/healthz", None).await;
    server.get("/healthz", None).await;
    server.get("/api/v1/libraries", Some(&token)).await;
    server.get("/api/v1/libraries/nope", Some(&token)).await;

    let metrics = server.get("/metrics", Some(&token)).await;
    assert_eq!(metrics.status, 200);
    assert_eq!(
        metrics.header(header::CONTENT_TYPE),
        "text/plain; version=0.0.4; charset=utf-8"
    );
    let out = String::from_utf8_lossy(&metrics.body).to_string();
    for want in [
        r#"kownip_http_requests_total{method="GET",route="GET /healthz",code="200"} 2"#,
        r#"kownip_http_requests_total{method="GET",route="GET /api/v1/libraries",code="200"} 1"#,
        r#"kownip_http_requests_total{method="GET",route="GET /api/v1/libraries/{id}",code="404"} 1"#,
        r#"kownip_http_request_duration_seconds_count{route="GET /healthz"} 2"#,
        r#"# TYPE kownip_http_request_duration_seconds histogram"#,
        // The scrape itself is in flight, so the gauge reads 1 here.
        r#"kownip_http_requests_in_flight 1"#,
    ] {
        assert!(
            out.contains(&format!("{want}\n")),
            "missing {want:?} in:\n{out}"
        );
    }
    // Ids are never label values: the pattern is recorded, not the path.
    assert!(
        !out.contains("libraries/nope"),
        "a raw path leaked into the exposition:\n{out}"
    );
}

fn metrics_request(bearer: Option<&str>) -> Request<Body> {
    let mut request = Request::builder().uri("/metrics");
    if let Some(token) = bearer {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    request.body(Body::empty()).unwrap()
}

#[tokio::test]
async fn metrics_are_for_admins_the_token_and_this_computer() {
    let server = test_server(false).await;
    let admin = server.admin().await;
    server.create_user("viewer", false).await;
    let user = server.token("viewer").await;
    let public = "203.0.113.9:5555";

    let anonymous = server.send_from(public, None, metrics_request(None)).await;
    assert_eq!(anonymous.status, 404);
    assert_eq!(anonymous.error_code(), "not_found");
    let wrong = server
        .send_from(public, None, metrics_request(Some("not-the-token")))
        .await;
    assert_eq!(wrong.status, 404);
    let signed_in = server
        .send_from(public, None, metrics_request(Some(&user)))
        .await;
    assert_eq!(signed_in.status, 404, "a user who is not an admin");

    let right = server
        .send_from(public, None, metrics_request(Some(TEST_METRICS_TOKEN)))
        .await;
    assert_eq!(right.status, 200);
    let local = server
        .send_from("127.0.0.1:40000", None, metrics_request(None))
        .await;
    assert_eq!(local.status, 200);
    let as_admin = server
        .send_from(public, None, metrics_request(Some(&admin)))
        .await;
    assert_eq!(as_admin.status, 200);

    let proxied = server
        .send_from(
            "127.0.0.1:40000",
            Some("203.0.113.9"),
            metrics_request(None),
        )
        .await;
    assert_eq!(
        proxied.status, 404,
        "a public client behind the trusted proxy"
    );
}

#[tokio::test]
async fn routes_stay_inside_reserved_prefixes() {
    let fixture = test_deps().await;
    let server = Server::new(fixture.deps);
    for route in server.routes() {
        let path = match route.split_once(' ') {
            Some((_, after)) => after.to_string(),
            None => route.clone(),
        };
        assert!(
            path.starts_with("/api/")
                || path.starts_with("/video/")
                || path.starts_with("/x/")
                || path == "/dav"
                || path.starts_with("/dav/")
                || path.starts_with("/images/")
                || path == "/healthz"
                || path == "/metrics"
                || path == "/openapi.yaml"
                || path == "/openapi.json"
                || path.starts_with("/.well-known/")
                || path.starts_with("/oidc/")
                || path.starts_with("/auth/"),
            "route {route:?} is outside /api/, /video/, /x/, /dav/, /images/, /.well-known/, /oidc/, \
             /auth/, /healthz, /metrics and the spec documents"
        );
    }
}

/// Answers every `/video/` request with the path vod was handed, so a test can
/// see that the mount stripped `/video` and the token.
struct FakeVodEngine;

#[async_trait::async_trait]
impl crate::vodengine::Engine for FakeVodEngine {
    async fn serve(&self, request: crate::vodengine::VodRequest) -> crate::vodengine::VodResponse {
        crate::vodengine::VodResponse {
            status: 200,
            body: format!("video:{}", request.path).into_bytes(),
            ..crate::vodengine::VodResponse::default()
        }
    }

    async fn probe(
        &self,
        _id: &str,
        _cancel: &tokio_util::sync::CancellationToken,
    ) -> crate::vodengine::Result<crate::vodengine::MediaInfo> {
        Err(crate::vodengine::Error::new("not used"))
    }

    async fn capabilities(&self) -> crate::vodengine::Capabilities {
        crate::vodengine::SyncEngine::capabilities(self)
    }

    async fn can_serve(
        &self,
        info: &crate::vodengine::MediaInfo,
        target: &crate::vodengine::Target,
    ) -> crate::vodengine::Result<crate::vodengine::Verdict> {
        crate::vodengine::SyncEngine::can_serve(self, info, target)
    }

    async fn location(
        &self,
        id: &str,
        target: &crate::vodengine::Target,
    ) -> crate::vodengine::Result<String> {
        crate::vodengine::SyncEngine::location(self, id, target)
    }

    async fn with_engine(
        &self,
        task: crate::vodengine::EngineTask,
    ) -> crate::vodengine::Result<crate::vodengine::TaskOutput> {
        // The fake's answers are plain data, so its one hop is the calling
        // thread's.
        Ok(task(self))
    }

    async fn invalidate(&self, _id: &str) {}

    async fn set_hardware(
        &self,
        _settings: &crate::vodengine::HWSettings,
    ) -> crate::vodengine::Result<()> {
        Ok(())
    }

    async fn close(&self) -> crate::vodengine::Result<()> {
        Ok(())
    }
}

impl crate::vodengine::SyncEngine for FakeVodEngine {
    fn capabilities(&self) -> crate::vodengine::Capabilities {
        let mut caps = crate::vodengine::Capabilities::default();
        caps.entries.push(crate::vodengine::CapabilityEntry {
            target: crate::vodengine::Target::new("hls", "fmp4"),
            codec: "h264".to_string(),
            mode: "remux".to_string(),
        });
        caps
    }

    fn can_serve(
        &self,
        _info: &crate::vodengine::MediaInfo,
        _target: &crate::vodengine::Target,
    ) -> crate::vodengine::Result<crate::vodengine::Verdict> {
        Ok(crate::vodengine::Verdict {
            ok: true,
            mode: "remux".to_string(),
            ..crate::vodengine::Verdict::default()
        })
    }

    fn location(
        &self,
        id: &str,
        _target: &crate::vodengine::Target,
    ) -> crate::vodengine::Result<String> {
        Ok(format!("hls/{id}/master.m3u8"))
    }
}

// --- step 7: playback, progress, activity and /video/ -------------------

/// The playback session registry the server's routes feed.
#[tokio::test]
async fn activity_endpoint() {
    let fixture = test_deps().await;
    let server = from_deps(fixture.deps, Arc::clone(&fixture.users), fixture.db);
    server.create_user("root", true).await;
    let token = server.token("root").await;

    let response = server.get("/api/v1/activity", Some(&token)).await;
    assert_eq!(response.status, 200, "activity = {:?}", response.json());
    assert_eq!(response.header(header::CONTENT_TYPE), "application/json");
    let body = response.json();
    assert_eq!(body["items"].as_array().map(Vec::len), Some(0));
    assert_eq!(body["dropped"], 0);

    let bad = server.get("/api/v1/activity?limit=0", Some(&token)).await;
    assert_eq!(bad.status, 400);
    assert_eq!(bad.error_code(), "invalid_limit");
}

#[tokio::test]
async fn video_is_mounted_without_its_prefix() {
    let fixture = test_deps().await;
    let signer = Arc::clone(&fixture.signer);
    let server = from_deps(fixture.deps, Arc::clone(&fixture.users), fixture.db);
    let token = signer.issue(
        "abc",
        moss_platform::timestamp::HOUR,
        moss_platform::timestamp::Timestamp::now(),
    );
    let response = server
        .get(&format!("/video/{token}/hls/abc/master.m3u8"), None)
        .await;
    assert_eq!(response.status, 200);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "video:/hls/abc/master.m3u8",
        "vod saw the path without /video and the token"
    );
    // Media requests skip the request id: there are many per playback.
    assert!(response.headers.get("x-request-id").is_none());
}

/// `/video` answers only to a valid signed token for the file in the path.
#[tokio::test]
async fn video_requires_a_signed_link() {
    let fixture = test_deps().await;
    let signer = Arc::clone(&fixture.signer);
    let server = from_deps(fixture.deps, Arc::clone(&fixture.users), fixture.db);
    let valid = signer.issue(
        "abc",
        moss_platform::timestamp::HOUR,
        moss_platform::timestamp::Timestamp::now(),
    );
    let expired = signer.issue(
        "abc",
        moss_platform::timestamp::HOUR,
        moss_platform::timestamp::Timestamp(
            moss_platform::timestamp::Timestamp::now().0 - 2 * 3_600_000,
        ),
    );
    for (name, path, want) in [
        ("no token", "/video/".to_string(), 404),
        (
            "unsigned path",
            "/video/hls/abc/master.m3u8".to_string(),
            401,
        ),
        (
            "garbage token",
            "/video/not-a-token/hls/abc/master.m3u8".to_string(),
            401,
        ),
        (
            "expired token",
            format!("/video/{expired}/hls/abc/master.m3u8"),
            401,
        ),
        (
            "token for another file",
            format!("/video/{valid}/hls/other/master.m3u8"),
            403,
        ),
        (
            "valid token",
            format!("/video/{valid}/hls/abc/master.m3u8"),
            200,
        ),
    ] {
        let response = server.get(&path, None).await;
        assert_eq!(response.status, want, "{name}: GET {path}");
    }
}

#[tokio::test]
async fn library_patch_delete_and_progress() {
    let fixture = test_deps().await;
    let store = Arc::clone(&fixture.store);
    let db = fixture.deps.db.clone();
    let server = from_deps(fixture.deps, Arc::clone(&fixture.users), fixture.db);
    server.create_user("root", true).await;
    let token = server.token("root").await;

    let root = tempfile::tempdir().expect("temp dir");
    let body = format!(
        r#"{{"name":"Films","kind":"movies","root_path":{}}}"#,
        serde_json::to_string(root.path().to_str().expect("path")).expect("json")
    );
    let created = server
        .call(
            Method::POST,
            "/api/v1/libraries",
            Some(&body),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(created.status, 201, "{:?}", created.json());
    let id = created.json()["id"].as_str().expect("id").to_string();

    let patched = server
        .call(
            Method::PATCH,
            &format!("/api/v1/libraries/{id}"),
            Some(r#"{"name":"Movies","scan_interval_s":3600}"#),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(patched.status, 200, "{:?}", patched.json());
    assert_eq!(patched.json()["name"], "Movies");
    assert_eq!(patched.json()["scan_interval_s"], 3600);

    let mut movie = crate::catalog::Movie {
        library_id: id.clone(),
        title: "Dune".to_string(),
        sort_title: "Dune".to_string(),
        ..crate::catalog::Movie::default()
    };
    store.create_movie(&mut movie).await.expect("movie");
    let put = server
        .call(
            Method::PUT,
            &format!("/api/v1/items/{}/progress", movie.id),
            Some(r#"{"position_ms":60000,"duration_ms":600000}"#),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(put.status, 200, "{:?}", put.json());
    assert_eq!(put.json()["position_ms"], 60000);

    let continued = server.get("/api/v1/continue-watching", Some(&token)).await;
    assert_eq!(continued.status, 200);
    assert_eq!(
        continued.json()["items"].as_array().map(Vec::len),
        Some(1),
        "{:?}",
        continued.json()
    );

    // The delete half drives the folder-removal path through the app's busy
    // check and cache invalidation; the port's route table supplies both.
    let deleted = server
        .call(
            Method::DELETE,
            &format!("/api/v1/libraries/{id}"),
            None,
            Some(&token),
            None,
        )
        .await;
    assert_eq!(deleted.status, 204, "{:?}", deleted.json());
    let after = server
        .get(&format!("/api/v1/libraries/{id}"), Some(&token))
        .await;
    assert_eq!(after.status, 404, "deleted library still readable");
    let row = db
        .query("SELECT COUNT(*) AS n FROM watch_progress")
        .fetch_one(&db)
        .await
        .expect("count");
    assert_eq!(
        row.get::<i64>("n").expect("n"),
        0,
        "the library delete leaves watch_progress rows"
    );
}

/// Text that HTML and old JavaScript parsers treat specially reaches a client
/// unchanged.
#[tokio::test]
async fn special_characters_in_a_title_survive_the_response() {
    const TITLE: &str = "Dune <b>&</b> \"Two\" \u{2028}\u{1f600}";
    let fixture = test_deps().await;
    let store = Arc::clone(&fixture.store);
    let server = from_deps(fixture.deps, Arc::clone(&fixture.users), fixture.db);
    server.create_user("root", true).await;
    let token = server.token("root").await;

    let mut library = crate::catalog::Library {
        name: "Films".to_string(),
        kind: crate::catalog::KIND_MOVIES.to_string(),
        storage_type: "local".to_string(),
        root_path: "/media/films".to_string(),
        ..crate::catalog::Library::default()
    };
    store.create_library(&mut library).await.expect("library");
    let mut movie = crate::catalog::Movie {
        library_id: library.id.clone(),
        title: TITLE.to_string(),
        sort_title: TITLE.to_string(),
        ..crate::catalog::Movie::default()
    };
    store.create_movie(&mut movie).await.expect("movie");

    let reply = server
        .get(&format!("/api/v1/movies/{}", movie.id), Some(&token))
        .await;
    assert_eq!(reply.status, 200, "{}", reply.json());
    assert_eq!(reply.header(header::CONTENT_TYPE), "application/json");
    assert_eq!(reply.json()["title"], TITLE);
}

#[tokio::test]
async fn series_progress_through_the_store() {
    const KIND_SHOWS: &str = crate::catalog::KIND_SHOWS;
    let fixture = test_deps().await;
    let store = Arc::clone(&fixture.store);
    let server = from_deps(fixture.deps, Arc::clone(&fixture.users), fixture.db);
    server.create_user("root", true).await;
    let token = server.token("root").await;

    let mut library = crate::catalog::Library {
        name: "Shows".to_string(),
        kind: KIND_SHOWS.to_string(),
        storage_type: "local".to_string(),
        root_path: "/media/shows".to_string(),
        ..crate::catalog::Library::default()
    };
    store.create_library(&mut library).await.expect("library");
    let mut series = crate::catalog::Series {
        library_id: library.id.clone(),
        title: "Show".to_string(),
        sort_title: "Show".to_string(),
        ..crate::catalog::Series::default()
    };
    store.create_series(&mut series).await.expect("series");
    let mut season = crate::catalog::Season {
        series_id: series.id.clone(),
        number: 1,
        ..crate::catalog::Season::default()
    };
    store.create_season(&mut season).await.expect("season");
    let mut first = crate::catalog::Episode {
        season_id: season.id.clone(),
        series_id: series.id.clone(),
        number: 1,
        title: "One".to_string(),
        ..crate::catalog::Episode::default()
    };
    store.save_episode(&mut first).await.expect("episode");
    // A second episode, and a special (season 0) that must come first.
    let mut second = crate::catalog::Episode {
        season_id: season.id.clone(),
        series_id: series.id.clone(),
        number: 2,
        title: "Two".to_string(),
        ..crate::catalog::Episode::default()
    };
    store.save_episode(&mut second).await.expect("episode");
    let mut specials = crate::catalog::Season {
        series_id: series.id.clone(),
        number: 0,
        ..crate::catalog::Season::default()
    };
    store.create_season(&mut specials).await.expect("specials");
    let mut special = crate::catalog::Episode {
        season_id: specials.id.clone(),
        series_id: series.id.clone(),
        number: 1,
        title: "Special".to_string(),
        ..crate::catalog::Episode::default()
    };
    store.save_episode(&mut special).await.expect("special");
    for (n, episode) in [&first, &second, &special].into_iter().enumerate() {
        crate::catalog::tests::episode_file(&store, &library, episode, &format!("e{n}.mkv")).await;
    }

    let path = format!("/api/v1/series/{}/progress", series.id);
    let response = server.get(&path, Some(&token)).await;
    assert_eq!(response.status, 200, "GET {path} = {:?}", response.json());
    let body = response.json();
    assert_eq!(body["items"].as_array().map(Vec::len), Some(0));
    assert_eq!(
        body["next_episode_id"], special.id,
        "nothing watched starts at the special"
    );

    let heartbeat = server
        .call(
            Method::PUT,
            &format!("/api/v1/items/{}/progress", special.id),
            Some(r#"{"position_ms":1000,"duration_ms":1000}"#),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(heartbeat.status, 200, "{:?}", heartbeat.json());

    let body = server.get(&path, Some(&token)).await.json();
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["episode_id"], special.id);
    assert_eq!(items[0]["watched"], true);
    assert_eq!(
        body["next_episode_id"], first.id,
        "episode 1 of season 1 follows the watched special"
    );

    let missing = server
        .get("/api/v1/series/nope/progress", Some(&token))
        .await;
    assert_eq!(missing.status, 404);
    assert_eq!(missing.error_code(), "not_found");
}

/// The start endpoint's facts must survive the trip through the session
/// registry. Go asserted them through the streams view; that view is
/// `admin::streams` (step 8), so the port asserts the same registry fields it
/// reads.
#[tokio::test]
async fn start_facts_reach_the_registry() {
    use crate::playback::start::{
        AudioFacts, OpenedSession, OutputFacts, Sessions as _, VideoFacts,
    };

    let fixture = test_deps().await;
    let registry = Arc::clone(&fixture.sessions);
    let now = moss_platform::timestamp::Timestamp(100_000);
    let sessions = crate::server::playback::StartSessions::new(Arc::clone(&registry));
    sessions
        .open(
            OpenedSession {
                user_id: "local".to_string(),
                kind: "movie".to_string(),
                item_id: "m1".to_string(),
                mode: "transcode".to_string(),
                expires_at: now.add(moss_platform::timestamp::HOUR),
                protocol: "dash".to_string(),
                packager: "fmp4".to_string(),
                duration_ms: 1000,
                video: Some(VideoFacts {
                    codec: "h264".to_string(),
                    width: 1280,
                    height: 720,
                }),
                audio: Some(AudioFacts {
                    codec: "aac".to_string(),
                    channels: 2,
                    language: String::new(),
                }),
                output: Some(OutputFacts {
                    video_codec: "h264".to_string(),
                    max_height: 480,
                    bitrate_bps: 0,
                }),
                ..OpenedSession::default()
            },
            now,
        )
        .await
        .expect("open");

    let views = registry.snapshot(now);
    assert_eq!(views.len(), 1, "sessions = {views:?}");
    let view = &views[0].session;
    assert_eq!(view.protocol, "dash");
    assert_eq!(view.packager, "fmp4");
    assert_eq!(view.duration_ms, 1000);
    let video = view.video.clone().expect("video");
    assert_eq!(video.height, 720);
    let audio = view.audio.clone().expect("audio");
    assert_eq!(audio.channels, 2);
    let output = view.output.clone().expect("output");
    assert_eq!(output.max_height, 480);
    assert_eq!(output.bitrate_bps, 0, "unknown bitrate cap stays 0");
}

/// A start's client name must reach the registry; a blank name leaves the
/// session without one.
#[tokio::test]
async fn client_name_flows_to_stream_item() {
    use crate::playback::start::{OpenedSession, Sessions as _};

    let fixture = test_deps().await;
    let registry = Arc::clone(&fixture.sessions);
    let now = moss_platform::timestamp::Timestamp(100_000);
    let sessions = crate::server::playback::StartSessions::new(Arc::clone(&registry));
    for name in ["Living room TV", ""] {
        sessions
            .open(
                OpenedSession {
                    user_id: "local".to_string(),
                    kind: "movie".to_string(),
                    item_id: "m1".to_string(),
                    mode: "remux".to_string(),
                    expires_at: now.add(moss_platform::timestamp::HOUR),
                    client_name: name.to_string(),
                    ..OpenedSession::default()
                },
                now,
            )
            .await
            .expect("open");
    }
    let views = registry.snapshot(now);
    assert_eq!(views.len(), 2);
    let mut named = 0;
    let mut bare = 0;
    for view in &views {
        if view.session.client_name.is_empty() {
            bare += 1;
            continue;
        }
        named += 1;
        assert_eq!(view.session.client_name, "Living room TV");
    }
    assert_eq!((named, bare), (1, 1));
}

#[tokio::test]
async fn a_renewed_cookie_keeps_the_user() {
    let server = test_server(false).await;
    server.create_user("alice", false).await;
    let token = server.token("alice").await;
    // Move the expiry to a quarter of the TTL from the login, so the next request renews it.
    let db = server._db.db();
    db.query("UPDATE auth_sessions SET expires_at = created_at + (expires_at - created_at) / 4")
        .execute(db)
        .await
        .expect("move expiry");
    let response = server
        .call(Method::GET, "/api/v1/auth/me", None, None, Some(&token))
        .await;
    assert_eq!(response.status, 200);
    assert_eq!(response.json()["username"], "alice");
    assert!(
        session_cookie(&response).is_some(),
        "the cookie was not renewed"
    );
}
