//! The HTTP surface of moss. It mounts every feature's routes in one place so
//! the full route list can be pinned by a test. Port of `internal/server`.
//!
//! Reserved prefixes: `/api/` answers JSON only, `/video/` is vod's media
//! handler, `/images/` serves artwork, `/healthz` is the health check,
//! `/metrics` is the Prometheus scrape endpoint, `/oidc/` is the OpenID Connect
//! browser endpoints. Anything else is left for the
//! web UI.

mod login_codes;
mod oidc;
mod oidc_flow;
mod oidc_logout;
mod oidc_token;
pub mod openapi;
mod passkeys;
pub mod playback;
pub mod video;
pub mod webapp;

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use http::{header, HeaderValue, StatusCode};
use serde::{Deserialize, Serialize};

use crate::accounts::{auth, preferences, users};
use crate::platform::api::requestid::RequestId;
use crate::platform::api::{self, Failure};
use crate::platform::config::publicurl::Features;
use crate::platform::db::Db;
use crate::platform::http::client_addr::{self, TrustedProxies};
use crate::platform::identity;
use crate::platform::metrics::scrape::ScrapeAccess;
use crate::platform::metrics::Registry;
use crate::timestamp::Timestamp;

/// `info.version` of `api/openapi.yaml`, the contract this binary serves. The
/// spec test fails when the two drift apart.
pub const SPEC_VERSION: &str = "0.46.0";

/// The metadata sources and whether each is configured, read on every
/// dashboard request.
pub type MetadataProvidersFn = Arc<dyn Fn() -> Vec<(String, bool)> + Send + Sync>;

/// What a server needs from the rest of the program.
#[derive(Clone)]
pub struct Deps {
    /// The database the health check pings.
    pub db: Db,
    /// The users service.
    pub users: Arc<users::Service>,
    /// The sign-in service.
    pub auth: Arc<auth::Service>,
    /// Passkey ceremonies and storage.
    pub passkeys: Arc<crate::accounts::passkeys::Service>,
    /// The one-time login codes service.
    pub login_codes: Arc<crate::accounts::logincodes::Service>,
    /// The live sign-in settings: the public URL, passkeys and the OpenID
    /// Connect provider. Read per request, so a settings change shows at once.
    pub signin: Arc<crate::accounts::signin::SignIn>,
    /// The OpenID Connect clients; always available.
    pub oidc_clients: Arc<crate::accounts::oidc::clients::Clients>,
    /// The preferences handler.
    pub preferences: Arc<preferences::Handler>,
    /// The catalog store.
    pub catalog: Option<Arc<crate::catalog::Store>>,
    /// Background downloads for missing stills.
    pub still_fetcher: Option<Arc<dyn crate::catalog::StillFetcher>>,
    /// The task scheduler; when set, the job, task and queue routes are served.
    pub scheduler: Option<Arc<crate::platform::tasks::Scheduler>>,
    /// The metadata tasks; when set, the metadata refresh routes are served.
    pub metadata: Option<Arc<crate::metadata::Tasks>>,
    /// The search handler; when set, the search routes are served.
    pub search: Option<Arc<crate::search::Handler>>,
    /// The admin search handler; when set, `GET /api/v1/admin/search` is served.
    pub admin_search: Option<Arc<crate::admin::adminsearch::Handler>>,
    /// The index rebuild starter; when set, the reindex route is served.
    pub reindex: Option<Arc<dyn crate::admin::jobsapi::ReindexStarter>>,
    /// The `.strm` export; when set, its rebuild route is served.
    pub strm: Option<Arc<dyn crate::admin::jobsapi::StrmStarter>>,
    /// The playback start handler; when set, `POST /api/v1/items/{id}/playback`
    /// is served.
    pub playback: Option<Arc<crate::playback::start::Handler>>,
    /// The watch-progress handler; when set, the progress and
    /// continue-watching routes are served.
    pub progress: Option<Arc<crate::playback::progress::http::Handler>>,
    /// The playback activity recorder; when set, `GET /api/v1/activity` is
    /// served.
    pub activity: Option<Arc<crate::playback::activity::Recorder>>,
    /// The `/video/` mount; when set, vod serves signed media requests.
    pub video: Option<Arc<crate::server::video::VideoMount>>,
    /// The original-file downloads; when set, `POST /api/v1/files/{id}/download`
    /// is served (the link it issues is served by `video`).
    pub downloads: Option<Arc<crate::playback::download::Downloads>>,
    /// Other apps' access: when set, the `/x/` per-file URLs and the
    /// access-key admin routes are served.
    pub exports: Option<Arc<crate::export::Exports>>,
    /// The access service, used to scope what a user may see.
    pub access: Option<Arc<crate::accounts::access::Service>>,
    /// `KOWNIP_SERVER_DATA_DIR`.
    pub data_dir: String,
    /// `KOWNIP_SERVER_WEB_DIR`; empty serves no web app.
    pub web_dir: String,
    /// `KOWNIP_SERVER_NAME`; empty for none. Read per request, so a settings
    /// change shows at once.
    pub server_name: Arc<dyn Fn() -> String + Send + Sync>,
    /// The build version clients show.
    pub version: String,
    /// When the app was built; the dashboard reports uptime from it.
    pub started_at: Timestamp,
    /// The metadata sources this build registers and whether each is
    /// configured, for the dashboard.
    pub metadata_providers: MetadataProvidersFn,
    /// The metrics registry `/metrics` renders.
    pub metrics: Arc<Registry>,
    /// The live trusted proxy list the client address resolver reads.
    pub trusted_proxies: Arc<TrustedProxies>,
    /// Who may read `/metrics`.
    pub scrape_access: Arc<ScrapeAccess>,
    /// The dashboard's process memory figures; `None` reports none.
    pub memory: Option<Arc<dyn crate::admin::dashboard::MemoryStats>>,
    /// The settings service; when set, `GET` and `PATCH
    /// /api/v1/admin/config` are served.
    pub settings: Option<Arc<crate::admin::settings::service::Service>>,
    /// The metrics history; when set, `GET /api/v1/admin/metrics` is served.
    pub metrics_history: Option<Arc<crate::admin::metricshistory::Ring>>,
    /// Mounts the admin file browser at `GET /api/v1/admin/fs`.
    pub fs: bool,
    /// The server timers and the library lister; when set, the schedules
    /// route is served.
    pub schedules: Option<(
        Arc<crate::admin::schedules::Registry>,
        Arc<dyn crate::scan::LibraryLister>,
    )>,
    /// The hardware section's source; when set, the hardware route is served.
    pub hardware_source: Option<Arc<dyn crate::admin::hardware::Source>>,
    /// The streams section's sessions; when set, the streams route is served
    /// and the dashboard's streams section is filled.
    pub streams_source: Option<Arc<dyn crate::admin::streams::Source>>,
    /// The streams section's saved positions.
    pub streams_positions: Option<Arc<dyn crate::admin::streams::Positions>>,
    /// Mounts the user administration routes. It needs `access`.
    pub useradmin: bool,
    /// The Lounge Rooms, told when access or a library changes.
    pub lounges: Option<crate::lounge::registry::Registry>,
    /// Mounts the role and library-grant administration routes.
    pub accessadmin: bool,
    /// The scan/metadata busy check a library delete goes through.
    pub libraries_busy: Option<Arc<dyn crate::catalog::libraries::Busy>>,
    /// Drops vod's cache for a deleted file.
    pub libraries_invalidator: Option<Arc<dyn crate::catalog::libraries::Invalidator>>,
    /// The scan interval a library created without one gets.
    pub library_scan_schedule: Option<Arc<dyn Fn() -> String + Send + Sync>>,
    /// The stored log and the report; when set, the admin log and
    /// diagnostics routes are served.
    pub diagnostics: Option<Arc<crate::admin::diagnostics::Diagnostics>>,
    /// Issues users sent; when set, the issue routes are served.
    pub issues: Option<Arc<crate::admin::issues::Service>>,
    /// The admin segment routes (`/api/v1/admin/segments/...`).
    pub segments: Option<Arc<crate::segments::http::Handler>>,
    /// Data licence lines shown in `GET /api/v1/server` (the IntroDB ODbL
    /// line while that source is on).
    pub attributions: Vec<String>,
    /// Title requests (`/api/v1/requests`, `/api/v1/admin/requests/...`).
    pub requests: Option<Arc<crate::acquisition::requests::Requests>>,
    /// Wakes the download poller after a grab made through the routes.
    pub poll_waker: crate::acquisition::poll::PollWaker,
    /// The Usenet health checks the check-now route runs (the app's, so a
    /// check by hand and the job share one set of claims and repairs).
    pub usenet_health: Option<Arc<crate::acquisition::usenet_health::UsenetHealth>>,
    /// Called after a download client is created or updated; the app makes
    /// the scanner forget remembered probe failures.
    pub download_clients_changed: Option<Arc<dyn Fn() + Send + Sync>>,
    /// The download ahead user routes (`/api/v1/fast-start`,
    /// `/api/v1/items/{id}/warm`).
    pub fast_start: Option<Arc<crate::acquisition::fast_start_http::Handler>>,
}

/// The process log the request middleware writes through. Go logged both
/// through the app's `*slog.Logger`.
///
/// Every method gets the request's ids: the server-made id, and the client's
/// `X-Request-Id`, which is logged as `client_request_id` and nothing else.
pub trait RequestLog: Send + Sync {
    /// One `/api/` request, after the response.
    /// `code` is the error code the response sent, if any.
    fn api_request(
        &self,
        ids: &RequestId,
        method: &str,
        path: &str,
        status: u16,
        code: Option<&str>,
        duration_ms: i64,
    );
    /// A handler that panicked, answered with the JSON 500.
    fn handler_panic(&self, ids: &RequestId, method: &str, path: &str, panic: &str);
    /// The cause of an internal 500, which the response did not carry. Go's
    /// `api.WriteError` logged it through the app's logger.
    fn internal_error(&self, ids: &RequestId, method: &str, path: &str, cause: &str) {
        let _ = (ids, method, path, cause);
    }
    /// Whether [`RequestLog::api_request`] or [`RequestLog::internal_error`]
    /// would record anything. [`access_log`] builds its labels only when it
    /// would, so a filtered-out level costs the request nothing (profile P6).
    fn wants_api_log(&self) -> bool {
        true
    }
    /// Whether every request is logged. When not, only failed (4xx, 5xx)
    /// and slow requests are, so the `info` and `warn` levels keep the fast
    /// path for normal traffic.
    fn wants_every_request(&self) -> bool {
        true
    }
}

/// Writes the request log through `tracing`.
pub struct TracingRequestLog;

impl RequestLog for TracingRequestLog {
    fn api_request(
        &self,
        ids: &RequestId,
        method: &str,
        path: &str,
        status: u16,
        code: Option<&str>,
        duration_ms: i64,
    ) {
        // Failed and slow requests are warnings, so the `info` and `warn`
        // levels store them. A normal request is a debug line: at `info` the
        // log holds what happened, not every request. Every request line
        // keeps the normal priority.
        if status >= 400 || duration_ms >= crate::platform::logs::SLOW_REQUEST_MS {
            tracing::warn!(
                request_id = %ids.id,
                client_request_id = ids.client.as_deref(),
                client_addr = ids.addr.map(tracing::field::display),
                method = %method,
                path = %path,
                status = status,
                code,
                duration_ms,
                priority = crate::platform::logs::priority::NORMAL,
                "api request"
            );
        } else {
            tracing::debug!(
                request_id = %ids.id,
                client_request_id = ids.client.as_deref(),
                client_addr = ids.addr.map(tracing::field::display),
                method = %method,
                path = %path,
                status = status,
                code,
                duration_ms,
                priority = crate::platform::logs::priority::NORMAL,
                "api request"
            );
        }
    }

    fn handler_panic(&self, ids: &RequestId, method: &str, path: &str, panic: &str) {
        tracing::error!(
            request_id = %ids.id,
            client_request_id = ids.client.as_deref(),
            client_addr = ids.addr.map(tracing::field::display),
            method = %method,
            path = %path,
            panic = %panic,
            "handler panic"
        );
    }

    fn internal_error(&self, ids: &RequestId, method: &str, path: &str, cause: &str) {
        tracing::error!(
            request_id = %ids.id,
            client_addr = ids.addr.map(tracing::field::display),
            method = %method,
            path = %path,
            error = %cause,
            "api: internal error"
        );
    }

    fn wants_api_log(&self) -> bool {
        // The target the events above record with.
        tracing::enabled!(target: "moss::server", tracing::Level::WARN)
            || tracing::enabled!(target: "moss::server", tracing::Level::ERROR)
    }

    fn wants_every_request(&self) -> bool {
        tracing::enabled!(target: "moss::server", tracing::Level::DEBUG)
    }
}

/// How much access a route needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// No session check: the health check and the sign-in endpoints.
    /// `/metrics` checks its own rule in its handler.
    Public,
    /// A signed-in user.
    User,
    /// An administrator.
    Admin,
}

impl Level {
    /// The level's name in the route table dump.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Level::Public => "public",
            Level::User => "user",
            Level::Admin => "admin",
        }
    }
}

/// The HTTP server's route table and the pieces that run before it.
pub struct Server {
    mux: api::Mux,
    auth: Arc<auth::Service>,
    metrics: Arc<Registry>,
    trusted_proxies: Arc<TrustedProxies>,
    signin: Arc<crate::accounts::signin::SignIn>,
}

impl Server {
    /// The live sign-in settings. The caller runs the provider's background
    /// cleanup.
    pub fn signin(&self) -> Arc<crate::accounts::signin::SignIn> {
        Arc::clone(&self.signin)
    }

    /// Builds the full route table.
    pub fn new(deps: Deps) -> Server {
        let mut mux = api::Mux::new();
        let auth = Arc::clone(&deps.auth);
        let signin = Arc::clone(&deps.signin);

        // --- health, information and the contract ------------------------
        let db = deps.db.clone();
        add(&mut mux, "GET /healthz", Level::Public, move |_request| {
            let db = db.clone();
            async move { health(&db).await }
        });
        let name = Arc::clone(&deps.server_name);
        let version = deps.version.clone();
        let features = Arc::clone(&deps.signin);
        let signin_art = deps
            .catalog
            .clone()
            .map(|store| Arc::new(crate::catalog::signin_art::SigninArt::new(store)));
        let art = signin_art.clone();
        let attributions: Arc<Vec<String>> = Arc::new(deps.attributions.clone());
        add(
            &mut mux,
            "GET /api/v1/server",
            Level::Public,
            move |_request| {
                let name = Arc::clone(&name);
                let version = version.clone();
                let signin = Arc::clone(&features);
                let art = art.clone();
                let attributions = Arc::clone(&attributions);
                async move {
                    let info = signin_info(&signin, art.as_deref()).await;
                    server_info(&name(), &version, signin.features(), info, &attributions)
                }
            },
        );
        if let (Some(art), Some(store)) = (signin_art, deps.catalog.clone()) {
            let browse = Arc::new(crate::catalog::browse::Handler::new(store, &deps.data_dir));
            let signin = Arc::clone(&deps.signin);
            add(
                &mut mux,
                "GET /images/signin/{slot}",
                Level::Public,
                move |request| {
                    let art = Arc::clone(&art);
                    let browse = Arc::clone(&browse);
                    let artwork = signin.artwork();
                    async move { signin_poster(&art, &browse, artwork, request).await }
                },
            );
        }
        add(
            &mut mux,
            "GET /openapi.yaml",
            Level::Admin,
            |_request| async move {
                serve_spec("application/yaml; charset=utf-8", openapi::YAML.as_bytes())
            },
        );
        add(
            &mut mux,
            "GET /openapi.json",
            Level::Admin,
            |_request| async move {
                match openapi::json() {
                    Ok(json) => serve_spec("application/json; charset=utf-8", json),
                    Err(e) => api::finish(Err(Failure::internal(SpecError(e)))),
                }
            },
        );
        let registry = Arc::clone(&deps.metrics);
        let scrape = Arc::clone(&deps.scrape_access);
        add(&mut mux, "GET /metrics", Level::Public, move |request| {
            let registry = Arc::clone(&registry);
            let is_admin =
                identity::user_from(request.extensions()).is_some_and(|user| user.is_admin);
            let allowed = scrape.allows(
                is_admin,
                client_addr::client_addr(&request),
                request.headers(),
            );
            async move {
                if !allowed {
                    return api::write_error(api::no_endpoint().into());
                }
                let mut response = Response::new(Body::from(registry.render()));
                response.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static(crate::platform::metrics::CONTENT_TYPE),
                );
                response
            }
        });

        // --- sign-in -----------------------------------------------------
        let auth_svc = Arc::clone(&deps.auth);
        let login_signin = Arc::clone(&deps.signin);
        add(
            &mut mux,
            "POST /api/v1/auth/login",
            Level::Public,
            move |request| {
                let auth_svc = Arc::clone(&auth_svc);
                let password_allowed = login_signin.password_allowed();
                async move {
                    if !password_allowed {
                        return api::write_error(
                            api::error(
                                api::ErrorCode::PasswordSigninOff,
                                "password sign-in is off; sign in with a passkey",
                            )
                            .into(),
                        );
                    }
                    login(&auth_svc, request).await
                }
            },
        );
        let auth_svc = Arc::clone(&deps.auth);
        add(
            &mut mux,
            "POST /api/v1/auth/logout",
            Level::Public,
            move |request| {
                let auth_svc = Arc::clone(&auth_svc);
                async move { logout(&auth_svc, request).await }
            },
        );
        let auth_svc = Arc::clone(&deps.auth);
        add(
            &mut mux,
            "GET /api/v1/auth/me",
            Level::User,
            move |request| {
                let auth_svc = Arc::clone(&auth_svc);
                async move { me(&auth_svc, request) }
            },
        );
        let auth_svc = Arc::clone(&deps.auth);
        add(
            &mut mux,
            "POST /api/v1/auth/password",
            Level::User,
            move |request| {
                let auth_svc = Arc::clone(&auth_svc);
                async move { password(&auth_svc, request).await }
            },
        );
        let auth_svc = Arc::clone(&deps.auth);
        add(
            &mut mux,
            "GET /api/v1/auth/setup",
            Level::Public,
            move |_request| {
                let auth_svc = Arc::clone(&auth_svc);
                async move { setup_state(&auth_svc).await }
            },
        );
        let auth_svc = Arc::clone(&deps.auth);
        add(
            &mut mux,
            "POST /api/v1/auth/setup",
            Level::Public,
            move |request| {
                let auth_svc = Arc::clone(&auth_svc);
                async move { setup(&auth_svc, request).await }
            },
        );
        passkeys::routes(&mut mux, &deps);
        login_codes::routes(&mut mux, &deps);
        oidc::routes(&mut mux, &deps);

        // --- preferences -------------------------------------------------
        let prefs = Arc::clone(&deps.preferences);
        add(
            &mut mux,
            "GET /api/v1/me/preferences/{key}",
            Level::User,
            move |request| {
                let prefs = Arc::clone(&prefs);
                async move { preference_get(&prefs, request).await }
            },
        );
        let prefs = Arc::clone(&deps.preferences);
        add(
            &mut mux,
            "PUT /api/v1/me/preferences/{key}",
            Level::User,
            move |request| {
                let prefs = Arc::clone(&prefs);
                async move { preference_put(&prefs, request).await }
            },
        );
        let prefs = Arc::clone(&deps.preferences);
        add(
            &mut mux,
            "DELETE /api/v1/me/preferences/{key}",
            Level::User,
            move |request| {
                let prefs = Arc::clone(&prefs);
                async move { preference_delete(&prefs, request).await }
            },
        );
        let prefs = Arc::clone(&deps.preferences);
        add(
            &mut mux,
            "GET /api/v1/me/settings",
            Level::User,
            move |request| {
                let prefs = Arc::clone(&prefs);
                async move { settings_list(&prefs, request).await }
            },
        );

        // The catalog, browse, collections and libraries routes.
        if let Some(store) = deps.catalog.clone() {
            let access = deps.access.clone().map(|a| a as Arc<dyn identity::Access>);
            crate::catalog::routes_with(
                &mut mux,
                store,
                access,
                &deps.data_dir,
                crate::catalog::RouteOptions {
                    still_fetcher: deps.still_fetcher.clone(),
                    busy: deps.libraries_busy.clone(),
                    invalidator: deps.libraries_invalidator.clone(),
                    lounges: deps.lounges.clone(),
                    default_scan_schedule: deps.library_scan_schedule.clone(),
                },
            );
        }

        // The Lounge Rooms routes.
        if let (Some(lounges), Some(store), Some(access)) = (
            deps.lounges.clone(),
            deps.catalog.clone(),
            deps.access.clone(),
        ) {
            Arc::new(crate::lounge::http::Handler::new(
                lounges,
                store,
                Arc::clone(&deps.users),
                access,
            ))
            .routes(&mut mux);
        }

        // The job, task and queue routes (admin only), with the scan and
        // metadata collaborators when they are available.
        let mut jobs = None;
        if let Some(scheduler) = deps.scheduler.clone() {
            use crate::admin::jobsapi::collaborators;
            let mut handler = crate::admin::jobsapi::Handler::new(scheduler.clone());
            if let Some(store) = deps.catalog.clone() {
                handler = handler
                    .with_scans(Arc::new(crate::scan::Starter::new(
                        scheduler.clone(),
                        store.clone(),
                    )))
                    .with_titles(store.clone())
                    .with_libraries(store.clone())
                    .with_probes(Arc::new(collaborators::ScanProbes::new(
                        scheduler.store().clone(),
                    )))
                    .with_results(Arc::new(collaborators::Results::new(
                        scheduler.store().clone(),
                    )));
            }
            if let Some(metadata) = deps.metadata.clone() {
                handler = handler.with_metadata(metadata);
            }
            if let Some(reindex) = deps.reindex.clone() {
                handler = handler.with_reindex(reindex);
            }
            if let Some(strm) = deps.strm.clone() {
                handler = handler.with_strm(strm);
            }
            let handler = Arc::new(handler);
            Arc::clone(&handler).register(&mut mux);
            jobs = Some(handler);
        }

        // The search routes and the admin site's search box.
        if let Some(search) = deps.search.clone() {
            search.routes(&mut mux);
        }
        if let Some(admin_search) = deps.admin_search.clone() {
            admin_search.routes(&mut mux);
        }

        // The playback, progress and activity routes.
        if let Some(playback) = deps.playback.clone() {
            playback.routes(&mut mux);
        }
        if let Some(progress) = deps.progress.clone() {
            progress.routes(&mut mux);
        }
        if let Some(fast_start) = deps.fast_start.clone() {
            fast_start.routes(&mut mux);
        }
        if let Some(activity) = deps.activity.clone() {
            activity.routes(&mut mux);
        }

        // --- the admin portal -------------------------------------------
        crate::admin::images::routes(
            &mut mux,
            Arc::new(crate::catalog::Store::new(deps.db.clone())),
        );
        if let Some(settings) = deps.settings.clone() {
            crate::admin::settings::http::Handler::new(settings)
                .with_passkeys(Arc::clone(&deps.passkeys))
                .with_proxies(Arc::clone(&deps.trusted_proxies))
                .routes(&mut mux);
        }
        if let Some(history) = deps.metrics_history.clone() {
            crate::admin::metricshistory::http::Handler::new(history).routes(&mut mux);
        }
        if deps.fs {
            crate::admin::fs::http::Handler::new().routes(&mut mux);
        }
        crate::admin::quality::Handler::new(crate::admin::quality::store::Store::new(
            deps.db.clone(),
        ))
        .routes(&mut mux);
        let mut acquisition = crate::admin::acquisition::Handler::new(
            crate::admin::acquisition::store::Store::new(deps.db.clone()),
            crate::admin::quality::store::Store::new(deps.db.clone()),
            deps.poll_waker.clone(),
        );
        if let Some(scheduler) = deps.scheduler.clone() {
            acquisition = acquisition.with_scheduler(scheduler);
        }
        if let Some(changed) = deps.download_clients_changed.clone() {
            acquisition = acquisition.with_clients_changed(changed);
        }
        match deps.requests.clone() {
            Some(requests) => acquisition
                .with_events(crate::acquisition::redownload::events(
                    requests,
                    Arc::new(crate::acquisition::titles::TitleSearch::from_db(
                        deps.db.clone(),
                        deps.poll_waker.clone(),
                    )),
                ))
                .routes(&mut mux),
            None => acquisition.routes(&mut mux),
        }
        if let Some(requests) = deps.requests.clone() {
            let mut handler = crate::acquisition::http::Handler::new(requests)
                .with_permissions(crate::accounts::permissions::Store::new(deps.db.clone()));
            if let Some(store) = deps.catalog.clone() {
                handler = handler.with_images(Arc::new(crate::catalog::browse::Handler::new(
                    store,
                    &deps.data_dir,
                )));
            }
            handler.routes(&mut mux);
        }
        {
            let mut titles = crate::admin::titles::Handler::new(
                crate::admin::titles::store::Store::new(deps.db.clone()),
            )
            .with_invalidator(deps.libraries_invalidator.clone())
            .with_busy(deps.libraries_busy.clone())
            // The `title-move` job kind is registered in `app` (step 20).
            .with_moves(deps.scheduler.clone());
            if let Some(metadata) = deps.metadata.clone() {
                titles = titles.with_regroup(metadata);
            }
            if let Some(health) = deps.usenet_health.clone() {
                titles = titles.with_health(health);
            }
            if let Some(catalog) = deps.catalog.clone() {
                titles = titles.with_catalog(catalog);
            }
            if let Some(requests) = deps.requests.clone() {
                titles = titles.with_events(crate::acquisition::redownload::events(
                    requests,
                    Arc::new(crate::acquisition::titles::TitleSearch::from_db(
                        deps.db.clone(),
                        deps.poll_waker.clone(),
                    )),
                ));
            }
            // The `title-search` job kind is registered in `app` (step 20);
            // the routes only start jobs of it.
            titles = titles.with_search(
                Arc::new(crate::acquisition::titles::TitleSearch::from_db(
                    deps.db.clone(),
                    deps.poll_waker.clone(),
                )),
                deps.scheduler
                    .clone()
                    .map(crate::acquisition::titles::Starter::new),
            );
            titles.routes(&mut mux);
        }
        if let Some(catalog) = deps.catalog.clone() {
            crate::admin::naming::Handler::new(
                crate::admin::naming::store::Store::new(deps.db.clone()),
                crate::admin::quality::store::Store::new(deps.db.clone()),
                catalog,
            )
            .with_busy(deps.libraries_busy.clone())
            .with_invalidator(deps.libraries_invalidator.clone())
            .routes(&mut mux);
        }
        if let Some((registry, libraries)) = deps.schedules.clone() {
            crate::admin::schedules::Handler::new(registry, libraries).routes(&mut mux);
        }
        if let Some(source) = deps.hardware_source.clone() {
            crate::admin::hardware::Handler::new(source).routes(&mut mux);
        }
        if let Some(source) = deps.streams_source.clone() {
            crate::admin::streams::Handler::new(source)
                .with_positions(deps.streams_positions.clone())
                .routes(&mut mux);
        }
        if deps.useradmin {
            if let Some(access) = deps.access.clone() {
                crate::admin::useradmin::Handler::new(Arc::clone(&deps.users), access)
                    .with_lounges(deps.lounges.clone())
                    .with_permissions(crate::accounts::permissions::Store::new(deps.db.clone()))
                    .routes(&mut mux);
            }
        }
        if deps.accessadmin {
            if let Some(access) = deps.access.clone() {
                crate::admin::accessadmin::Handler::new(access)
                    .with_lounges(deps.lounges.clone())
                    .routes(&mut mux);
            }
        }
        crate::admin::dashboard::Handler::new(dashboard_sources(&deps, jobs.as_ref()))
            .routes(&mut mux);
        if let Some(diagnostics) = deps.diagnostics.clone() {
            crate::admin::diagnostics::http::Handler::new(diagnostics).routes(&mut mux);
        }
        if let Some(issues) = deps.issues.clone() {
            crate::admin::issues::http::Handler::new(issues).routes(&mut mux);
        }
        if let Some(segments) = deps.segments.clone() {
            segments.routes(&mut mux);
        }

        // vod serves paths without a prefix. Every /video/ request must carry a
        // valid signed token as its first segment; the mount checks it and
        // strips it. vod's own authorizer stays allow-all: the signed link is
        // its authority.
        if let Some(video) = deps.video.clone() {
            video.routes(&mut mux);
        }
        if let Some(downloads) = deps.downloads.clone() {
            downloads.routes(&mut mux);
        }
        // /x/ carries its own credential (an access key and a per-file mac),
        // like /video/, so it sits outside the session gate.
        if let Some(exports) = deps.exports.clone() {
            exports.routes(&mut mux);
        }

        // The built web app at /app/, with the redirects into it. Nothing is
        // registered without KOWNIP_SERVER_WEB_DIR.
        webapp::mount(&mut mux, &deps.web_dir);

        // Anything else under /api/ is a JSON 404, never an HTML page. The
        // mux answers a wrong method under /api/ the same way.
        add(
            &mut mux,
            api::mux::API_PREFIX,
            Level::Public,
            |_request| async move { api::finish(Err(Failure::Api(api::no_endpoint()))) },
        );

        Server {
            mux,
            auth,
            metrics: deps.metrics,
            trusted_proxies: deps.trusted_proxies,
            signin,
        }
    }

    /// Every registered route pattern, sorted, as Go's `Server.Routes` returns
    /// them.
    pub fn routes(&self) -> Vec<String> {
        self.mux.routes()
    }

    /// Every registered pattern with its access level, sorted. See
    /// [`api::Mux::routes_with_levels`].
    #[cfg(test)]
    pub(crate) fn routes_with_levels(&self) -> Vec<(String, &'static str)> {
        self.mux.routes_with_levels()
    }

    /// The axum router to serve.
    pub fn into_router(self) -> axum::routing::Router {
        self.into_router_with(Arc::new(TracingRequestLog))
    }

    /// [`into_router`](Self::into_router) with a request log the caller reads.
    pub fn into_router_with(self, log: Arc<dyn RequestLog>) -> axum::routing::Router {
        let state = AuthState {
            auth: Arc::clone(&self.auth),
        };
        // `.layer` wraps inside-out, so the last one is outermost. The client
        // address is outermost, so every layer and handler can read it. The
        // request id is next, so the metrics, the recoverer, the access log
        // and the gate all run inside it and see the id. Then Go's order:
        // metrics, so a panic answered with a 500 is counted; the recoverer;
        // the access log; the gate.
        self.mux
            .router()
            .layer(axum::middleware::from_fn_with_state(state, authenticate))
            .layer(axum::middleware::from_fn_with_state(
                Arc::clone(&log),
                access_log,
            ))
            .layer(axum::middleware::from_fn_with_state(
                Arc::clone(&log),
                recoverer,
            ))
            .layer(axum::middleware::from_fn_with_state(
                Arc::clone(&self.metrics),
                crate::platform::metrics::http::track,
            ))
            .layer(axum::middleware::from_fn(api::requestid::assign))
            .layer(axum::middleware::from_fn_with_state(
                self.trusted_proxies,
                client_addr::assign,
            ))
    }
}

/// Turns a handler panic into a JSON 500 and a log entry instead of a dropped
/// connection. Port of Go's `recoverer`.
async fn recoverer(
    State(log): State<Arc<dyn RequestLog>>,
    request: Request,
    next: Next,
) -> Response {
    use futures_util::FutureExt as _;
    let method = request.method().as_str().to_string();
    let path = request.uri().path().to_string();
    let result = std::panic::AssertUnwindSafe(next.run(request))
        .catch_unwind()
        .await;
    match result {
        Ok(response) => response,
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".to_string());
            log.handler_panic(&current_ids(), &method, &path, &message);
            api::write_error(api::error(api::ErrorCode::Internal, "internal error").into())
        }
    }
}

/// Logs API requests only. Media requests are left alone: there are many per
/// playback, and vod's hooks are the place to observe them. Port of Go's
/// `accessLog`.
async fn access_log(
    State(log): State<Arc<dyn RequestLog>>,
    request: Request,
    next: Next,
) -> Response {
    if !request.uri().path().starts_with("/api/") {
        return next.run(request).await;
    }
    // A filtered-out level costs nothing: no labels are built and no event is
    // written (profile P6). An unfiltered level builds them once, as before.
    if !log.wants_api_log() {
        return next.run(request).await;
    }
    let every = log.wants_every_request();
    // Cheap clones (the URI shares its bytes); text is made only for a line
    // that is written.
    let method = request.method().clone();
    let uri = request.uri().clone();
    let started = std::time::Instant::now();
    let response = next.run(request).await;
    let duration_ms = started.elapsed().as_millis() as i64;
    let status = response.status().as_u16();
    let cause = response
        .extensions()
        .get::<api::InternalCause>()
        .map(|cause| cause.to_string());
    let quiet =
        cause.is_none() && status < 400 && duration_ms < crate::platform::logs::SLOW_REQUEST_MS;
    if quiet && !every {
        return response;
    }
    let ids = current_ids();
    if let Some(cause) = cause {
        log.internal_error(&ids, method.as_str(), uri.path(), &cause);
    }
    let code = response
        .extensions()
        .get::<api::ErrorCode>()
        .map(|code| code.as_str());
    log.api_request(&ids, method.as_str(), uri.path(), status, code, duration_ms);
    response
}

/// The ids of the request this task serves. Empty outside the request id
/// middleware.
fn current_ids() -> RequestId {
    api::requestid::current().unwrap_or_default()
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("routes", &self.routes().len())
            .finish()
    }
}

/// Builds the whole server from a running [`crate::app::App`]: Go's
/// `internal/server.New(a)`.
pub async fn from_app(app: &Arc<crate::app::App>) -> Server {
    use crate::admin::adminsearch;
    use crate::platform::registry;
    use crate::playback::progress as playback_progress;
    use crate::playback::start;

    let access: Arc<dyn identity::Access> = Arc::clone(&app.access) as Arc<dyn identity::Access>;

    // The user settings registry as search entries.
    let user_settings: Vec<registry::Entry> = crate::accounts::preferences::REGISTRY
        .iter()
        .map(|s| registry::Entry {
            kind: "setting".to_string(),
            name: s.name.to_string(),
            label: s.label.to_string(),
            description: s.description.to_string(),
            page: s.page.to_string(),
        })
        .collect();

    // The server settings registry as search entries: the admin search and an
    // administrator's app search use it.
    let admin_settings: Vec<registry::Entry> = crate::platform::config::settings::settings()
        .into_iter()
        .map(|s| registry::Entry {
            kind: "setting".to_string(),
            name: s.name,
            label: s.label,
            description: s.description,
            page: s.page,
        })
        .collect();
    let search = Arc::new(
        crate::search::Handler::new(Arc::clone(&app.search))
            .with_access(Some(Arc::clone(&access)))
            .with_titles(Arc::clone(&app.store) as Arc<dyn crate::search::Titles>)
            .with_online(Arc::clone(&app.online))
            .with_settings(user_settings)
            .with_admin_settings(admin_settings.clone()),
    );

    // The admin search: the settings and pages registries, files, accounts
    // and jobs.
    let admin_search = {
        let store = Arc::clone(&app.store);
        let users = Arc::clone(&app.users);
        let grants = Arc::clone(&app.access);
        let name_store = Arc::clone(&app.store);
        Arc::new(adminsearch::Handler::new(adminsearch::Sources {
            settings: admin_settings,
            pages: adminsearch::pages(),
            files: Some(Arc::new(move |q: &str, limit: i64| {
                let store = Arc::clone(&store);
                let q = q.to_string();
                Box::pin(async move {
                    let matches = store
                        .search_files(&q, limit)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(matches
                        .into_iter()
                        .map(|m| adminsearch::File {
                            id: m.id,
                            library_id: m.library_id,
                            library_name: m.library_name,
                            path: m.rel_path,
                            owner_kind: m.owner_kind,
                            owner_id: m.owner_id,
                            removed: m.removed,
                        })
                        .collect())
                })
                    as adminsearch::BoxFuture<
                        '_,
                        std::result::Result<Vec<adminsearch::File>, String>,
                    >
            })),
            users: Some(Arc::new(move || {
                let users = Arc::clone(&users);
                Box::pin(async move {
                    let list = users.list().await.map_err(|e| e.to_string())?;
                    Ok(list
                        .into_iter()
                        .map(|u| adminsearch::User {
                            id: u.id,
                            username: u.username,
                            display_name: u.display_name,
                            is_admin: u.is_admin,
                            disabled: u.disabled,
                        })
                        .collect())
                })
                    as adminsearch::BoxFuture<
                        'static,
                        std::result::Result<Vec<adminsearch::User>, String>,
                    >
            })),
            roles: Some(Arc::new(move || {
                let grants = Arc::clone(&grants);
                Box::pin(async move {
                    let list = grants.list_roles().await.map_err(|e| e.to_string())?;
                    Ok(list
                        .into_iter()
                        .map(|r| adminsearch::Role {
                            id: r.id,
                            name: r.name,
                        })
                        .collect())
                })
                    as adminsearch::BoxFuture<
                        'static,
                        std::result::Result<Vec<adminsearch::Role>, String>,
                    >
            })),
            jobs: None,
            library_name: Some(Arc::new(move |id: &str| {
                let store = Arc::clone(&name_store);
                let id = id.to_string();
                Box::pin(async move {
                    store
                        .get_library(&id)
                        .await
                        .map(|library| library.name)
                        .unwrap_or_default()
                }) as adminsearch::BoxFuture<'_, String>
            })),
        }))
    };

    // The playback start, with every collaborator the app holds.
    let playback = Arc::new(
        start::Handler::new(
            Arc::clone(&app.store) as Arc<dyn start::Items>,
            Arc::new(StartEngine {
                inner: Arc::clone(&app.engine),
            }) as Arc<dyn start::Engine>,
            Arc::clone(&app.signer) as Arc<dyn start::Signer>,
            app.playback_link_ttl(),
        )
        .with_progress(Arc::new(
            playback_progress::resume::ResumeLookup::new(Arc::clone(&app.progress))
                .with_thresholds(Some(Arc::clone(&app.thresholds))),
        ))
        .with_defaults(Arc::clone(&app.playback_defaults))
        .with_user_preferences(Arc::new(start::StoredPreferences::new(Arc::clone(
            &app.preferences,
        ))))
        .with_db(app.db.clone())
        .with_segments()
        .with_access(
            Arc::clone(&access),
            Arc::clone(&app.store) as Arc<dyn start::OwnerLibraries>,
        )
        .with_prober(
            Arc::clone(&app.scanner) as Arc<dyn start::Prober>,
            start::DEFAULT_PROBE_TIMEOUT,
        )
        .with_sources(Arc::new(crate::playback::sources::StreamSources::new(
            Arc::clone(&app.store),
        )))
        .with_room_passes(Arc::clone(&app.lounges) as Arc<dyn start::RoomPasses>)
        .with_admission(Arc::clone(&app.transcode_limit) as Arc<dyn start::Admission>)
        .with_ttl_provider({
            let app = Arc::clone(app);
            Arc::new(move || app.playback_link_ttl())
        })
        .with_sessions(Arc::new(crate::server::playback::StartSessions::new(
            Arc::clone(&app.sessions),
        ))),
    );

    let progress = Arc::new(
        playback_progress::http::Handler::new(
            Arc::clone(&app.progress),
            Arc::new(playback_progress::items::CatalogItems::new(Arc::clone(
                &app.store,
            ))),
        )
        .with_access(
            Arc::clone(&access),
            Arc::clone(&app.store) as Arc<dyn playback_progress::http::OwnerLibraries>,
        )
        .with_thresholds(Some(Arc::clone(&app.thresholds))),
    );

    let downloads = Arc::new(
        crate::playback::download::Downloads::new(
            Arc::clone(&app.store),
            Arc::clone(&app.signer),
            {
                let app = Arc::clone(app);
                Arc::new(move || app.playback_link_ttl())
            },
        )
        .with_access(Arc::clone(&access)),
    );
    let video = Arc::new(
        video::VideoMount::new(
            Arc::clone(&app.signer),
            Arc::clone(&app.engine),
            Arc::clone(&app.media_bytes),
            Some(Arc::clone(&app.sessions)),
        )
        .with_downloads(Arc::clone(&downloads)),
    );
    let exports = Arc::new(
        crate::export::Exports::new(Arc::clone(&app.store), Arc::clone(&app.media_bytes))
            .with_access(Arc::clone(&access))
            .with_webdav(Arc::clone(&app.webdav)),
    );
    // A revoked key's .strm files must stop pointing at it.
    exports.keys().on_revoke(app.export_strm.waker());
    exports.keys().on_revoke(app.nfs.change_hook());

    // The streams section: the session registry and the saved positions.
    let names = {
        let users = Arc::clone(&app.users);
        Arc::new(move |id: String| {
            let users = Arc::clone(&users);
            Box::pin(async move {
                match users.by_id(&id).await {
                    Ok(user) => Some(user.display_name),
                    Err(_) => None,
                }
            }) as crate::admin::streams::BoxFuture<'static, Option<String>>
        }) as crate::server::playback::NameLookup
    };
    let streams_source: Arc<dyn crate::admin::streams::Source> = Arc::new(
        crate::server::playback::SessionViews::new(Arc::clone(&app.sessions), names),
    );

    // The sign-in service.
    let auth_service = Arc::new(auth::Service::new(
        Arc::clone(&app.users),
        auth::Config::new(
            app.config.auth_session_ttl,
            app.config.auth_session_max_age,
            app.config.cookie_secure,
        ),
    ));

    let passkeys_service = Arc::new(crate::accounts::passkeys::Service::new(
        app.db.clone(),
        Arc::clone(&app.users),
        Arc::clone(&app.signin),
        Arc::new(Timestamp::now),
    ));

    let login_codes_service = Arc::new(crate::accounts::logincodes::Service::new(
        app.db.clone(),
        Arc::clone(&app.users),
        Arc::new(Timestamp::now),
    ));

    let server_name = {
        let app = Arc::clone(app);
        Arc::new(move || app.server_name()) as Arc<dyn Fn() -> String + Send + Sync>
    };
    let library_scan_schedule = {
        let app = Arc::clone(app);
        Arc::new(move || app.library_scan_schedule_default())
            as Arc<dyn Fn() -> String + Send + Sync>
    };
    let invalidator: Arc<dyn crate::catalog::libraries::Invalidator> =
        Arc::new(EngineInvalidator {
            engine: Arc::clone(&app.engine),
        });
    let busy: Arc<dyn crate::catalog::libraries::Busy> =
        Arc::clone(app) as Arc<dyn crate::catalog::libraries::Busy>;

    let diagnostics = Arc::new(
        crate::admin::diagnostics::Diagnostics::new(
            Arc::clone(&app.log_handle),
            app.db.clone(),
            crate::app::build_version(),
            app.started_at,
        )
        .with_tasks(Arc::clone(&app.tasks))
        .with_settings(Arc::clone(&app.settings)),
    );
    let deps = Deps {
        db: app.db.clone(),
        users: Arc::clone(&app.users),
        auth: auth_service,
        passkeys: passkeys_service,
        login_codes: login_codes_service,
        signin: Arc::clone(&app.signin),
        oidc_clients: Arc::new(crate::accounts::oidc::clients::Clients::new(
            app.db.clone(),
            Arc::new(Timestamp::now),
        )),
        preferences: Arc::new(crate::accounts::preferences::Handler::new(
            (*app.preferences).clone(),
        )),
        catalog: Some(Arc::clone(&app.store)),
        still_fetcher: Some(Arc::clone(&app.still_fetcher) as Arc<dyn crate::catalog::StillFetcher>),
        scheduler: Some(Arc::clone(&app.tasks)),
        metadata: Some(Arc::clone(&app.metadata)),
        search: Some(search),
        admin_search: Some(admin_search),
        reindex: Some(Arc::clone(&app.reindex) as Arc<dyn crate::admin::jobsapi::ReindexStarter>),
        strm: Some(Arc::new(crate::export::strm::Starter::new(
            Arc::clone(&app.export_strm),
            Arc::clone(&app.tasks),
        ))),
        playback: Some(playback),
        progress: Some(progress),
        activity: Some(Arc::clone(&app.activity)),
        video: Some(video),
        downloads: Some(downloads),
        exports: Some(exports),
        access: Some(Arc::clone(&app.access)),
        data_dir: app.config.data_dir.clone(),
        web_dir: app.config.web_dir.clone(),
        server_name,
        version: crate::app::build_version(),
        started_at: app.started_at,
        metadata_providers: {
            let providers = Arc::clone(&app.metadata_providers);
            Arc::new(move || {
                providers()
                    .into_iter()
                    .map(|p| (p.name, p.configured))
                    .collect()
            })
        },
        metrics: Arc::clone(&app.metrics),
        trusted_proxies: Arc::clone(&app.trusted_proxies),
        scrape_access: Arc::clone(&app.scrape_access),
        memory: Some(Arc::clone(&app.memory)),
        settings: Some(Arc::clone(&app.settings)),
        metrics_history: Some(Arc::clone(&app.history)),
        fs: true,
        schedules: Some((
            Arc::clone(&app.schedules),
            Arc::clone(&app.store) as Arc<dyn crate::scan::LibraryLister>,
        )),
        hardware_source: Some(Arc::new(EngineHardware {
            engine: Arc::clone(&app.engine),
        })),
        streams_source: Some(streams_source),
        streams_positions: Some(Arc::new(crate::server::playback::ProgressPositions::new(
            Arc::clone(&app.progress),
        ))),
        useradmin: true,
        lounges: Some(app.lounges.as_ref().clone()),
        accessadmin: true,
        libraries_busy: Some(busy),
        libraries_invalidator: Some(invalidator),
        library_scan_schedule: Some(library_scan_schedule),
        issues: Some(Arc::new(crate::admin::issues::Service::new(
            crate::admin::issues::Store::new(app.db.clone()),
            Arc::clone(&diagnostics),
        ))),
        diagnostics: Some(diagnostics),
        requests: Some(Arc::clone(&app.requests)),
        usenet_health: Some(Arc::clone(&app.usenet_health)),
        poll_waker: app.poll_waker.clone(),
        fast_start: Some(Arc::new(crate::acquisition::fast_start_http::Handler::new(
            Arc::clone(&app.fast_start),
            Arc::clone(&app.tasks),
        ))),
        segments: Some(Arc::new(crate::segments::http::Handler::new(
            app.db.clone(),
            app.segments.clone(),
        ))),
        attributions: app.attributions.clone(),
        download_clients_changed: Some({
            let scanner = Arc::clone(&app.scanner);
            Arc::new(move || scanner.forget_probe_failures())
        }),
    };
    Server::new(deps)
}

/// The fields of an `api request` line.
#[cfg(test)]
pub(crate) fn api_request_attrs(
    ids: &RequestId,
    method: &str,
    path: &str,
    status: u16,
    code: Option<&str>,
    duration_ms: i64,
) -> Vec<(&'static str, String)> {
    let mut attrs = id_attrs(ids);
    attrs.extend([
        ("method", method.to_string()),
        ("path", path.to_string()),
        ("status", status.to_string()),
    ]);
    if let Some(code) = code {
        attrs.push(("code", code.to_string()));
    }
    attrs.push(("duration_ms", duration_ms.to_string()));
    attrs
}

/// The fields of a `handler panic` line.
#[cfg(test)]
pub(crate) fn handler_panic_attrs(
    ids: &RequestId,
    method: &str,
    path: &str,
    panic: &str,
) -> Vec<(&'static str, String)> {
    let mut attrs = id_attrs(ids);
    attrs.extend([
        ("method", method.to_string()),
        ("path", path.to_string()),
        ("panic", panic.to_string()),
    ]);
    attrs
}

/// The fields of an `api: internal error` line.
#[cfg(test)]
pub(crate) fn internal_error_attrs(
    ids: &RequestId,
    method: &str,
    path: &str,
    cause: &str,
) -> Vec<(&'static str, String)> {
    let mut attrs = id_attrs(ids);
    attrs.extend([
        ("method", method.to_string()),
        ("path", path.to_string()),
        ("error", cause.to_string()),
    ]);
    attrs
}

/// `request_id`, and `client_request_id` when the client sent one.
#[cfg(test)]
fn id_attrs(ids: &RequestId) -> Vec<(&'static str, String)> {
    let mut attrs = vec![("request_id", ids.id.clone())];
    if let Some(client) = &ids.client {
        attrs.push(("client_request_id", client.clone()));
    }
    attrs
}

/// The playback start's view of the engine: the one conversation it has with
/// it (O31).
struct StartEngine {
    inner: Arc<dyn crate::vodengine::Engine>,
}

#[async_trait::async_trait]
impl crate::playback::start::Engine for StartEngine {
    async fn plan(
        &self,
        plan: crate::playback::start::EnginePlan,
    ) -> crate::vodengine::Result<crate::playback::start::EngineAnswers> {
        crate::vodengine::run_on_engine(&*self.inner, move |sync| {
            crate::playback::start::plan_on(sync, plan)
        })
        .await
    }
}

/// The hardware section over the engine's capabilities.
struct EngineHardware {
    engine: Arc<dyn crate::vodengine::Engine>,
}

impl crate::admin::hardware::Source for EngineHardware {
    fn capabilities(
        &self,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = crate::vodengine::Capabilities> + Send + '_>,
    > {
        let engine = Arc::clone(&self.engine);
        Box::pin(async move { engine.capabilities().await })
    }
}

/// Drops vod's cache for a deleted file. The engine's own invalidate is async,
/// and the delete route awaits it before answering (O27).
pub(crate) struct EngineInvalidator {
    pub(crate) engine: Arc<dyn crate::vodengine::Engine>,
}

impl crate::catalog::libraries::Invalidator for EngineInvalidator {
    fn invalidate<'a>(
        &'a self,
        id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async move { self.engine.invalidate(id).await })
    }
}

/// Registers `handler` for `pattern`, gated at `level`.
pub(crate) fn add<F, Fut>(mux: &mut api::Mux, pattern: &str, level: Level, handler: F)
where
    F: Fn(Request) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = Response> + Send + 'static,
{
    let gate = axum::middleware::from_fn_with_state(level, require);
    mux.handle_gated(pattern, level.name(), gate, (), handler);
}

/// Registers routes whose handlers share `state`.
pub(crate) fn routes<S>(mux: &mut api::Mux, state: S) -> Routes<'_, S> {
    Routes { mux, state }
}

/// Registers the routes of one feature. See [`routes`].
pub(crate) struct Routes<'a, S> {
    mux: &'a mut api::Mux,
    state: S,
}

impl<S> Routes<'_, S>
where
    S: Clone + Send + Sync + 'static,
{
    /// Registers `handler` for `pattern`, gated at `level`. The handler takes
    /// axum extractors and reads the shared state with `State`.
    pub(crate) fn add<H, T>(&mut self, pattern: &str, level: Level, handler: H) -> &mut Self
    where
        H: axum::handler::Handler<T, S>,
        T: 'static,
    {
        let gate = axum::middleware::from_fn_with_state(level, require);
        self.mux
            .handle_gated(pattern, level.name(), gate, self.state.clone(), handler);
        self
    }
}

/// Answers 401 or 403 unless the request carries the identity `level` needs.
async fn require(State(level): State<Level>, request: Request, next: Next) -> Response {
    let user = identity::user_from(request.extensions());
    let failure = match level {
        Level::Public => None,
        Level::User => {
            if user.is_none() {
                Some(Failure::Api(api::error(
                    api::ErrorCode::Unauthenticated,
                    "sign in required",
                )))
            } else {
                None
            }
        }
        Level::Admin => match user {
            None => Some(Failure::Api(api::error(
                api::ErrorCode::Unauthenticated,
                "sign in required",
            ))),
            Some(user) if !user.is_admin => Some(Failure::Api(api::error(
                api::ErrorCode::Forbidden,
                "administrator access required",
            ))),
            Some(_) => None,
        },
    };
    match failure {
        Some(failure) => api::write_error(failure),
        None => next.run(request).await,
    }
}

#[derive(Clone)]
struct AuthState {
    auth: Arc<auth::Service>,
}

/// Resolves the request's token to an identity and stores it in the extensions.
/// A missing, unknown, revoked, expired or disabled session is not an error: the
/// request continues without an identity and a route decides whether that is
/// allowed. A store failure answers 500.
async fn authenticate(
    State(state): State<AuthState>,
    mut request: Request,
    next: Next,
) -> Response {
    let (token, from_cookie) = auth::token_from(request.headers());
    if token.is_empty() {
        return next.run(request).await;
    }
    let result = state.auth.authenticate(&token).await;
    match result {
        Ok(resolved) => {
            // The request span's user, for the stored request rows.
            tracing::Span::current().record("user_id", resolved.user.id.as_str());
            // Set the user before the request runs, also when the cookie is renewed.
            identity::with_user(
                request.extensions_mut(),
                identity::User {
                    id: resolved.user.id,
                    username: resolved.user.username,
                    display_name: resolved.user.display_name,
                    is_admin: resolved.user.is_admin,
                },
            );
            identity::with_session(request.extensions_mut(), resolved.session.id.clone());
            let renewed = (resolved.renewed && from_cookie).then(|| {
                auth::session_cookie(
                    state.auth.config().cookie_secure,
                    &token,
                    resolved.session.expires_at,
                )
            });
            let mut response = next.run(request).await;
            if let Some(cookie) = renewed {
                if let Ok(value) = HeaderValue::from_str(&cookie) {
                    response.headers_mut().append(header::SET_COOKIE, value);
                }
            }
            response
        }
        Err(auth::Error::Users(users::Error::NotFound)) => next.run(request).await,
        Err(e) => api::finish(Err(Failure::internal(e))),
    }
}

// --- health and information --------------------------------------------

async fn health(db: &Db) -> Response {
    let ping = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        db.query("SELECT 1").fetch_one(db),
    )
    .await;
    match ping {
        Ok(Ok(_)) => api::write_json(StatusCode::OK, &StatusBody { status: "ok" }),
        other => {
            if let Ok(Err(e)) = &other {
                tracing::error!(error = %e, "health check: database");
            }
            api::finish(Err(api::error(
                api::ErrorCode::Unhealthy,
                "database unavailable",
            )
            .into()))
        }
    }
}

#[derive(Serialize)]
struct StatusBody {
    status: &'static str,
}

#[derive(Serialize)]
struct ServerInfoBody {
    name: String,
    version: String,
    spec_version: String,
    signin: SigninInfoBody,
    oidc_provider: bool,
    attributions: Vec<String>,
}

#[derive(Serialize)]
struct SigninInfoBody {
    methods: Vec<&'static str>,
    artwork: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    posters: Option<Vec<String>>,
}

/// What the sign-in page offers and shows. Posters fall back to the forest
/// photo when the libraries hold too few.
async fn signin_info(
    signin: &crate::accounts::signin::SignIn,
    art: Option<&crate::catalog::signin_art::SigninArt>,
) -> SigninInfoBody {
    use crate::platform::config::SigninArtwork;
    let mut artwork = SigninArtwork::Forest;
    let mut posters = None;
    if let (SigninArtwork::Posters, Some(art)) = (signin.artwork(), art) {
        let pick = art.pick().await;
        if pick.usable() {
            artwork = SigninArtwork::Posters;
            posters = Some(pick.paths());
        }
    }
    SigninInfoBody {
        methods: signin.methods(),
        artwork: artwork.as_str(),
        posters,
    }
}

fn server_info(
    name: &str,
    version: &str,
    features: Features,
    signin: SigninInfoBody,
    attributions: &[String],
) -> Response {
    api::write_json(
        StatusCode::OK,
        &ServerInfoBody {
            name: name.to_string(),
            version: version.to_string(),
            spec_version: SPEC_VERSION.to_string(),
            signin,
            oidc_provider: features.oidc_provider,
            attributions: attributions.to_vec(),
        },
    )
}

/// `GET /images/signin/{slot}`: one poster of the sign-in pick. 404 unless
/// the setting is posters and the pick is usable, so no other artwork is
/// public.
async fn signin_poster(
    art: &crate::catalog::signin_art::SigninArt,
    browse: &crate::catalog::browse::Handler,
    artwork: crate::platform::config::SigninArtwork,
    request: Request,
) -> Response {
    let not_found =
        || api::write_error(api::error(api::ErrorCode::NotFound, "no such sign-in image").into());
    if artwork != crate::platform::config::SigninArtwork::Posters {
        return not_found();
    }
    let Ok(slot) = request
        .uri()
        .path()
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .parse::<usize>()
    else {
        return not_found();
    };
    let pick = art.pick().await;
    if !pick.usable() {
        return not_found();
    }
    let Some((kind, id)) = pick.owners.get(slot) else {
        return not_found();
    };
    let kind = match kind.as_str() {
        "movie" => crate::catalog::OWNER_MOVIE,
        "series" => crate::catalog::OWNER_SERIES,
        _ => return not_found(),
    };
    match browse.serve_poster_unchecked(request, kind, id).await {
        Ok(response) => response,
        Err(failure) => api::write_error(failure),
    }
}

/// Serves one format of the contract with Go's headers.
fn serve_spec(content_type: &'static str, body: &[u8]) -> Response {
    let mut response = Response::new(Body::from(body.to_vec()));
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}

#[derive(Debug, thiserror::Error)]
#[error("openapi: {0}")]
struct SpecError(String);

// --- sign-in handlers --------------------------------------------------

#[derive(Deserialize)]
struct LoginRequest {
    username: String,
    password: String,
}

#[derive(Deserialize)]
struct PasswordRequest {
    current_password: String,
    new_password: String,
}

#[derive(Deserialize)]
struct SetupRequest {
    username: String,
    display_name: String,
    password: String,
}

#[derive(Serialize)]
struct UserBody {
    id: String,
    username: String,
    display_name: String,
    is_admin: bool,
}

fn user_body(user: &users::User) -> UserBody {
    UserBody {
        id: user.id.clone(),
        username: user.username.clone(),
        display_name: user.display_name.clone(),
        is_admin: user.is_admin,
    }
}

#[derive(Serialize)]
struct LoginResponse {
    token: String,
    expires_at: Timestamp,
    user: UserBody,
}

fn login_response(result: auth::LoginResult) -> LoginResponse {
    LoginResponse {
        token: result.token,
        expires_at: result.expires_at,
        user: user_body(&result.user),
    }
}

async fn login(service: &auth::Service, request: Request) -> Response {
    let peer = client_addr::client_addr(&request);
    let body: LoginRequest = match api::decode_json(request).await {
        Ok(body) => body,
        Err(failure) => return api::write_error(failure),
    };
    match service
        .login_from(&body.username, &body.password, peer)
        .await
    {
        Ok(result) => {
            let cookie = auth::session_cookie(
                service.config().cookie_secure,
                &result.token,
                result.expires_at,
            );
            auth::with_set_cookie(
                api::write_json(StatusCode::OK, &login_response(result)),
                &cookie,
            )
        }
        Err(auth::Error::TooManyAttempts(wait)) => api::write_error(auth::too_many_attempts(
            wait,
            "too many failed sign-in attempts; try again later",
        )),
        Err(auth::Error::Users(users::Error::InvalidCredentials)) => api::write_error(
            api::error(
                api::ErrorCode::InvalidCredentials,
                "invalid username or password",
            )
            .into(),
        ),
        Err(e) => api::finish(Err(Failure::internal(e))),
    }
}

async fn logout(service: &auth::Service, request: Request) -> Response {
    let (token, _) = auth::token_from(request.headers());
    if !token.is_empty() {
        if let Err(e) = service.logout(&token).await {
            if !matches!(e, auth::Error::Users(users::Error::NotFound)) {
                return api::finish(Err(Failure::internal(e)));
            }
        }
    }
    let cookie = auth::clear_session_cookie(service.config().cookie_secure);
    auth::with_set_cookie(auth::no_content(), &cookie)
}

fn me(_service: &auth::Service, request: Request) -> Response {
    match identity::user_from(request.extensions()) {
        Some(user) => api::write_json(StatusCode::OK, &user_body_from_identity(user)),
        None => api::finish(Err(api::error(
            api::ErrorCode::Unauthenticated,
            "sign in required",
        )
        .into())),
    }
}

fn user_body_from_identity(user: &identity::User) -> UserBody {
    UserBody {
        id: user.id.clone(),
        username: user.username.clone(),
        display_name: user.display_name.clone(),
        is_admin: user.is_admin,
    }
}

async fn password(service: &auth::Service, request: Request) -> Response {
    let (token, _) = auth::token_from(request.headers());
    let body: PasswordRequest = match api::decode_json(request).await {
        Ok(body) => body,
        Err(failure) => return api::write_error(failure),
    };
    match service
        .change_password(&token, &body.current_password, &body.new_password)
        .await
    {
        Ok(()) => auth::no_content(),
        Err(auth::Error::TooManyAttempts(wait)) => api::write_error(auth::too_many_attempts(
            wait,
            "too many failed attempts; try again later",
        )),
        Err(auth::Error::Users(users::Error::NotFound)) => {
            api::write_error(api::error(api::ErrorCode::Unauthenticated, "sign in required").into())
        }
        Err(auth::Error::Users(users::Error::InvalidCredentials)) => api::write_error(
            api::error(
                api::ErrorCode::InvalidCredentials,
                "the current password is wrong",
            )
            .into(),
        ),
        Err(auth::Error::Users(e @ users::Error::InvalidPassword(_))) => api::write_error(
            invalid_string(
                "new_password",
                api::ErrorCode::InvalidPassword,
                e.to_string(),
            )
            .into(),
        ),
        Err(e) => api::finish(Err(Failure::internal(e))),
    }
}

/// A 400 for a text field that breaks a users rule; the message says which.
fn invalid_string(field: &'static str, code: api::ErrorCode, message: String) -> api::Error {
    api::Invalid::new(field, api::Expected::String, api::Got::Invalid).error(code, message)
}

#[derive(Serialize)]
struct SetupStateBody {
    needs_setup: bool,
}

/// The dashboard's sources, as `internal/server/server.go` wires them.
fn dashboard_sources(
    deps: &Deps,
    jobs: Option<&Arc<crate::admin::jobsapi::Handler>>,
) -> crate::admin::dashboard::Sources {
    use crate::admin::dashboard;
    use crate::timestamp::Timestamp;

    let ping_db = deps.db.clone();
    let ping = Arc::new(move || {
        let db = ping_db.clone();
        Box::pin(async move {
            db.query("SELECT 1")
                .fetch_one(&db)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        }) as dashboard::http::BoxFuture<'static, std::result::Result<(), String>>
    });

    let library_store = deps.catalog.clone();
    let libraries: dashboard::http::LibrariesFn = Arc::new(move || {
        let store = library_store.clone();
        Box::pin(async move {
            let Some(store) = store else {
                return Ok(Vec::new());
            };
            store.list_libraries().await.map_err(|e| e.to_string())
        })
    });
    let counts_store = deps.catalog.clone();
    let library_counts: Option<dashboard::http::CountsFn> = counts_store.map(|store| {
        Arc::new(move || {
            let store = Arc::clone(&store);
            Box::pin(async move { store.library_counts().await.map_err(|e| e.to_string()) })
                as dashboard::http::BoxFuture<
                    'static,
                    std::result::Result<Vec<crate::catalog::LibraryCounts>, String>,
                >
        }) as dashboard::http::CountsFn
    });

    let name = Arc::clone(&deps.server_name);
    let version = deps.version.clone();
    let started_at = deps.started_at;
    let server = Some(Arc::new(move || dashboard::ServerInfo {
        name: name(),
        version: version.clone(),
        spec_version: SPEC_VERSION.to_string(),
        started_at,
    })
        as Arc<dyn Fn() -> dashboard::ServerInfo + Send + Sync>);

    let jobs_source: Option<dashboard::http::JobsFn> = jobs.map(|handler| {
        let handler = Arc::clone(handler);
        Arc::new(move |recent: usize| {
            let handler = Arc::clone(&handler);
            Box::pin(async move {
                let (running, paused, queued, items) =
                    handler.summary(recent).await.map_err(|e| e.to_string())?;
                Ok(dashboard::JobsSummary {
                    running,
                    paused,
                    queued,
                    recent: items,
                })
            })
                as dashboard::http::BoxFuture<
                    'static,
                    std::result::Result<dashboard::JobsSummary, String>,
                >
        }) as dashboard::http::JobsFn
    });

    let recorder = deps.activity.clone();
    let activity: dashboard::http::ActivityFn = Arc::new(move |limit: usize| {
        let Some(recorder) = &recorder else {
            return (Vec::new(), 0);
        };
        let (events, dropped) = recorder.recent(limit);
        (
            events.iter().map(crate::platform::tasks::to_raw).collect(),
            dropped,
        )
    });

    let resources_store = deps.catalog.clone();
    let resources_libraries: Option<dashboard::http::LibrariesFn> = resources_store.map(|store| {
        Arc::new(move || {
            let store = Arc::clone(&store);
            Box::pin(async move { store.list_libraries().await.map_err(|e| e.to_string()) })
                as dashboard::http::BoxFuture<
                    'static,
                    std::result::Result<Vec<crate::catalog::Library>, String>,
                >
        }) as dashboard::http::LibrariesFn
    });
    let memory = deps
        .memory
        .clone()
        .unwrap_or_else(|| Arc::new(dashboard::NoMemory));
    let resources: Option<dashboard::http::ResourcesFn> = Some(Arc::new(
        dashboard::resources_source(deps.data_dir.clone(), resources_libraries, memory),
    ));

    let providers = deps.metadata_providers.clone();
    let metadata_providers: Option<dashboard::http::ProvidersFn> = Some(Arc::new(move || {
        Ok(providers()
            .into_iter()
            .map(|(name, configured)| dashboard::MetadataProvider { name, configured })
            .collect())
    }));

    let streams = deps.streams_source.clone().map(|source| {
        let positions = deps.streams_positions.clone();
        Arc::new(move || {
            let source = Arc::clone(&source);
            let positions = positions.clone();
            Box::pin(async move {
                let body =
                    crate::admin::streams::body_of(source, positions, Timestamp::now()).await;
                Ok(crate::platform::tasks::to_raw(&body))
            })
                as dashboard::http::BoxFuture<
                    'static,
                    std::result::Result<crate::platform::tasks::RawJson, String>,
                >
        }) as dashboard::http::StreamsFn
    });

    dashboard::Sources {
        ping,
        libraries,
        library_counts,
        server,
        jobs: jobs_source,
        activity,
        resources,
        metadata_providers,
        streams,
    }
}

async fn setup_state(service: &auth::Service) -> Response {
    match service.needs_setup().await {
        Ok(needs) => api::write_json(StatusCode::OK, &SetupStateBody { needs_setup: needs }),
        Err(e) => api::finish(Err(Failure::internal(e))),
    }
}

async fn setup(service: &auth::Service, request: Request) -> Response {
    let body: SetupRequest = match api::decode_json(request).await {
        Ok(body) => body,
        Err(failure) => return api::write_error(failure),
    };
    match service
        .setup(&body.username, &body.display_name, &body.password)
        .await
    {
        Ok(result) => {
            let cookie = auth::session_cookie(
                service.config().cookie_secure,
                &result.token,
                result.expires_at,
            );
            auth::with_set_cookie(
                api::write_json(StatusCode::OK, &login_response(result)),
                &cookie,
            )
        }
        Err(auth::Error::AlreadySetUp) => api::write_error(
            api::conflict(
                api::ErrorCode::AlreadySetUp,
                "an administrator already exists",
            )
            .into(),
        ),
        Err(auth::Error::Users(e @ users::Error::InvalidUsername(_))) => api::write_error(
            invalid_string("username", api::ErrorCode::InvalidUsername, e.to_string()).into(),
        ),
        Err(auth::Error::Users(e @ users::Error::InvalidPassword(_))) => api::write_error(
            invalid_string("password", api::ErrorCode::InvalidPassword, e.to_string()).into(),
        ),
        Err(e) => api::finish(Err(Failure::internal(e))),
    }
}

// --- preference handlers -----------------------------------------------

use crate::accounts::preferences::Handler as Preferences;

async fn preference_get(handler: &Preferences, request: Request) -> Response {
    let Some(user) = current_user(&request) else {
        return unauthenticated();
    };
    let key = path_param(&request, "key");
    match handler.get(&user, &key).await {
        Ok(response) => response,
        Err(failure) => api::write_error(failure),
    }
}

async fn preference_put(handler: &Preferences, request: Request) -> Response {
    let Some(user) = current_user(&request) else {
        return unauthenticated();
    };
    let key = path_param(&request, "key");
    let body = match api::read_request_body(request).await {
        Ok(body) => body,
        Err(failure) => return api::write_error(failure),
    };
    match handler.put(&user, &key, body).await {
        Ok(response) => response,
        Err(failure) => api::write_error(failure),
    }
}

async fn preference_delete(handler: &Preferences, request: Request) -> Response {
    let Some(user) = current_user(&request) else {
        return unauthenticated();
    };
    let key = path_param(&request, "key");
    match handler.delete(&user, &key).await {
        Ok(response) => response,
        Err(failure) => api::write_error(failure),
    }
}

async fn settings_list(handler: &Preferences, request: Request) -> Response {
    let Some(user) = current_user(&request) else {
        return unauthenticated();
    };
    match handler.list_settings(&user).await {
        Ok(response) => response,
        Err(failure) => api::write_error(failure),
    }
}

fn current_user(request: &Request) -> Option<identity::User> {
    identity::user_from(request.extensions()).cloned()
}

fn path_param(request: &Request, name: &str) -> String {
    crate::http::path_value(request.extensions(), name)
        .unwrap_or_default()
        .to_string()
}

fn unauthenticated() -> Response {
    api::finish(Err(api::error(
        api::ErrorCode::Unauthenticated,
        "sign in required",
    )
    .into()))
}

#[cfg(test)]
mod app_tests;
#[cfg(test)]
mod app_tests_access;
#[cfg(test)]
mod app_tests_download;
#[cfg(test)]
mod app_tests_enforce;
#[cfg(test)]
mod app_tests_exports;
#[cfg(test)]
mod app_tests_logs;
#[cfg(test)]
mod app_tests_lounge;
#[cfg(test)]
mod app_tests_lounge_api;
#[cfg(test)]
mod app_tests_lounge_socket;
#[cfg(test)]
mod app_tests_nfs;
#[cfg(test)]
mod app_tests_oidc;
#[cfg(test)]
mod app_tests_online;
#[cfg(test)]
mod app_tests_strm;
#[cfg(test)]
mod job_result_spec_tests;
#[cfg(test)]
mod login_codes_tests;
#[cfg(test)]
mod oidc_flow_tests;
#[cfg(test)]
mod oidc_logout_tests;
#[cfg(test)]
mod oidc_tests;
#[cfg(test)]
mod oidc_token_tests;
#[cfg(test)]
mod passkeys_tests;
#[cfg(test)]
mod route_table_tests;
#[cfg(test)]
mod routing_tests;
#[cfg(test)]
mod search_tests;

#[cfg(test)]
mod tests;
