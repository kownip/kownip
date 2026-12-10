//! The Go tests of `internal/server` that run over a real [`crate::app::App`]
//! and the full route table, as Go's `newEnv` built them.

use std::sync::Arc;

use axum::body::Body;
use http::{header, HeaderMap, Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use crate::app::tests::{test_config, TestLog};
use crate::app::Log as _;
use crate::app::{App, Deps};
use crate::server::{
    api_request_attrs, from_app as server_from_app, handler_panic_attrs, internal_error_attrs,
    RequestLog,
};
use moss_platform::api::requestid::RequestId;
use moss_platform::config;

use super::SPEC_VERSION;

/// A running app, its router and an admin token, as Go's `env` held them.
pub(crate) struct Env {
    pub app: Arc<App>,
    router: axum::routing::Router,
    /// The admin's bearer token.
    pub token: String,
    /// Counts the libraries this environment created.
    libraries: std::sync::atomic::AtomicUsize,
    pub logs: Arc<TestLog>,
    pub(crate) _base: tempfile::TempDir,
}

/// Writes the request log into the app's captured log.
struct TestRequestLog {
    log: Arc<TestLog>,
}

impl RequestLog for TestRequestLog {
    fn api_request(
        &self,
        ids: &RequestId,
        method: &str,
        path: &str,
        status: u16,
        code: Option<&str>,
        duration_ms: i64,
    ) {
        self.log.info(
            "api request",
            &api_request_attrs(ids, method, path, status, code, duration_ms),
        );
    }

    fn internal_error(&self, ids: &RequestId, method: &str, path: &str, cause: &str) {
        self.log.error(
            "api: internal error",
            &internal_error_attrs(ids, method, path, cause),
        );
    }

    fn handler_panic(&self, ids: &RequestId, method: &str, path: &str, panic: &str) {
        self.log.error(
            "handler panic",
            &handler_panic_attrs(ids, method, path, panic),
        );
    }
}

/// Builds an app over a fresh directory and signs in an administrator.
pub(crate) async fn new_env() -> Env {
    new_env_with(|_| {}).await
}

/// [`new_env`] with the configuration adjusted first.
pub(crate) async fn new_env_with(mutate: impl FnOnce(&mut config::Config)) -> Env {
    let deps = Deps {
        engine: Some(crate::app::tests::fake_engine()),
        ..Deps::default()
    };
    new_env_from(deps, mutate).await
}

/// [`new_env_with`] with other dependencies. Without an engine it is the real
/// one.
pub(crate) async fn new_env_from(deps: Deps, mutate: impl FnOnce(&mut config::Config)) -> Env {
    let base = tempfile::tempdir().expect("temp dir");
    let data_dir = base.path().join("data");
    let mut cfg = test_config(&data_dir);
    cfg.db_dsn = data_dir.join("moss.db").to_string_lossy().into_owned();
    mutate(&mut cfg);
    let logs = Arc::new(TestLog::default());
    let app = App::new(
        cfg,
        Deps {
            log: Some(Arc::clone(&logs) as Arc<dyn crate::app::Log>),
            ..deps
        },
    )
    .await
    .unwrap_or_else(|e| panic!("app: {e}"));
    let server = super::from_app(&app).await;
    let router = server.into_router_with(Arc::new(TestRequestLog {
        log: Arc::clone(&logs),
    }));
    let mut env = Env {
        app,
        router,
        token: String::new(),
        libraries: std::sync::atomic::AtomicUsize::new(0),
        logs,
        _base: base,
    };
    env.token = env.sign_in("admin", true).await;
    env
}

/// Creates a user and returns a bearer token for it.
pub(crate) async fn sign_in(env: &Env, username: &str, admin: bool) -> String {
    let user = env
        .app
        .users
        .create(username, "", "correct horse battery", admin)
        .await
        .expect("create user");
    let session = env
        .app
        .users
        .create_session(&user.id, moss_platform::timestamp::HOUR)
        .await
        .expect("session");
    session.token
}

impl Env {
    /// The app's router, to serve on a real listener.
    pub(crate) fn router(&self) -> axum::routing::Router {
        self.router.clone()
    }

    pub(crate) async fn sign_in(&mut self, username: &str, admin: bool) -> String {
        sign_in(self, username, admin).await
    }

    pub(crate) async fn user_id(&self, username: &str) -> String {
        self.app.users.by_username(username).await.expect("user").id
    }

    pub(crate) async fn allowed(&self, username: &str, library: &str) -> bool {
        crate::accounts::access::Service::allowed(
            &self.app.access,
            &self.user_id(username).await,
            library,
        )
        .await
        .expect("allowed")
    }

    /// Serves through the production request log, which writes `tracing`
    /// events, instead of the captured app log.
    pub(crate) async fn use_tracing_request_log(&mut self) {
        self.router = server_from_app(&self.app).await.into_router();
    }

    /// Sends a request as the admin.
    pub(crate) async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value, HeaderMap) {
        self.call_with(Some(&self.token), method, path, body).await
    }

    /// Sends a request with the given bearer token; `None` sends none.
    pub(crate) async fn call_with(
        &self,
        token: Option<&str>,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value, HeaderMap) {
        let has_body = body.is_some();
        let payload = body.map(|value| value.to_string()).unwrap_or_default();
        let mut builder = Request::builder().method(method).uri(path);
        if has_body {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
        }
        if let Some(token) = token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let mut request = builder.body(Body::from(payload)).expect("request");
        // The ported tests run in process; a real connection would carry this.
        request
            .extensions_mut()
            .insert(axum::extract::connect_info::ConnectInfo(
                "127.0.0.1:34567"
                    .parse::<std::net::SocketAddr>()
                    .expect("addr"),
            ));
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("response");
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let raw = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        let body = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        (status, body, headers)
    }

    /// Creates a library over a fresh directory with `files` in it.
    pub(crate) async fn new_library(&self, files: &[&str]) -> (String, String) {
        let index = self
            .libraries
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let path = self._base.path().join(format!("library-{index}"));
        std::fs::create_dir_all(&path).expect("library root");
        for file in files {
            let file_path = path.join(file);
            std::fs::create_dir_all(file_path.parent().expect("parent")).expect("mkdir");
            std::fs::write(file_path, format!("video-{file}")).expect("write");
        }
        let (status, body, _) = self
            .call(
                Method::POST,
                "/api/v1/libraries",
                Some(json!({"name": "Films", "kind": "movies", "root_path": path})),
            )
            .await;
        assert_eq!(status, 201, "create library: {body}");
        (
            str_at(&body, &["id"]).to_string(),
            path.to_string_lossy().into_owned(),
        )
    }

    /// A directory under the environment's temp tree, kept until the test
    /// ends.
    pub(crate) fn scratch_dir(&self, name: &str) -> std::path::PathBuf {
        let path = self._base.path().join(name);
        std::fs::create_dir_all(&path).expect("scratch dir");
        path
    }

    pub(crate) async fn create_library(&self, name: &str, kind: &str) -> String {
        let root = self.scratch_dir(&format!(
            "library-{}",
            self.libraries
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let mut library = crate::catalog::Library {
            name: name.to_string(),
            kind: kind.to_string(),
            root_path: root.to_string_lossy().into_owned(),
            ..crate::catalog::Library::default()
        };
        self.app
            .store
            .create_library(&mut library)
            .await
            .expect("create library");
        library.id
    }

    pub(crate) async fn new_role(&self, name: &str) -> String {
        let (status, body, _) = self
            .call(
                Method::POST,
                "/api/v1/admin/roles",
                Some(json!({ "name": name })),
            )
            .await;
        assert_eq!(status, 201, "create role {name}: {body}");
        str_at(&body, &["id"]).to_string()
    }
}

/// `body["a"]["b"]` as a string.
pub(crate) fn str_at<'a>(body: &'a Value, path: &[&str]) -> &'a str {
    let mut current = body;
    for part in path {
        current = &current[*part];
    }
    current.as_str().unwrap_or_default()
}

/// `body["a"]["b"]` as a number.
pub(crate) fn num_at(body: &Value, path: &[&str]) -> f64 {
    let mut current = body;
    for part in path {
        current = &current[*part];
    }
    current.as_f64().unwrap_or(-1.0)
}

/// A string array field.
pub(crate) fn strs(body: &Value, key: &str) -> Vec<String> {
    body[key]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn error_code(body: &Value) -> &str {
    str_at(body, &["error", "code"])
}

// --- server_test.go ----------------------------------------------------

/// `TestRoutes`.
#[tokio::test]
async fn routes() {
    let env = new_env().await;
    let mut want: Vec<String> = [
        "/api/",
        "/video/",
        "/x/",
        "/dav",
        "/dav/",
        "GET /healthz",
        "GET /metrics",
        "GET /api/v1/server",
        "GET /openapi.json",
        "GET /openapi.yaml",
        "GET /api/v1/libraries",
        "POST /api/v1/libraries",
        "POST /api/v1/libraries/import",
        "GET /api/v1/libraries/import/preview",
        "GET /api/v1/libraries/{id}",
        "GET /api/v1/titles",
        "GET /api/v1/rows",
        "GET /api/v1/rows/{id}",
        "GET /api/v1/me/shortcuts",
        "POST /api/v1/me/shortcuts",
        "PATCH /api/v1/me/shortcuts/{id}",
        "DELETE /api/v1/me/shortcuts/{id}",
        "GET /api/v1/libraries/{id}/titles",
        "GET /api/v1/libraries/{id}/collections",
        "GET /api/v1/collections",
        "GET /api/v1/collections/{id}",
        "GET /api/v1/movies/{id}",
        "GET /api/v1/series/{id}",
        "GET /api/v1/series/{id}/languages",
        "GET /api/v1/series/{id}/seasons/{number}",
        "GET /api/v1/series/{id}/progress",
        "GET /api/v1/series/{id}/episodes",
        "GET /api/v1/episodes/{id}",
        "GET /api/v1/search",
        "GET /api/v1/search/areas",
        "GET /api/v1/search/online",
        "GET /api/v1/metadata/{id}",
        "GET /api/v1/admin/search",
        "GET /api/v1/me/settings",
        "POST /api/v1/items/{id}/playback",
        "POST /api/v1/files/{id}/download",
        "PUT /api/v1/items/{id}/progress",
        "GET /api/v1/items/{id}/progress",
        "DELETE /api/v1/items/{id}/progress",
        "POST /api/v1/items/{id}/warm",
        "GET /api/v1/fast-start",
        "GET /api/v1/continue-watching",
        "GET /api/v1/me/preferences/{key}",
        "PUT /api/v1/me/preferences/{key}",
        "DELETE /api/v1/me/preferences/{key}",
        "POST /api/v1/auth/login",
        "POST /api/v1/auth/logout",
        "GET /api/v1/auth/me",
        "GET /api/v1/auth/setup",
        "POST /api/v1/auth/setup",
        "POST /api/v1/auth/passkeys/register/start",
        "POST /api/v1/auth/passkeys/register/finish",
        "POST /api/v1/auth/passkey/start",
        "POST /api/v1/auth/passkey/finish",
        "GET /api/v1/me/passkeys",
        "PATCH /api/v1/me/passkeys/{id}",
        "DELETE /api/v1/me/passkeys/{id}",
        "DELETE /api/v1/auth/password",
        "GET /api/v1/admin/users/{id}/passkeys",
        "DELETE /api/v1/admin/users/{id}/passkeys/{passkey_id}",
        "POST /api/v1/admin/users/{id}/login-codes",
        "POST /api/v1/auth/login-code",
        "GET /.well-known/openid-configuration",
        "GET /.well-known/oauth-authorization-server",
        "GET /.well-known/jwks.json",
        "POST /api/v1/admin/oidc/keys/rotate",
        "GET /api/v1/admin/oidc/clients",
        "POST /api/v1/admin/oidc/clients",
        "GET /api/v1/admin/oidc/clients/{id}",
        "PUT /api/v1/admin/oidc/clients/{id}",
        "DELETE /api/v1/admin/oidc/clients/{id}",
        "GET /api/v1/admin/oidc/clients/{id}/secrets",
        "POST /api/v1/admin/oidc/clients/{id}/secrets",
        "DELETE /api/v1/admin/oidc/clients/{id}/secrets/{secret_id}",
        "GET /api/v1/admin/oidc/clients/{id}/preview/{user_id}",
        "GET /oidc/authorize",
        "POST /oidc/authorize",
        "GET /api/v1/oidc/interactions/{id}",
        "POST /api/v1/oidc/interactions/{id}/complete",
        "POST /oidc/token",
        "POST /oidc/revoke",
        "POST /oidc/introspect",
        "GET /oidc/end-session",
        "POST /oidc/end-session",
        "GET /api/v1/oidc/logouts/{id}",
        "POST /api/v1/oidc/logouts/{id}/complete",
        "GET /api/v1/me/oidc/apps",
        "DELETE /api/v1/me/oidc/apps/{client_id}",
        "GET /oidc/userinfo",
        "POST /oidc/userinfo",
        "POST /api/v1/auth/password",
        "POST /api/v1/auth/reauthenticate",
        "GET /api/v1/admin/users",
        "POST /api/v1/admin/users",
        "GET /api/v1/admin/roles",
        "POST /api/v1/admin/roles",
        "PATCH /api/v1/admin/roles/{id}",
        "DELETE /api/v1/admin/roles/{id}",
        "GET /api/v1/admin/users/{id}/roles",
        "PUT /api/v1/admin/users/{id}/roles",
        "GET /api/v1/admin/libraries/{id}/access",
        "PUT /api/v1/admin/libraries/{id}/access",
        "GET /api/v1/admin/users/{id}",
        "PATCH /api/v1/admin/users/{id}",
        "GET /api/v1/activity",
        "GET /api/v1/admin/dashboard",
        "GET /api/v1/admin/config",
        "PATCH /api/v1/admin/config",
        "GET /api/v1/admin/metrics",
        "GET /api/v1/admin/streams",
        "GET /api/v1/admin/fs",
        "GET /api/v1/admin/schedules",
        "POST /api/v1/admin/schedules/check",
        "POST /api/v1/admin/schedules/{id}/run",
        "GET /api/v1/admin/server/tls",
        "GET /api/v1/admin/transcode/hardware",
        "GET /api/v1/admin/images/usage",
        "DELETE /api/v1/libraries/{id}",
        "PATCH /api/v1/libraries/{id}",
        "GET /images/movies/{id}/poster",
        "GET /images/movies/{id}/backdrop",
        "GET /images/movies/{id}/logo",
        "GET /images/series/{id}/poster",
        "GET /images/signin/{slot}",
        "GET /images/series/{id}/backdrop",
        "GET /images/series/{id}/logo",
        "GET /images/seasons/{id}/poster",
        "GET /images/series/{id}/episodes/{season}/{number}/thumb",
        "GET /images/series/{id}/episodes/{season}/{number}/still",
        "GET /images/episodes/{id}/thumb",
        "GET /images/episodes/{id}/still",
        "GET /images/people/{id}/profile",
        "GET /images/requests/{id}/poster",
        "GET /images/requests/{id}/backdrop",
        "GET /images/requests/{id}/logo",
        "GET /api/v1/jobs",
        "GET /api/v1/jobs/{id}",
        "GET /api/v1/jobs/{id}/logs",
        "GET /api/v1/jobs/{id}/tasks",
        "POST /api/v1/jobs/{id}/cancel",
        "POST /api/v1/jobs/{id}/pause",
        "POST /api/v1/jobs/{id}/resume",
        "POST /api/v1/jobs/{id}/promote",
        "GET /api/v1/tasks/{id}",
        "POST /api/v1/tasks/{id}/retry",
        "GET /api/v1/admin/queue",
        "GET /api/v1/admin/queue/logs/stream",
        "POST /api/v1/admin/search/reindex",
        "POST /api/v1/admin/exports/strm/rebuild",
        "POST /api/v1/libraries/{id}/scan",
        "GET /api/v1/libraries/{id}/scan",
        "POST /api/v1/libraries/{id}/metadata/refresh",
        "GET /api/v1/libraries/{id}/metadata/refresh",
        "POST /api/v1/metadata/{id}/refresh",
        "GET /api/v1/libraries/{id}/files",
        "GET /api/v1/admin/qualities",
        "PUT /api/v1/admin/qualities/{key}",
        "DELETE /api/v1/admin/qualities/{key}",
        "PUT /api/v1/admin/qualities/{key}/title",
        "GET /api/v1/admin/quality-profiles",
        "POST /api/v1/admin/quality-profiles",
        "GET /api/v1/admin/quality-profiles/{id}",
        "PUT /api/v1/admin/quality-profiles/{id}",
        "DELETE /api/v1/admin/quality-profiles/{id}",
        "GET /api/v1/admin/custom-formats",
        "POST /api/v1/admin/custom-formats",
        "GET /api/v1/admin/custom-formats/{id}",
        "PUT /api/v1/admin/custom-formats/{id}",
        "DELETE /api/v1/admin/custom-formats/{id}",
        "GET /api/v1/admin/indexers",
        "POST /api/v1/admin/indexers",
        "GET /api/v1/admin/indexers/{id}",
        "PUT /api/v1/admin/indexers/{id}",
        "DELETE /api/v1/admin/indexers/{id}",
        "POST /api/v1/admin/indexers/{id}/resume",
        "POST /api/v1/admin/indexer-tests",
        "GET /api/v1/admin/download-clients",
        "POST /api/v1/admin/download-clients",
        "GET /api/v1/admin/download-clients/{id}",
        "PUT /api/v1/admin/download-clients/{id}",
        "DELETE /api/v1/admin/download-clients/{id}",
        "GET /api/v1/admin/download-clients/{id}/dependents",
        "GET /api/v1/admin/download-clients/{id}/items",
        "GET /api/v1/admin/download-clients/{id}/fast-start",
        "DELETE /api/v1/admin/download-clients/{id}/fast-start",
        "POST /api/v1/admin/download-client-tests",
        "GET /api/v1/admin/remote-path-mappings",
        "POST /api/v1/admin/remote-path-mappings",
        "PUT /api/v1/admin/remote-path-mappings/{id}",
        "DELETE /api/v1/admin/remote-path-mappings/{id}",
        "POST /api/v1/admin/release-searches",
        "GET /api/v1/admin/grabs",
        "POST /api/v1/admin/grabs",
        "GET /api/v1/admin/grabs/{id}",
        "DELETE /api/v1/admin/grabs/{id}",
        "POST /api/v1/admin/grabs/{id}/import",
        "POST /api/v1/admin/grabs/{id}/pause",
        "POST /api/v1/admin/grabs/{id}/resume",
        "GET /api/v1/admin/download-queue",
        "GET /api/v1/admin/library-profiles",
        "GET /api/v1/admin/libraries/{id}/quality-profile",
        "PUT /api/v1/admin/libraries/{id}/quality-profile",
        "DELETE /api/v1/admin/libraries/{id}/quality-profile",
        "GET /api/v1/admin/blocklist",
        "DELETE /api/v1/admin/blocklist/{id}",
        "POST /api/v1/requests",
        "GET /api/v1/requests/options",
        "GET /api/v1/requests",
        "GET /api/v1/requests/{id}",
        "DELETE /api/v1/requests/{id}",
        "GET /api/v1/titles/{id}/acquisition",
        "POST /api/v1/admin/requests/{id}/approve",
        "POST /api/v1/admin/requests/{id}/decline",
        "POST /api/v1/admin/requests/{id}/search",
        "POST /api/v1/admin/custom-format-tests",
        "GET /api/v1/admin/logs",
        "GET /api/v1/admin/logs/status",
        "GET /api/v1/admin/logs/files",
        "GET /api/v1/admin/logs/files/{name}",
        "GET /api/v1/admin/diagnostics/report",
        "POST /api/v1/issues",
        "GET /api/v1/admin/issues",
        "GET /api/v1/admin/issues/summary",
        "GET /api/v1/admin/issues/{id}",
        "PATCH /api/v1/admin/issues/{id}",
        "DELETE /api/v1/admin/issues/{id}",
        "GET /api/v1/items/{id}/segments",
        "GET /api/v1/admin/segments/files/{id}",
        "PUT /api/v1/admin/segments/files/{id}/{kind}",
        "POST /api/v1/admin/segments/files/{id}/{kind}/lock",
        "DELETE /api/v1/admin/segments/files/{id}/{kind}",
        "POST /api/v1/admin/segments/files/{id}/resolve",
        "GET /api/v1/admin/segments/series/{id}",
        "GET /api/v1/admin/segments/scope",
        "PUT /api/v1/admin/segments/scope/libraries/{id}",
        "PUT /api/v1/admin/segments/scope/series/{id}",
        "POST /api/v1/admin/segments/detect",
        "GET /api/v1/admin/access-keys",
        "POST /api/v1/admin/access-keys",
        "DELETE /api/v1/admin/access-keys/{id}",
        "DELETE /api/v1/admin/series/{id}",
        "DELETE /api/v1/admin/movies/{id}",
        "GET /api/v1/admin/series/{id}/settings",
        "PATCH /api/v1/admin/series/{id}/settings",
        "GET /api/v1/admin/movies/{id}/settings",
        "PATCH /api/v1/admin/movies/{id}/settings",
        "GET /api/v1/admin/series/{id}/monitoring",
        "POST /api/v1/admin/series/{id}/monitoring",
        "PATCH /api/v1/admin/seasons/{id}",
        "PATCH /api/v1/admin/episodes/{id}",
        "PUT /api/v1/admin/episodes/monitored",
        "GET /api/v1/admin/tags",
        "GET /api/v1/admin/series/{id}/files",
        "GET /api/v1/admin/movies/{id}/files",
        "PATCH /api/v1/admin/files/{id}",
        "POST /api/v1/admin/files/delete",
        "POST /api/v1/admin/files/{id}/health-check",
        "GET /api/v1/admin/series/{id}/history",
        "GET /api/v1/admin/movies/{id}/history",
        "POST /api/v1/admin/history/{id}/failed",
        "POST /api/v1/admin/series/{id}/search",
        "POST /api/v1/admin/movies/{id}/search",
        "POST /api/v1/admin/episodes/{id}/search",
        "POST /api/v1/admin/episodes/{id}/release-search",
        "POST /api/v1/admin/movies/{id}/release-search",
        "GET /api/v1/admin/naming",
        "PUT /api/v1/admin/naming",
        "POST /api/v1/admin/naming/test",
        "POST /api/v1/admin/libraries/{id}/rename-preview",
        "POST /api/v1/admin/libraries/{id}/rename",
        "POST /api/v1/lounges",
        "GET /api/v1/lounges",
        "GET /api/v1/lounges/current",
        "GET /api/v1/lounges/by-code/{code}",
        "GET /api/v1/lounges/{id}/invitable",
        "GET /api/v1/lounges/{id}/ws",
        "GET /api/v1/admin/lounges",
        "GET /api/v1/events",
        "GET /api/v1/me/sign-in-links",
        "POST /api/v1/me/sign-in-links/{provider_id}/start",
        "DELETE /api/v1/me/sign-in-links/{id}",
        "GET /api/v1/admin/users/{id}/sign-in-links",
        "DELETE /api/v1/admin/users/{id}/sign-in-links/{link_id}",
        "GET /api/v1/admin/sign-in-providers",
        "POST /api/v1/admin/sign-in-providers",
        "GET /api/v1/admin/sign-in-providers/{id}",
        "PUT /api/v1/admin/sign-in-providers/{id}",
        "DELETE /api/v1/admin/sign-in-providers/{id}",
        "POST /api/v1/admin/sign-in-providers/{id}/test",
        "GET /api/v1/admin/sign-in-approvals",
        "POST /api/v1/admin/sign-in-approvals/{user_id}/approve",
        "DELETE /api/v1/admin/sign-in-approvals/{user_id}",
        "POST /api/v1/auth/external/{id}/start",
        "GET /auth/external/{provider}/callback",
    ]
    .iter()
    .map(|route| (*route).to_string())
    .collect();
    want.sort();
    let got = server_from_app(&env.app).await.routes();
    assert_eq!(
        got,
        want,
        "route list changed.\n got:\n{}\nwant:\n{}",
        got.join("\n  "),
        want.join("\n  ")
    );
}

/// `TestRoutesStayInsideReservedPrefixes`.
#[tokio::test]
async fn routes_stay_inside_reserved_prefixes() {
    let env = new_env().await;
    for route in server_from_app(&env.app).await.routes() {
        let path = match route.split_once(' ') {
            Some((_, path)) => path,
            None => route.as_str(),
        };
        assert!(
            path.starts_with("/api/")
                || path.starts_with("/video/")
                || path.starts_with("/x/")
                || path == "/dav"
                || path.starts_with("/dav/")
                || path.starts_with("/images/")
                || path.starts_with("/.well-known/")
                || path.starts_with("/oidc/")
                || path.starts_with("/auth/")
                || path == "/healthz"
                || path == "/metrics"
                || path == "/openapi.yaml"
                || path == "/openapi.json",
            "route {route:?} is outside the reserved prefixes"
        );
    }
}

/// `TestHealth`.
#[tokio::test]
async fn health() {
    let env = new_env().await;
    let (status, body, _) = env.call(Method::GET, "/healthz", None).await;
    assert_eq!((status, str_at(&body, &["status"])), (200, "ok"));
    env.app.db.close().await;
    let (status, body, _) = env.call(Method::GET, "/healthz", None).await;
    assert_eq!(status, 503);
    assert_eq!(error_code(&body), "unhealthy");
}

/// `TestServerInfoNeedsNoSignIn`.
#[tokio::test]
async fn server_info_needs_no_sign_in() {
    let env = new_env().await;
    let (status, body, _) = env
        .call_with(None, Method::GET, "/api/v1/server", None)
        .await;
    assert_eq!(status, 200);
    assert_eq!(str_at(&body, &["name"]), "");
    assert!(!str_at(&body, &["version"]).is_empty());
    assert_eq!(str_at(&body, &["spec_version"]), SPEC_VERSION);
    assert_eq!(body["signin"]["methods"], json!(["password"]));
    assert_eq!(body["signin"]["artwork"], "forest");
    assert!(body["signin"].get("posters").is_none());
    assert_eq!(body["oidc_provider"], false);
    assert_eq!(
        body["attributions"],
        json!([]),
        "no community data by default"
    );
    assert_eq!(body.as_object().map(|o| o.len()), Some(6));
}

/// Passkey-only sign-in refuses passwords once passkeys work; login codes
/// stay outside the switch.
#[tokio::test]
async fn passkey_only_refuses_password_sign_in() {
    let env = new_env().await;
    let login = json!({"username": "admin", "password": "correct horse battery"});
    let (status, body, _) = env
        .call_with(
            None,
            Method::POST,
            "/api/v1/auth/login",
            Some(login.clone()),
        )
        .await;
    assert_eq!(status, 200, "{body}");

    // Without a usable public URL passwords stay on.
    env.app.signin.set_methods(config::SigninMethods::Passkey);
    let (status, body, _) = env
        .call_with(
            None,
            Method::POST,
            "/api/v1/auth/login",
            Some(login.clone()),
        )
        .await;
    assert_eq!(status, 200, "{body}");

    let (status, body, _) = env
        .call(
            Method::PATCH,
            "/api/v1/admin/config",
            Some(json!({"KOWNIP_SERVER_PUBLIC_URL": "https://media.example.com"})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let (status, body, _) = env
        .call_with(
            None,
            Method::POST,
            "/api/v1/auth/login",
            Some(login.clone()),
        )
        .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(error_code(&body), "password_signin_off");
    let (_, body, _) = env
        .call_with(None, Method::GET, "/api/v1/server", None)
        .await;
    assert_eq!(body["signin"]["methods"], json!(["passkey"]));

    env.app.signin.set_methods(config::SigninMethods::Both);
    let (_, body, _) = env
        .call_with(None, Method::GET, "/api/v1/server", None)
        .await;
    assert_eq!(body["signin"]["methods"], json!(["passkey", "password"]));
}

/// An admin with no passkey cannot turn password sign-in off.
#[tokio::test]
async fn passkey_only_needs_a_passkey_of_your_own() {
    let env = new_env().await;
    let (status, body, _) = env
        .call(
            Method::PATCH,
            "/api/v1/admin/config",
            Some(json!({"KOWNIP_ACCOUNTS_SIGNIN_METHODS": "passkey"})),
        )
        .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(error_code(&body), "invalid_value");
    assert_eq!(
        str_at(&body, &["error", "details", "key"]),
        "KOWNIP_ACCOUNTS_SIGNIN_METHODS"
    );
    let (_, body, _) = env.call(Method::GET, "/api/v1/admin/config", None).await;
    let item = body["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|i| i["key"] == "KOWNIP_ACCOUNTS_SIGNIN_METHODS")
        })
        .cloned()
        .unwrap_or_default();
    assert_eq!(item["value"], "both", "{item}");

    // The other values need no passkey.
    let (status, body, _) = env
        .call(
            Method::PATCH,
            "/api/v1/admin/config",
            Some(json!({"KOWNIP_ACCOUNTS_SIGNIN_METHODS": "password"})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
}

/// The sign-in posters are public only while the setting asks for them.
#[tokio::test]
async fn signin_posters_follow_the_setting() {
    let env = new_env().await;
    let (status, body, _) = env
        .call_with(None, Method::GET, "/images/signin/0", None)
        .await;
    assert_eq!(status, 404, "{body}");

    let (status, body, _) = env
        .call(
            Method::PATCH,
            "/api/v1/admin/config",
            Some(json!({"KOWNIP_SIGNIN_ARTWORK": "posters"})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    // An empty library has no posters: the page shows the forest photo.
    let (_, body, _) = env
        .call_with(None, Method::GET, "/api/v1/server", None)
        .await;
    assert_eq!(body["signin"]["artwork"], "forest");
    let (status, _, _) = env
        .call_with(None, Method::GET, "/images/signin/0", None)
        .await;
    assert_eq!(status, 404);
    let (status, _, _) = env
        .call_with(None, Method::GET, "/images/signin/9", None)
        .await;
    assert_eq!(status, 404);
}

/// `?w=` resizes a sign-in poster too, and the setting still gates it.
#[tokio::test]
async fn signin_posters_take_a_width() {
    let env = new_env().await;
    let library_id = env.create_library("Films", "movies").await;
    let library = env
        .app
        .store
        .get_library(&library_id)
        .await
        .expect("library");
    let rel = "images/signin/poster.jpg";
    let path = std::path::Path::new(&env.app.config.data_dir).join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(&path, crate::catalog::image_sizes::tests::jpeg(1000, 1500)).expect("write");
    for n in 0..3 {
        let movie =
            crate::catalog::tests::movie(&env.app.store, &library, &format!("Film {n}"), 2000 + n)
                .await;
        let image = crate::catalog::Image {
            owner_kind: crate::catalog::OWNER_MOVIE.to_string(),
            owner_id: movie.id.clone(),
            kind: crate::catalog::IMAGE_POSTER.to_string(),
            file_path: rel.to_string(),
            ..crate::catalog::Image::default()
        };
        env.app
            .store
            .replace_images(
                crate::catalog::OWNER_MOVIE,
                &movie.id,
                crate::catalog::IMAGE_POSTER,
                &[image],
            )
            .await
            .expect("image");
    }

    // The setting is off: 404, with or without `w`.
    for target in ["/images/signin/0", "/images/signin/0?w=640"] {
        let (status, _, _) = env.call_with(None, Method::GET, target, None).await;
        assert_eq!(status, 404, "{target}");
    }

    let (status, body, _) = env
        .call(
            Method::PATCH,
            "/api/v1/admin/config",
            Some(json!({"KOWNIP_SIGNIN_ARTWORK": "posters"})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let (status, _, headers) = env
        .call_with(None, Method::GET, "/images/signin/0?v=1&w=640", None)
        .await;
    assert_eq!(status, 200);
    assert_eq!(headers[header::CONTENT_TYPE], "image/jpeg");
    assert!(
        headers[header::ETAG]
            .to_str()
            .expect("etag")
            .ends_with("-w640\""),
        "{:?}",
        headers[header::ETAG]
    );
    assert_eq!(headers[header::CACHE_CONTROL], "private, max-age=3600");
    let (status, body, _) = env
        .call_with(None, Method::GET, "/images/signin/0?w=0", None)
        .await;
    assert_eq!((status, error_code(&body)), (400, "invalid_width"));
}

/// `TestServerInfoNameFollowsSetting`.
#[tokio::test]
async fn server_info_name_follows_setting() {
    let env = new_env().await;
    let (status, body, _) = env
        .call(
            Method::PATCH,
            "/api/v1/admin/config",
            Some(json!({"KOWNIP_SERVER_NAME": "Living room"})),
        )
        .await;
    assert_eq!(status, 200, "PATCH config: {body}");
    let (_, body, _) = env
        .call_with(None, Method::GET, "/api/v1/server", None)
        .await;
    assert_eq!(str_at(&body, &["name"]), "Living room");
    let (_, body, _) = env.call(Method::GET, "/api/v1/admin/dashboard", None).await;
    assert_eq!(str_at(&body, &["server", "name"]), "Living room");
}

/// The public URL and the sign-in methods apply at once, without a restart.
#[tokio::test]
async fn sign_in_settings_apply_without_a_restart() {
    let env = new_env().await;
    let features = |body: &Value| {
        let passkeys = body["signin"]["methods"]
            .as_array()
            .is_some_and(|m| m.iter().any(|v| v == "passkey"));
        (json!(passkeys), body["oidc_provider"].clone())
    };
    let patch = |value: Value| {
        let env = &env;
        async move {
            let (status, body, _) = env
                .call(Method::PATCH, "/api/v1/admin/config", Some(value))
                .await;
            assert_eq!(status, 200, "PATCH config: {body}");
            body
        }
    };
    let (status, _, _) = env
        .call_with(None, Method::GET, "/.well-known/openid-configuration", None)
        .await;
    assert_eq!(status, 404);

    let body = patch(json!({"KOWNIP_SERVER_PUBLIC_URL": "https://media.example.com"})).await;
    let item = body["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|i| i["key"] == "KOWNIP_SERVER_PUBLIC_URL")
        })
        .cloned()
        .unwrap_or_default();
    assert_eq!(item["restart_required"], false, "{item}");
    let (_, body, _) = env
        .call_with(None, Method::GET, "/api/v1/server", None)
        .await;
    assert_eq!(features(&body), (json!(true), json!(true)));
    let (status, body, _) = env
        .call_with(None, Method::GET, "/.well-known/openid-configuration", None)
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(str_at(&body, &["issuer"]), "https://media.example.com");

    patch(json!({"KOWNIP_ACCOUNTS_SIGNIN_METHODS": "password"})).await;
    let (_, body, _) = env
        .call_with(None, Method::GET, "/api/v1/server", None)
        .await;
    assert_eq!(features(&body), (json!(false), json!(true)));
    let (status, body, _) = env
        .call_with(
            None,
            Method::POST,
            "/api/v1/auth/passkey/start",
            Some(json!({})),
        )
        .await;
    assert!(status >= 400, "{status} {body}");
    assert_eq!(error_code(&body), "passkeys_unavailable");

    patch(json!({"KOWNIP_ACCOUNTS_SIGNIN_METHODS": "both", "KOWNIP_SERVER_PUBLIC_URL": ""})).await;
    let (_, body, _) = env
        .call_with(None, Method::GET, "/api/v1/server", None)
        .await;
    assert_eq!(features(&body), (json!(false), json!(false)));
}

/// `TestUnknownAPIPathsAreJSON`.
#[tokio::test]
async fn unknown_api_paths_are_json() {
    let env = new_env().await;
    for (method, path) in [
        (Method::GET, "/api/v1/nope"),
        (Method::GET, "/api/"),
        (Method::DELETE, "/api/v1/libraries"),
        (Method::GET, "/api/v2/libraries"),
    ] {
        let (status, body, headers) = env.call(method.clone(), path, None).await;
        assert_eq!(status, 404, "{method} {path}: {body}");
        assert_eq!(error_code(&body), "not_found", "{method} {path}");
        assert_eq!(
            headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/json"),
            "{method} {path}"
        );
    }
}

/// `TestInternalErrorsDoNotLeak`.
#[tokio::test]
async fn internal_errors_do_not_leak() {
    let env = new_env().await;
    env.app.db.close().await;
    let (status, body, _) = env.call(Method::GET, "/api/v1/libraries", None).await;
    assert_eq!(status, 500, "{body}");
    assert_eq!(error_code(&body), "internal");
    assert_eq!(str_at(&body, &["error", "message"]), "internal error");
    let logs = env.logs.captured();
    assert!(
        logs.contains("database is closed") || logs.contains("closed"),
        "the cause was not logged:\n{logs}"
    );
}

/// `TestRecovererTurnsPanicsIntoJSON`.
#[tokio::test]
async fn recoverer_turns_panics_into_json() {
    let logs = Arc::new(TestLog::default());
    let router = axum::routing::Router::new()
        .fallback(|| async {
            panic!("boom");
        })
        .layer(axum::middleware::from_fn_with_state(
            Arc::new(TestRequestLog {
                log: Arc::clone(&logs),
            }) as Arc<dyn RequestLog>,
            super::recoverer,
        ));
    let request = Request::builder()
        .uri("/api/v1/x")
        .body(Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("\"internal\""), "{text}");
    assert!(!text.contains("boom"), "{text}");
    assert!(
        logs.captured().contains("boom"),
        "the panic was not logged: {}",
        logs.captured()
    );
}

/// Sends `request` through the env's router and returns the status, the
/// `X-Request-Id` header and the JSON body.
async fn send_raw(env: &Env, request: Request<Body>) -> (u16, String, Value) {
    let response = env.router.clone().oneshot(request).await.expect("response");
    let status = response.status().as_u16();
    let id = response
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (
        status,
        id,
        serde_json::from_slice(&body).unwrap_or(Value::Null),
    )
}

fn is_request_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The server makes its own id, sends it in the header and the error body,
/// and logs it. The client's id is logged as `client_request_id` only.
#[tokio::test]
async fn request_ids_reach_header_body_and_log() {
    let env = new_env().await;
    let request = Request::builder()
        .uri("/api/v1/libraries/nope")
        .header(header::AUTHORIZATION, format!("Bearer {}", env.token))
        .header("x-request-id", "client-abc-123")
        .body(Body::empty())
        .expect("request");
    let (status, id, body) = send_raw(&env, request).await;
    assert_eq!(status, 404, "{body}");
    assert!(is_request_id(&id), "header {id:?}");
    assert_eq!(str_at(&body, &["error", "request_id"]), id);
    assert_eq!(
        body["error"]["details"],
        json!({"resource": "library", "id": "nope"})
    );
    let logs = env.logs.captured();
    assert!(
        logs.contains(&format!("request_id={id}"))
            && logs.contains("client_request_id=client-abc-123"),
        "ids not logged:\n{logs}"
    );

    // A client id that could forge log lines is dropped.
    let request = Request::builder()
        .uri("/api/v1/libraries")
        .header(header::AUTHORIZATION, format!("Bearer {}", env.token))
        .header("x-request-id", "a b\tc")
        .body(Body::empty())
        .expect("request");
    let (status, id, _) = send_raw(&env, request).await;
    assert_eq!(status, 200);
    assert!(is_request_id(&id), "header {id:?}");
    assert!(
        !env.logs.captured().contains("a b"),
        "a raw client id was logged"
    );

    // A 401 and a 500 carry the id too, and the 500's log line names it.
    let request = Request::builder()
        .uri("/api/v1/libraries")
        .body(Body::empty())
        .expect("request");
    let (status, id, body) = send_raw(&env, request).await;
    assert_eq!(status, 401, "{body}");
    assert_eq!(str_at(&body, &["error", "request_id"]), id);

    env.app.db.close().await;
    let request = Request::builder()
        .uri("/api/v1/libraries")
        .header(header::AUTHORIZATION, format!("Bearer {}", env.token))
        .body(Body::empty())
        .expect("request");
    let (status, id, body) = send_raw(&env, request).await;
    assert_eq!(status, 500, "{body}");
    assert!(is_request_id(&id), "header {id:?}");
    assert_eq!(str_at(&body, &["error", "request_id"]), id);
    let logs = env.logs.captured();
    assert!(
        logs.lines()
            .any(|l| l.contains("api: internal error") && l.contains(&format!("request_id={id}"))),
        "the internal error does not name the request:\n{logs}"
    );
}

/// A panic answered by the recoverer carries the request id in the body,
/// the header and the log.
#[tokio::test]
async fn panics_carry_the_request_id() {
    let logs = Arc::new(TestLog::default());
    let router = axum::routing::Router::new()
        .fallback(|| async {
            panic!("boom");
        })
        .layer(axum::middleware::from_fn_with_state(
            Arc::new(TestRequestLog {
                log: Arc::clone(&logs),
            }) as Arc<dyn RequestLog>,
            super::recoverer,
        ))
        .layer(axum::middleware::from_fn(
            moss_platform::api::requestid::assign,
        ));
    let request = Request::builder()
        .uri("/api/v1/x")
        .body(Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let id = response
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    assert!(is_request_id(&id), "header {id:?}");
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let body: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(str_at(&body, &["error", "request_id"]), id);
    assert!(
        logs.captured().contains(&format!("request_id={id}")),
        "the panic log does not name the request: {}",
        logs.captured()
    );
}

/// `TestAccessLogCoversAPIRequestsOnly`.
#[tokio::test]
async fn access_log_covers_api_requests_only() {
    let env = new_env().await;
    env.call(Method::GET, "/api/v1/libraries", None).await;
    let logs = env.logs.captured();
    assert!(
        logs.contains("path=/api/v1/libraries") && logs.contains("status=200"),
        "API request not logged:\n{logs}"
    );
    assert!(
        !logs.contains("/video/"),
        "a media request was logged:\n{logs}"
    );
}

/// `TestConfigEndpoint`.
#[tokio::test]
async fn config_endpoint() {
    let env = new_env().await;
    let (status, body, _) = env.call(Method::GET, "/api/v1/admin/config", None).await;
    assert_eq!(status, 200, "{body}");
    let items = body["items"].as_array().expect("config items");
    assert!(!items.is_empty());

    let (status, body, _) = env
        .call(
            Method::PATCH,
            "/api/v1/admin/config",
            Some(json!({"KOWNIP_PLAYBACK_LINK_TTL": "1h"})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        env.app.playback_link_ttl(),
        moss_platform::timestamp::HOUR,
        "the playback ttl did not apply live"
    );

    let (status, body, _) = env
        .call(
            Method::PATCH,
            "/api/v1/admin/config",
            Some(json!({"KOWNIP_PLAYBACK_LINK_TTL": null})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        env.app.playback_link_ttl(),
        config::DEFAULT_PLAYBACK_LINK_TTL,
        "the ttl after a reset"
    );
}

/// `TestUserAdminIsAdminOnly`.
#[tokio::test]
async fn user_admin_is_admin_only() {
    let mut env = new_env().await;
    let plain = env.sign_in("plain", false).await;
    let (status, body, _) = env
        .call_with(Some(&plain), Method::GET, "/api/v1/admin/users", None)
        .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(error_code(&body), "forbidden");
    let (status, _, _) = env
        .call_with(None, Method::GET, "/api/v1/admin/users", None)
        .await;
    assert_eq!(status, 401);
}

/// `TestAccessRoutesAreAdminOnly`.
#[tokio::test]
async fn access_routes_are_admin_only() {
    let mut env = new_env().await;
    let plain = env.sign_in("plain", false).await;
    for (method, path) in [
        (Method::GET, "/api/v1/admin/roles"),
        (Method::POST, "/api/v1/admin/roles"),
        (Method::GET, "/api/v1/admin/users/x/roles"),
        (Method::GET, "/api/v1/admin/libraries/x/access"),
    ] {
        let (status, _, _) = env
            .call_with(Some(&plain), method.clone(), path, Some(json!({})))
            .await;
        assert_eq!(status, 403, "{method} {path} as a non-admin");
    }
}

/// `TestUserAdminEndpoints`.
#[tokio::test]
async fn user_admin_endpoints() {
    let env = new_env().await;
    let (status, body, _) = env
        .call(
            Method::POST,
            "/api/v1/admin/users",
            Some(json!({
                "username": "bob", "display_name": "Bob",
                "password": "correct horse battery",
            })),
        )
        .await;
    assert_eq!(status, 201, "{body}");
    assert_eq!(str_at(&body, &["username"]), "bob");
    assert!(
        body.get("password").is_none() && !str_at(&body, &["id"]).contains('$'),
        "response leaks credentials: {body}"
    );
    let id = str_at(&body, &["id"]).to_string();

    let (status, body, _) = env
        .call(
            Method::POST,
            "/api/v1/admin/users",
            Some(json!({"username": "bob", "password": "correct horse battery"})),
        )
        .await;
    assert_eq!((status, error_code(&body)), (409, "username_taken"));

    let (status, body, _) = env
        .call(
            Method::POST,
            "/api/v1/admin/users",
            Some(json!({"username": "Bad Name", "password": "correct horse battery"})),
        )
        .await;
    assert_eq!((status, error_code(&body)), (400, "invalid_user"));
    assert_eq!(str_at(&body, &["error", "details", "field"]), "username");

    let (status, body, _) = env
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{id}"),
            Some(json!({"display_name": "Robert", "is_admin": true})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(str_at(&body, &["display_name"]), "Robert");
    assert_eq!(body["is_admin"], json!(true));

    let (status, _, _) = env
        .call(Method::GET, "/api/v1/admin/users/nope", None)
        .await;
    assert_eq!(status, 404);

    // Pagination: admin, bob.
    let (status, body, _) = env
        .call(Method::GET, "/api/v1/admin/users?limit=1", None)
        .await;
    let items = body["items"].as_array().cloned().unwrap_or_default();
    let cursor = str_at(&body, &["next_cursor"]).to_string();
    assert_eq!((status, items.len()), (200, 1), "{body}");
    assert!(!cursor.is_empty(), "{body}");

    let (status, body, _) = env
        .call(
            Method::GET,
            &format!("/api/v1/admin/users?limit=1&cursor={cursor}"),
            None,
        )
        .await;
    let items = body["items"].as_array().cloned().unwrap_or_default();
    assert_eq!((status, items.len()), (200, 1), "{body}");
    assert_eq!(
        items[0]["username"].as_str(),
        Some("bob"),
        "the second page: {body}"
    );

    let (status, _, _) = env
        .call(Method::GET, "/api/v1/admin/users?cursor=!!", None)
        .await;
    assert_eq!(status, 400);
}

/// `TestLastAdminAndSessionRevocation`.
#[tokio::test]
async fn last_admin_and_session_revocation() {
    let mut env = new_env().await;
    let (_, list, _) = env.call(Method::GET, "/api/v1/admin/users", None).await;
    let admin_id = str_at(&list["items"][0], &["id"]).to_string();

    for patch in [json!({"is_admin": false}), json!({"disabled": true})] {
        let (status, body, _) = env
            .call(
                Method::PATCH,
                &format!("/api/v1/admin/users/{admin_id}"),
                Some(patch.clone()),
            )
            .await;
        assert_eq!(
            (status, error_code(&body)),
            (409, "last_admin"),
            "patch {patch}: {body}"
        );
    }

    let victim = env.sign_in("victim", false).await;
    let (_, body, _) = env
        .call(Method::GET, "/api/v1/admin/users?limit=200", None)
        .await;
    let victim_id = body["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["username"] == json!("victim"))
                .and_then(|item| item["id"].as_str().map(str::to_string))
        })
        .expect("victim in the list");
    let (status, _, _) = env
        .call_with(Some(&victim), Method::GET, "/api/v1/auth/me", None)
        .await;
    assert_eq!(status, 200);
    let (status, _, _) = env
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{victim_id}"),
            Some(json!({"disabled": true})),
        )
        .await;
    assert_eq!(status, 200);
    let (status, _, _) = env
        .call_with(Some(&victim), Method::GET, "/api/v1/auth/me", None)
        .await;
    assert_eq!(status, 401, "a disabled user is still signed in");
}

/// `TestRoleCRUD`.
#[tokio::test]
async fn role_crud() {
    let env = new_env().await;
    let id = env.new_role("family").await;

    let (status, body, _) = env
        .call(
            Method::POST,
            "/api/v1/admin/roles",
            Some(json!({"name": "family"})),
        )
        .await;
    assert_eq!((status, error_code(&body)), (409, "role_name_taken"));
    let (status, body, _) = env
        .call(
            Method::POST,
            "/api/v1/admin/roles",
            Some(json!({"name": "Not Valid"})),
        )
        .await;
    assert_eq!((status, error_code(&body)), (400, "invalid_role"));
    let other = env.new_role("guests").await;
    let (status, body, _) = env
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/roles/{other}"),
            Some(json!({"name": "family"})),
        )
        .await;
    assert_eq!(status, 409, "rename onto a taken name: {body}");
    let (status, _, _) = env
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/roles/{id}"),
            Some(json!({"name": "family"})),
        )
        .await;
    assert_eq!(status, 200, "rename to its own name");
    let (status, body, _) = env
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/roles/{id}"),
            Some(json!({"name": "kin"})),
        )
        .await;
    assert_eq!((status, str_at(&body, &["name"])), (200, "kin"));
    let (status, _, _) = env
        .call(
            Method::PATCH,
            "/api/v1/admin/roles/nope",
            Some(json!({"name": "x"})),
        )
        .await;
    assert_eq!(status, 404);

    let (_, list, _) = env.call(Method::GET, "/api/v1/admin/roles", None).await;
    let items = list["items"].as_array().cloned().unwrap_or_default();
    assert_eq!(items.len(), 2, "{list}");
    assert_eq!(items[0]["name"].as_str(), Some("guests"));

    let (status, _, _) = env
        .call(Method::DELETE, &format!("/api/v1/admin/roles/{id}"), None)
        .await;
    assert_eq!(status, 204);
    let (status, _, _) = env
        .call(Method::DELETE, &format!("/api/v1/admin/roles/{id}"), None)
        .await;
    assert_eq!(status, 404);
}

/// `TestUserRolesReplaceSemantics`.
#[tokio::test]
async fn user_roles_replace_semantics() {
    let mut env = new_env().await;
    env.sign_in("carol", false).await;
    let uid = env.user_id("carol").await;
    let a = env.new_role("a").await;
    let b = env.new_role("b").await;
    let path = format!("/api/v1/admin/users/{uid}/roles");

    let (status, body, _) = env
        .call(Method::PUT, &path, Some(json!({"role_ids": [a, b, a]})))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(strs(&body, "role_ids").len(), 2, "{body}");

    let (_, body, _) = env
        .call(Method::PUT, &path, Some(json!({"role_ids": [b]})))
        .await;
    assert_eq!(strs(&body, "role_ids"), vec![b.clone()]);

    let (status, _, _) = env
        .call(Method::PUT, &path, Some(json!({"role_ids": [a, "ghost"]})))
        .await;
    assert_eq!(status, 404);
    let (_, body, _) = env.call(Method::GET, &path, None).await;
    assert_eq!(strs(&body, "role_ids"), vec![b.clone()]);

    let (status, _, _) = env
        .call(
            Method::PUT,
            "/api/v1/admin/users/ghost/roles",
            Some(json!({"role_ids": []})),
        )
        .await;
    assert_eq!(status, 404);
    let (status, body, _) = env.call(Method::PUT, &path, Some(json!({}))).await;
    assert_eq!((status, error_code(&body)), (400, "invalid_access"));
    let (_, body, _) = env
        .call(Method::PUT, &path, Some(json!({"role_ids": []})))
        .await;
    assert!(strs(&body, "role_ids").is_empty());
}

// --- jobs and the dashboard -------------------------------------------

impl Env {
    /// Polls `path` until its `state` is `want`.
    pub(crate) async fn wait_state(&self, path: &str, want: &str) -> Value {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let (status, job, _) = self.call(Method::GET, path, None).await;
            if status == 200 && str_at(&job, &["state"]) == want {
                return job;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "GET {path}: state {:?} after 5s, want {want:?} (status {status})",
                str_at(&job, &["state"])
            );
            tokio::time::sleep(std::time::Duration::from_millis(3)).await;
        }
    }
}

/// `TestJobRoutesNeedAnAdministrator`.
#[tokio::test]
async fn job_routes_need_an_administrator() {
    let mut env = new_env().await;
    let user = env.sign_in("viewer", false).await;
    for (method, path) in [
        (Method::GET, "/api/v1/jobs"),
        (Method::GET, "/api/v1/jobs/x"),
        (Method::GET, "/api/v1/jobs/x/logs"),
        (Method::GET, "/api/v1/jobs/x/tasks"),
        (Method::POST, "/api/v1/jobs/x/cancel"),
        (Method::POST, "/api/v1/jobs/x/pause"),
        (Method::POST, "/api/v1/jobs/x/resume"),
        (Method::POST, "/api/v1/jobs/x/promote"),
        (Method::GET, "/api/v1/tasks/x"),
        (Method::POST, "/api/v1/tasks/x/retry"),
        (Method::GET, "/api/v1/admin/queue"),
        (Method::GET, "/api/v1/admin/queue/logs/stream"),
        (Method::POST, "/api/v1/admin/search/reindex"),
        (Method::POST, "/api/v1/libraries/x/scan"),
        (Method::GET, "/api/v1/libraries/x/scan"),
        (Method::POST, "/api/v1/libraries/x/metadata/refresh"),
        (Method::GET, "/api/v1/libraries/x/metadata/refresh"),
        (Method::POST, "/api/v1/metadata/x/refresh"),
        (Method::GET, "/api/v1/libraries/x/files"),
    ] {
        let (status, body, _) = env.call_with(None, method.clone(), path, None).await;
        assert_eq!(status, 401, "{method} {path} without a session");
        assert_eq!(error_code(&body), "unauthenticated", "{method} {path}");
        let (status, body, _) = env.call_with(Some(&user), method.clone(), path, None).await;
        assert_eq!(status, 403, "{method} {path} as a user: {body}");
        assert_eq!(error_code(&body), "forbidden", "{method} {path}");
    }
}

/// `TestScanJobIsListedOnTheDashboard`.
#[tokio::test]
async fn scan_job_is_listed_on_the_dashboard() {
    let env = new_env().await;
    let (library, _) = env.new_library(&["Tiny Film (2020).mkv"]).await;
    let (status, _, _) = env
        .call(
            Method::POST,
            &format!("/api/v1/libraries/{library}/scan"),
            None,
        )
        .await;
    assert_eq!(status, 202);
    env.wait_state(&format!("/api/v1/libraries/{library}/scan"), "completed")
        .await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let (_, dash, _) = env
            .call(Method::GET, "/api/v1/admin/dashboard?jobs=10", None)
            .await;
        let jobs = &dash["jobs"];
        let recent = jobs["recent"].as_array().cloned().unwrap_or_default();
        let found = recent.iter().any(|job| {
            job["kind"] == json!("scan")
                && job["state"] == json!("completed")
                && num_at(jobs, &["running"]) == 0.0
                && num_at(jobs, &["queued"]) == 0.0
        });
        if found {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "dashboard jobs = {jobs}, want the finished scan"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

/// `TestWebAppLeavesTheAPIAlone`.
#[tokio::test]
async fn web_app_leaves_the_api_alone() {
    let web = std::env::temp_dir().join(format!(
        "moss-webapp-api-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(web.join("assets")).expect("web dir");
    std::fs::write(web.join("index.html"), "<!doctype html>").expect("index");
    let env = new_env_with(|cfg| {
        cfg.web_dir = web.to_string_lossy().into_owned();
    })
    .await;
    let (status, body, _) = env
        .call_with(None, Method::GET, "/api/v1/server", None)
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(str_at(&body, &["spec_version"]), SPEC_VERSION);
    let (status, body, _) = env.call_with(None, Method::GET, "/api/v1/nope", None).await;
    assert_eq!(status, 404, "unknown API path: {body}");
    assert_eq!(error_code(&body), "not_found");
}

// --- the job route contract -------------------------------------------

/// The documented responses of one operation, from `api/openapi.yaml`.
fn documented_statuses(spec: &serde_yaml::Value, operation: &str) -> Vec<String> {
    let (method, path) = operation.split_once(' ').expect("METHOD /path");
    let method = method.to_lowercase();
    let responses = spec["paths"][path][method.as_str()]["responses"]
        .as_mapping()
        .cloned()
        .unwrap_or_default();
    responses
        .keys()
        .filter_map(|key| key.as_str().map(str::to_string))
        .collect()
}

impl Env {
    /// One request that must answer a status the spec documents for its
    /// operation, as Go's `contractCall` checked.
    pub(crate) async fn contract_call(
        &self,
        spec: &serde_yaml::Value,
        operation: &str,
        path: &str,
        body: Option<Value>,
        want: u16,
    ) -> Value {
        // The operation's method comes from the spec key.
        let (method, _) = operation.split_once(' ').expect("METHOD /path");
        let method = match method {
            "POST" => Method::POST,
            "PATCH" => Method::PATCH,
            _ => Method::GET,
        };
        let (status, response, _) = self.call(method, path, body).await;
        let documented = documented_statuses(spec, operation);
        assert!(
            documented.iter().any(|code| code == &status.to_string()),
            "{operation}: status {status} is not documented ({documented:?}): {response}"
        );
        assert_eq!(status, want, "{operation} {path}: {response}");
        response
    }
}

/// `TestContractJobRoutesMatchTheSpec`.
#[tokio::test]
async fn contract_job_routes_match_the_spec() {
    let raw = std::fs::read_to_string(super::tests::SPEC_PATH).expect("read spec");
    let spec: serde_yaml::Value = serde_yaml::from_str(&raw).expect("parse spec");
    let env = new_env().await;
    let (library, _) = env.new_library(&["Tiny Film (2020).mkv"]).await;

    let scan = env
        .contract_call(
            &spec,
            "POST /api/v1/libraries/{id}/scan",
            &format!("/api/v1/libraries/{library}/scan"),
            None,
            202,
        )
        .await;
    assert!(scan.get("promoted").is_some(), "scan job = {scan}");
    assert_eq!(str_at(&scan, &["priority"]), "requested");
    assert!(scan.get("tasks").is_some(), "scan job = {scan}");
    let job_path = format!("/api/v1/jobs/{}", str_at(&scan, &["id"]));
    let done = env
        .wait_state(&format!("/api/v1/libraries/{library}/scan"), "completed")
        .await;
    assert_eq!(str_at(&done, &["id"]), str_at(&scan, &["id"]));
    env.contract_call(
        &spec,
        "GET /api/v1/libraries/{id}/scan",
        &format!("/api/v1/libraries/{library}/scan"),
        None,
        200,
    )
    .await;
    env.contract_call(&spec, "GET /api/v1/jobs/{id}", &job_path, None, 200)
        .await;
    let list = env
        .contract_call(
            &spec,
            "GET /api/v1/jobs",
            "/api/v1/jobs?state=completed",
            None,
            200,
        )
        .await;
    assert!(
        list["items"]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
        "jobs = {list}"
    );
    let logs = env
        .contract_call(
            &spec,
            "GET /api/v1/jobs/{id}/logs",
            &format!("{job_path}/logs"),
            None,
            200,
        )
        .await;
    assert!(
        logs["items"]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
        "a finished scan has no stored log lines: {logs}"
    );
    env.contract_call(
        &spec,
        "GET /api/v1/jobs/{id}/tasks",
        &format!("{job_path}/tasks"),
        None,
        200,
    )
    .await;
    env.contract_call(
        &spec,
        "GET /api/v1/jobs/{id}/tasks",
        "/api/v1/jobs/nope/tasks",
        None,
        404,
    )
    .await;
    for action in ["promote", "cancel", "pause", "resume"] {
        let operation = match action {
            "promote" => "POST /api/v1/jobs/{id}/promote",
            "cancel" => "POST /api/v1/jobs/{id}/cancel",
            "pause" => "POST /api/v1/jobs/{id}/pause",
            _ => "POST /api/v1/jobs/{id}/resume",
        };
        env.contract_call(&spec, operation, &format!("{job_path}/{action}"), None, 409)
            .await;
    }
}

// --- request options (T8) ---------------------------------------------------

/// A film guide row for requests.
async fn film_title(env: &Env, provider_id: &str) -> String {
    let mut title = crate::catalog::TitleMetadata {
        kind: "movie".into(),
        provider: "tmdb".into(),
        provider_id: provider_id.into(),
        title: "Asked Film".into(),
        ..crate::catalog::TitleMetadata::default()
    };
    env.app
        .store
        .upsert_title_metadata(&mut title)
        .await
        .expect("title");
    let profile: moss_release::Profile = serde_json::from_value(json!({
        "name": "HD",
        "items": [{"qualities": ["webdl-1080p"], "allowed": true}],
        "cutoff": 0,
        "upgrade_allowed": false,
        "formats": {"min": 0, "cutoff": 0, "min_upgrade": 1},
    }))
    .expect("profile");
    // One profile, for requests to take by default.
    let _ = crate::acquisition::quality::Store::new(env.app.db.clone())
        .create_profile("p1", &profile, moss_platform::timestamp::Timestamp::now())
        .await;
    title.id
}

#[tokio::test]
async fn request_options_and_advanced_fields_follow_the_role() {
    let mut env = new_env().await;
    let films = env.create_library("Films", "movies").await;
    let kids = env.create_library("Kids", "movies").await;
    let meta = film_title(&env, "77").await;
    let bob = env.sign_in("bob", false).await;
    let bob_id = env.user_id("bob").await;
    env.app
        .access
        .set_library_access(&kids, &[], std::slice::from_ref(&bob_id))
        .await
        .expect("grant");
    let options_path = format!("/api/v1/requests/options?metadata_id={meta}");

    // An administrator sees every library and the advanced choices.
    let (status, body, _) = env.call(Method::GET, &options_path, None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["advanced"], json!(true));
    let ids: Vec<&str> = body["libraries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [films.as_str(), kids.as_str()]);
    assert_eq!(body["libraries"][0]["default"], json!(true));
    assert_eq!(str_at(&body, &["defaults", "library_id"]), films);
    assert_eq!(body["defaults"]["search"], json!(true));
    assert_eq!(
        str_at(&body, &["defaults", "minimum_availability"]),
        "released"
    );
    assert!(body["profiles"].is_array() && body["clients"].is_array());

    // A basic user sees only the libraries they may see, no advanced lists.
    let (status, body, _) = env
        .call_with(Some(&bob), Method::GET, &options_path, None)
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["advanced"], json!(false));
    let ids: Vec<&str> = body["libraries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [kids.as_str()]);
    for list in ["profiles", "clients", "tags"] {
        assert_eq!(body[list], json!([]), "{list}");
    }
    let (status, body, _) = env
        .call_with(Some(&bob), Method::GET, "/api/v1/requests/options", None)
        .await;
    assert_eq!((status, error_code(&body)), (400, "invalid_request"));

    // Only the title: the defaults, into the library the user sees.
    let (status, body, _) = env
        .call_with(
            Some(&bob),
            Method::POST,
            "/api/v1/requests",
            Some(json!({ "metadata_id": meta })),
        )
        .await;
    assert_eq!(status, 201, "{body}");
    assert_eq!(str_at(&body, &["library_id"]), kids);
    assert_eq!(body["options"]["search"], json!(true));
    let first = str_at(&body, &["id"]).to_string();
    // Waiting for approval: nothing is added and nothing searched.
    assert_eq!(body["state"], json!("pending"));
    assert_eq!(body["title_id"], Value::Null, "{body}");
    assert_eq!(body["searching"], json!(false));

    // One open request per film and library.
    let (status, body, _) = env
        .call_with(
            Some(&bob),
            Method::POST,
            "/api/v1/requests",
            Some(json!({ "metadata_id": meta })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (409, "request_exists"),
        "{body}"
    );
    assert_eq!(str_at(&body, &["error", "details", "request_id"]), first);

    // Every advanced field needs the permission.
    for (field, value) in [
        ("profile_id", json!("p")),
        ("client_id", json!("c")),
        ("tags", json!(["kids"])),
        ("folder", json!("Mine")),
        ("search", json!(false)),
        ("monitor", json!("all")),
        ("monitor_new_seasons", json!("all")),
        ("series_type", json!("standard")),
        ("minimum_availability", json!("released")),
    ] {
        let mut request = json!({ "metadata_id": meta });
        request[field] = value;
        let (status, body, _) = env
            .call_with(Some(&bob), Method::POST, "/api/v1/requests", Some(request))
            .await;
        assert_eq!(
            (status, error_code(&body)),
            (403, "missing_permission"),
            "{field}: {body}"
        );
        assert_eq!(
            str_at(&body, &["error", "details", "permission"]),
            "request_advanced"
        );
        assert_eq!(str_at(&body, &["error", "details", "field"]), field);
    }

    // An administrator gives the permission.
    let (status, body, _) = env
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{bob_id}"),
            Some(json!({ "permissions": ["nope"] })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (400, "invalid_request"),
        "{body}"
    );
    let (status, body, _) = env
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{bob_id}"),
            Some(json!({ "permissions": ["request_advanced"] })),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["permissions"], json!(["request_advanced"]));
    let (_, list, _) = env.call(Method::GET, "/api/v1/admin/users", None).await;
    let admin = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == "admin")
        .unwrap();
    assert_eq!(
        admin["permissions"],
        json!(["request_advanced"]),
        "an administrator has it"
    );

    let (status, body, _) = env
        .call_with(Some(&bob), Method::GET, &options_path, None)
        .await;
    assert_eq!(
        (status, body["advanced"].clone()),
        (200, json!(true)),
        "{body}"
    );
    let (status, body, _) = env
        .call_with(
            Some(&bob),
            Method::DELETE,
            &format!("/api/v1/requests/{first}"),
            None,
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let (status, body, _) = env
        .call_with(
            Some(&bob),
            Method::POST,
            "/api/v1/requests",
            Some(json!({
                "metadata_id": meta, "tags": ["Kids"], "search": false,
                "minimum_availability": "announced",
            })),
        )
        .await;
    assert_eq!(status, 201, "{body}");
    assert_eq!(body["options"]["tags"], json!(["kids"]));
    assert_eq!(body["options"]["minimum_availability"], json!("announced"));

    // A bad value is refused with the allowed list.
    let (status, body, _) = env
        .call_with(
            Some(&bob),
            Method::POST,
            "/api/v1/requests",
            Some(json!({ "metadata_id": meta, "minimum_availability": "soon" })),
        )
        .await;
    assert_eq!(
        (status, error_code(&body)),
        (400, "invalid_request"),
        "{body}"
    );
    assert_eq!(
        str_at(&body, &["error", "details", "field"]),
        "minimum_availability"
    );

    // Taking the permission away.
    let (status, body, _) = env
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{bob_id}"),
            Some(json!({ "permissions": [] })),
        )
        .await;
    assert_eq!(
        (status, body["permissions"].clone()),
        (200, json!([])),
        "{body}"
    );
}

#[tokio::test]
async fn an_administrators_request_adds_the_film_at_once() {
    let env = new_env().await;
    let films = env.create_library("Films", "movies").await;
    let meta = film_title(&env, "79").await;
    let (status, body, _) = env
        .call(
            Method::POST,
            "/api/v1/requests",
            Some(json!({ "metadata_id": meta, "library_id": films, "search": false })),
        )
        .await;
    assert_eq!(status, 201, "{body}");
    assert_eq!(body["state"], json!("wanted"));
    assert_eq!(body["searching"], json!(true));
    let title_id = str_at(&body, &["title_id"]).to_string();
    let (status, movie, _) = env
        .call(Method::GET, &format!("/api/v1/movies/{title_id}"), None)
        .await;
    assert_eq!(status, 200, "{movie}");
    assert_eq!(movie["title"], json!("Asked Film"), "{movie}");
}

/// One test per refused folder shape, then a taken one.
#[tokio::test]
async fn bad_request_folders_are_refused() {
    let env = new_env().await;
    let (library, _) = env.new_library(&["Taken/old.mkv"]).await;
    let meta = film_title(&env, "78").await;
    let long = "x".repeat(256);
    for (case, folder) in [
        ("empty", ""),
        ("a slash", "/"),
        ("a slash inside", "a/b"),
        ("a backslash", "a\\b"),
        ("dot dot", ".."),
        ("dot", "."),
        ("a control character", "a\u{7}b"),
        ("a newline", "a\nb"),
        ("too long", long.as_str()),
    ] {
        let (status, body, _) = env
            .call(
                Method::POST,
                "/api/v1/requests",
                Some(json!({
                    "metadata_id": meta, "library_id": library,
                    "folder": folder, "search": false,
                })),
            )
            .await;
        assert_eq!(
            (status, error_code(&body)),
            (400, "invalid_request"),
            "{case}: {body}"
        );
        assert_eq!(
            str_at(&body, &["error", "details", "field"]),
            "folder",
            "{case}"
        );
    }
    let (status, body, _) = env
        .call(
            Method::POST,
            "/api/v1/requests",
            Some(json!({
                "metadata_id": meta, "library_id": library,
                "folder": "Taken", "search": false,
            })),
        )
        .await;
    assert_eq!((status, error_code(&body)), (409, "folder_taken"), "{body}");
    assert_eq!(str_at(&body, &["error", "details", "path"]), "Taken");
    let (status, body, _) = env
        .call(
            Method::POST,
            "/api/v1/requests",
            Some(json!({
                "metadata_id": meta, "library_id": library,
                "folder": "Asked Film (2020)", "search": false,
            })),
        )
        .await;
    assert_eq!(status, 201, "{body}");
    assert_eq!(body["options"]["folder"], json!("Asked Film (2020)"));
}

#[tokio::test]
async fn refreshing_the_metadata_of_an_unknown_library_is_a_404() {
    let env = new_env().await;
    let (status, body, _) = env
        .call(
            Method::POST,
            "/api/v1/libraries/no-such-library/metadata/refresh",
            None,
        )
        .await;
    assert_eq!((status, error_code(&body)), (404, "not_found"), "{body}");
}

/// Each app opens on-demand files on its own runtime, also after an earlier
/// app in the process and its runtime are gone.
#[test]
fn an_app_opens_on_demand_files_on_its_own_runtime() {
    use moss_vodengine::storage::stream::{Marker, OpenError, Unavailable};
    for _ in 0..2 {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("runtime");
        let opened = runtime.block_on(async {
            let env = new_env().await;
            let opener = Arc::clone(&env.app.opener);
            let marker = Marker::Usenet {
                server: "127.0.0.1:1:nobody".into(),
                layout: "AAAA".into(),
                size: 1,
                name: "a.mkv".into(),
                job: None,
            };
            let opened = tokio::task::spawn_blocking(move || opener.open(&marker).map(|_| ()));
            opened.await.expect("open task")
        });
        assert_eq!(
            opened,
            Err(OpenError::Unavailable(Unavailable::ProviderRemoved))
        );
    }
}
