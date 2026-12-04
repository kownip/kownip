//! The composition root: it builds the services from a [`Config`] and hands
//! them to whatever serves them. Nothing else constructs another package's
//! dependencies. Port of `internal/app`.

pub mod metrics;
pub mod tasksettings;

#[cfg(test)]
mod contract_tests;
#[cfg(test)]
pub(crate) mod tests;

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use tokio_util::sync::CancellationToken;

use crate::accounts::{access, preferences, users};
use crate::admin::metricshistory::{self, Ring, Sampler};
use crate::admin::settings::{
    self, service::Applier, service::Service as Settings, workdir::LibraryRoots,
};
use crate::catalog::Store;
use crate::metadata;
use crate::metadata::tmdb;
use crate::platform::config::{self, Config, SettingValue};
use crate::platform::db::{self, Db};
use crate::platform::http::client_addr::{self, TrustedProxies};
use crate::platform::logging::{self, Level};
use crate::platform::metrics::scrape::ScrapeAccess;
use crate::platform::metrics::Registry;
use crate::platform::secrets::Secret;
use crate::platform::tasks::{self, Scheduler};
use crate::playback::{activity, admission, mediabytes, progress, selection, sessions, signedlink};
use crate::scan;
use crate::search::{self, online::OnlinePolicy};
use crate::storage::local;
use crate::timestamp::{Duration, Timestamp};
use crate::vodengine;

/// Why [`App::new`] failed. The messages carry Go's wrapping texts
/// (`app: data dir: ...`).
pub type Error = Box<dyn std::error::Error + Send + Sync>;
/// The composition's result.
pub type Result<T> = std::result::Result<T, Error>;

/// A process log line. The app logs through this so a test can read what it
/// wrote without a global subscriber; production writes through `tracing`.
pub trait Log: Send + Sync {
    /// An informational line.
    fn info(&self, message: &str, fields: &[(&str, String)]);
    /// A warning.
    fn warn(&self, message: &str, fields: &[(&str, String)]);
    /// An error.
    fn error(&self, message: &str, fields: &[(&str, String)]);
    /// Whether a line at `level` would be recorded. Callers that build a
    /// message or its fields skip that work when it would not (profile P6).
    fn enabled(&self, level: tracing::Level) -> bool {
        let _ = level;
        true
    }
}

/// Writes through `tracing`, which is where moss's process log goes.
pub struct TracingLog;

fn line(message: &str, fields: &[(&str, String)]) -> String {
    let mut out = String::from(message);
    for (key, value) in fields {
        out.push(' ');
        out.push_str(key);
        out.push('=');
        out.push_str(value);
    }
    out
}

impl Log for TracingLog {
    fn info(&self, message: &str, fields: &[(&str, String)]) {
        tracing::info!("{}", line(message, fields));
    }
    fn warn(&self, message: &str, fields: &[(&str, String)]) {
        tracing::warn!("{}", line(message, fields));
    }
    fn error(&self, message: &str, fields: &[(&str, String)]) {
        tracing::error!("{}", line(message, fields));
    }
    fn enabled(&self, level: tracing::Level) -> bool {
        // `enabled!` needs a literal level, so the match names each one.
        match level {
            tracing::Level::ERROR => tracing::enabled!(target: "moss::app", tracing::Level::ERROR),
            tracing::Level::WARN => tracing::enabled!(target: "moss::app", tracing::Level::WARN),
            tracing::Level::INFO => tracing::enabled!(target: "moss::app", tracing::Level::INFO),
            tracing::Level::DEBUG => tracing::enabled!(target: "moss::app", tracing::Level::DEBUG),
            tracing::Level::TRACE => tracing::enabled!(target: "moss::app", tracing::Level::TRACE),
        }
    }
}

/// A value read on every use and replaced without tearing. The app's live
/// settings use it so a PATCH applies without a restart (handoff O22; a small
/// stand-in for `arc_swap`).
pub struct Live<T> {
    value: RwLock<Arc<T>>,
}

impl<T> Live<T> {
    /// A live value with `value` as its content.
    pub fn new(value: T) -> Live<T> {
        Live {
            value: RwLock::new(Arc::new(value)),
        }
    }

    /// The value now.
    pub fn load(&self) -> Arc<T> {
        Arc::clone(&self.value.read().expect("app: live lock"))
    }

    /// Replaces the value.
    pub fn store(&self, value: T) {
        *self.value.write().expect("app: live lock") = Arc::new(value);
    }
}

/// The things [`App::new`] cannot build from configuration alone.
#[derive(Clone, Default)]
pub struct Deps {
    /// The vod engine. `None` means the real one, built over the catalog; an
    /// injected engine belongs to the caller, which closes it.
    pub engine: Option<Arc<dyn vodengine::Engine>>,
    /// Where the app's log lines go; `None` means `tracing`.
    pub log: Option<Arc<dyn Log>>,
    /// The process log level handle; `None` keeps an in-memory one, so a
    /// settings change has no effect outside the binary.
    pub log_handle: Option<Arc<dyn logging::Handle>>,
    /// The TMDB address; empty means the real service. Tests only.
    pub tmdb_base_url: String,
    /// The dashboard's process memory figures; `None` reports none.
    pub memory: Option<Arc<dyn crate::admin::dashboard::MemoryStats>>,
}

/// One metadata source, for the dashboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetadataProviderInfo {
    /// The provider's name.
    pub name: String,
    /// Whether it has the credentials it needs.
    pub configured: bool,
}

/// The running services. [`close`](App::close) releases them.
pub struct App {
    /// The configuration in effect (stored values applied).
    pub config: Config,
    /// Where the app logs.
    pub log: Arc<dyn Log>,
    /// The database.
    pub db: Db,
    /// The catalog.
    pub store: Arc<Store>,
    /// The `.strm` export.
    pub export_strm: Arc<crate::export::strm::Export>,
    /// Whether `/dav/` is on (`KOWNIP_EXPORT_WEBDAV_ENABLED`, live).
    pub webdav: Arc<crate::export::dav::Switch>,
    /// The NFS export (`KOWNIP_EXPORT_NFS_*`, live).
    pub nfs: Arc<crate::export::nfs::Nfs>,
    /// Accounts.
    pub users: Arc<users::Service>,
    /// The live sign-in settings: public URL, passkeys, OpenID Connect provider.
    pub signin: Arc<crate::accounts::signin::SignIn>,
    /// Roles and library grants.
    pub access: Arc<access::Service>,
    /// Probes and packages media.
    pub engine: Arc<dyn vodengine::Engine>,
    /// The search index over the catalog.
    pub search: Arc<search::Index>,
    /// Online search through the metadata providers.
    pub online: Arc<search::online::Online>,
    /// The task scheduler.
    pub tasks: Arc<Scheduler>,
    /// Starts scan jobs.
    pub scans: Arc<scan::Starter>,
    /// Probes one file on demand.
    pub scanner: Arc<scan::Scanner>,
    /// The Lounge Rooms.
    pub lounges: Arc<crate::lounge::registry::Registry>,
    /// Intro and credits detection; `None` when it is switched off or there
    /// is no ffmpeg.
    pub segments: Option<Arc<crate::segments::tasks::Tasks>>,
    /// Data licence lines the server info shows (community sources that are on).
    pub attributions: Vec<String>,
    /// Starts metadata work.
    pub metadata: Arc<metadata::Tasks>,
    /// Downloads missing episode stills.
    pub still_fetcher: Arc<metadata::StillDownloads>,
    /// Rebuilds the search index as a job.
    pub reindex: Arc<search::tasks::Starter>,
    /// When the server timers last ran and run next.
    pub schedules: Arc<crate::admin::schedules::Registry>,
    /// Issues and checks the `/video/` links.
    pub signer: Arc<signedlink::Signer>,
    /// The watch-progress store.
    pub progress: Arc<progress::Store>,
    /// Download ahead (the warm routes queue through it).
    pub fast_start: Arc<crate::acquisition::fast_start::FastStart>,
    /// The resume thresholds, changed live.
    pub thresholds: Arc<progress::Thresholds>,
    /// The playback track defaults, changed live.
    pub playback_defaults: Arc<selection::DefaultsHolder>,
    /// Per-user preferences.
    pub preferences: Arc<preferences::Store>,
    /// What the engine served and loaded.
    pub activity: Arc<activity::Recorder>,
    /// The `/metrics` counters.
    pub metrics: Arc<Registry>,
    /// The media bytes `/video/` wrote.
    pub media_bytes: Arc<mediabytes::Counter>,
    /// The metrics history samples.
    pub history: Arc<Ring>,
    /// The open playback sessions.
    pub sessions: Arc<sessions::Registry>,
    /// The transcode admission limiter.
    pub transcode_limit: Arc<admission::Limiter>,
    /// The live settings.
    pub settings: Arc<Settings>,
    /// The metadata sources this build knows, read each time so a key saved
    /// in the settings shows at once.
    pub metadata_providers: Arc<dyn Fn() -> Vec<MetadataProviderInfo> + Send + Sync>,
    /// When this app was built.
    pub started_at: Timestamp,
    /// The scheduler settings changed live.
    pub task_live: Arc<tasksettings::TaskSettings>,
    /// The log level the settings service changes.
    pub log_handle: Arc<dyn logging::Handle>,
    /// Whether this app built the engine, and so closes it.
    pub owns_engine: bool,
    /// The live server name (`KOWNIP_SERVER_NAME`).
    server_name: Arc<Live<String>>,
    /// The live trusted proxy list (`KOWNIP_SERVER_TRUSTED_PROXIES`).
    pub trusted_proxies: Arc<TrustedProxies>,
    /// Who may read `/metrics`, with the live `KOWNIP_METRICS_TOKEN`.
    pub scrape_access: Arc<ScrapeAccess>,
    /// The live new-library scan schedule: an interval, cron text or `manual`.
    library_scan_schedule: Arc<Live<String>>,
    /// How long a link issued now stays valid, in nanoseconds.
    playback_ttl: Arc<AtomicI64>,
    /// The live online search policy; shared with the settings applier.
    search_policy: Arc<Live<OnlinePolicy>>,
    /// The live provider-data max age, in nanoseconds; shared with the
    /// settings applier and the title sweep.
    metadata_max_age: Arc<AtomicI64>,
    /// The dashboard's process memory figures.
    pub memory: Arc<dyn crate::admin::dashboard::MemoryStats>,
    /// The stop handles. They are taken once, so `close` is safe twice.
    sampler: Mutex<Option<metricshistory::sampler::Stop>>,
    sweep: Mutex<Option<(CancellationToken, tokio::task::JoinHandle<()>)>>,
    timers: Mutex<Option<(CancellationToken, tokio::task::JoinHandle<()>)>>,
    prune: Mutex<Option<(CancellationToken, tokio::task::JoinHandle<()>)>>,
    logs_maintenance: Mutex<Option<(CancellationToken, tokio::task::JoinHandle<()>)>>,
    /// The daily database snapshot; `None` on Postgres and in memory.
    snapshots: Mutex<Option<(CancellationToken, tokio::task::JoinHandle<()>)>>,
    credits: Mutex<Option<tokio::task::JoinHandle<()>>>,
    scan_timer: Mutex<Option<scan::TimerHandle>>,
    /// Title requests: search, grab and follow (docs/downloaders.md).
    pub requests: Arc<crate::acquisition::requests::Requests>,
    /// The download poller and the request sweep.
    downloads: Mutex<Option<(CancellationToken, Vec<tokio::task::JoinHandle<()>>)>>,
    scheduler_run: Mutex<Option<(CancellationToken, tokio::task::JoinHandle<()>)>>,
    closed: Mutex<bool>,
}

/// The version clients show. Release builds set `KOWNIP_BUILD_VERSION`; without
/// it the answer is `dev`.
pub fn build_version() -> String {
    match option_env!("KOWNIP_BUILD_VERSION") {
        Some(version) if !version.is_empty() => version.to_string(),
        _ => "dev".to_string(),
    }
}

impl App {
    /// Creates the data directory, opens the database, applies migrations and
    /// wires every service. It validates `cfg`, so callers need not.
    pub async fn new(mut cfg: Config, deps: Deps) -> Result<Arc<App>> {
        // 1. validate the configuration.
        cfg.validate()?;
        cfg.default_settings_file();
        // 2. the data directory.
        std::fs::create_dir_all(&cfg.data_dir).map_err(|e| format!("app: data dir: {e}"))?;

        // 3. the database and its migrations.
        let database = db::open(&cfg).await?;
        if let Err(e) = migrate_with_snapshot(&cfg, &database).await {
            database.close().await;
            return Err(e.into());
        }
        // 4. accounts, access and the catalog.
        let user_service = Arc::new(users::Service::new(users::Store::new(database.clone())));
        user_service.on_sessions_revoked(Arc::new(crate::accounts::oidc::refresh::Refresh::new(
            database.clone(),
            Arc::new(Timestamp::now),
        )));
        let access_service = Arc::new(access::Service::new(
            access::Store::new(database.clone()),
            Arc::clone(&user_service),
        ));
        let mut catalog = Store::new(database.clone());

        // 5. stored settings beat the environment; keep the environment layer
        // for the settings service to report and fall back to.
        let settings_file = match settings::file::FileStore::open(&cfg.settings_file) {
            Ok(file) => Arc::new(file),
            Err(e) => {
                database.close().await;
                return Err(e.message().to_string().into());
            }
        };
        let settings_db = settings::store::Store::new(database.clone());
        let imported =
            match settings::file::import_database_rows(&settings_file, &settings_db).await {
                Ok(imported) => imported,
                Err(e) => {
                    database.close().await;
                    return Err(e.message().to_string().into());
                }
            };
        let settings_store = Arc::new(settings::file::Split::new(
            settings_file,
            Arc::new(settings_db),
        ));
        let stored_rows = match settings::service::Stored::all(&*settings_store).await {
            Ok(stored) => stored,
            Err(e) => {
                database.close().await;
                return Err(e.message().to_string().into());
            }
        };
        let mut stored: HashMap<String, String> = stored_rows.into_iter().collect();
        let env_cfg = cfg.clone();
        let log = deps
            .log
            .clone()
            .unwrap_or_else(|| Arc::new(TracingLog) as Arc<dyn Log>);
        if !imported.moved.is_empty() {
            log.info(
                "settings: moved the stored settings into the settings file",
                &[("count", imported.moved.len().to_string())],
            );
        }
        for (key, reason) in &imported.dropped {
            log.warn(
                "settings: dropped a stored setting",
                &[("key", key.clone()), ("reason", reason.clone())],
            );
        }
        let ignored_work_dir = match ignore_unusable_work_dir(&log, &catalog, &mut stored).await {
            Ok(ignored) => ignored,
            Err(e) => {
                database.close().await;
                return Err(e);
            }
        };
        let cfg = match config::apply_stored(&cfg, &stored) {
            Ok(cfg) => cfg,
            Err(e) => {
                database.close().await;
                return Err(e.to_string().into());
            }
        };
        if let Err(e) = cfg.validate() {
            database.close().await;
            return Err(e.into());
        }

        // 6. the log level, live.
        let log_handle = deps
            .log_handle
            .clone()
            .unwrap_or_else(|| Arc::new(logging::Memory::new()) as Arc<dyn logging::Handle>);
        log_handle.set_level(Level::parse(&cfg.log_level));
        for s in config::settings() {
            if s.key.starts_with("KOWNIP_LOGS_") {
                log_handle.set_logs_setting(&s.key, &config::config_value(&cfg, &s.key));
            }
        }

        // 7. the search index, derived from the catalog.
        let search_index = Arc::new(search::Index::new(database.clone()));
        let rebuilt = match search_index.ensure_schema().await {
            Ok(rebuilt) => rebuilt,
            Err(e) => {
                database.close().await;
                return Err(e.into());
            }
        };
        if rebuilt {
            log.info("search: index built from the catalog", &[]);
        }
        search_index.set_alias_filter(
            &split_list(&cfg.search_alias_languages),
            &split_list(&cfg.search_alias_countries),
        );
        catalog.set_indexer(Some(
            Arc::clone(&search_index) as Arc<dyn crate::catalog::Indexer>
        ));
        match catalog.backfill_title_metadata("tmdb").await {
            Ok(n) if n > 0 => log.info(
                "search: linked titles to title metadata",
                &[("items", n.to_string())],
            ),
            Ok(_) => {}
            Err(e) => {
                database.close().await;
                return Err(e.into());
            }
        }
        match catalog.backfill_ratings().await {
            Ok(n) if n > 0 => log.info("titles: filled ratings", &[("items", n.to_string())]),
            Ok(_) => {}
            Err(e) => {
                database.close().await;
                return Err(e.into());
            }
        }
        // Once: title art moves from library rows onto their metadata rows.
        match catalog.move_title_art_to_metadata(&cfg.data_dir).await {
            Ok(Some(moved)) => log.info(
                "images: moved title art to metadata rows",
                &[
                    ("relinked_episodes", moved.relinked.to_string()),
                    ("old_episode_rows", moved.episode_rows_deleted.to_string()),
                    ("moved", moved.moved.to_string()),
                    ("duplicates", moved.deduplicated.to_string()),
                    ("dropped", moved.dropped.to_string()),
                ],
            ),
            Ok(None) => {}
            Err(e) => {
                database.close().await;
                return Err(e.into());
            }
        }
        let store = Arc::new(catalog);

        // 8. the transcode settings every playback answer is decided by.
        log.info(
            "transcode settings",
            &[
                ("enabled", (!cfg.ffmpeg_path.is_empty()).to_string()),
                ("ffmpeg_path", cfg.ffmpeg_path.clone()),
                ("work_dir", cfg.transcode_work_dir.clone()),
                ("cache_bytes", cfg.transcode_cache_bytes.to_string()),
                ("max_concurrent", cfg.transcode_max_concurrent.to_string()),
                ("max_streams", cfg.transcode_max_streams.to_string()),
            ],
        );

        // 9. the link lifetime.
        let ttl = if cfg.playback_link_ttl.nanos() == 0 {
            config::DEFAULT_PLAYBACK_LINK_TTL
        } else {
            cfg.playback_link_ttl
        };

        // 10. the metrics, the transcode hook and the byte counter.
        let registry = Arc::new(Registry::new());
        let transcode = metrics::record_transcodes(&registry);
        let media_bytes = metrics::record_media_bytes(&registry);

        // 11. the session registry.
        let session_idle = if cfg.session_idle.nanos() == 0 {
            config::DEFAULT_SESSION_IDLE
        } else {
            cfg.session_idle
        };
        let session_drop = if cfg.session_drop.nanos() == 0 {
            config::DEFAULT_SESSION_DROP
        } else {
            cfg.session_drop
        };
        let session_reg = Arc::new(sessions::Registry::new(session_idle, session_drop));

        // 12. the metrics history and its sampler.
        let history = Arc::new(Ring::new());
        let mut sampler = Sampler::new(
            Arc::clone(&history),
            Arc::new(metricshistory::new_cpu()),
            Arc::clone(&media_bytes) as Arc<dyn metricshistory::sampler::ByteCounter>,
        );
        let cpu_setter = metrics::record_process_cpu(&registry);
        sampler.on_sample = Some(Box::new(move |total: Duration| cpu_setter(total)));
        let sampled_sessions = Arc::clone(&session_reg);
        sampler.streams = Some(Box::new(move || {
            let (active, transcodes) = sampled_sessions.counts(Timestamp::now());
            (active as i64, transcodes as i64)
        }));
        let sampler = Arc::new(sampler);

        // 13. the admission limiter.
        let limit = Arc::new(
            admission::Limiter::new(cfg.transcode_max_streams, cfg.transcode_max_concurrent, ttl)
                .with_on_reject(Arc::clone(&transcode.rejected)),
        );

        // 14. the activity recorder, with the transcode chain: activity, then
        // the limiter, then the metric.
        let recorder = activity::new(None, activity::Options::default());
        let activity_hooks = recorder.hooks();
        let activity_transcode = activity_hooks.on_transcode.clone();
        let mut hooks = activity_hooks;
        {
            let metric = Arc::clone(&transcode.on_transcode);
            let limit = Arc::clone(&limit);
            hooks.on_transcode = Some(Arc::new(move |event: &vodengine::TranscodeEvent| {
                if let Some(activity) = &activity_transcode {
                    activity(event);
                }
                limit.observe(event);
                metric(event);
            }));
        }

        // 15. the vod engine, unless the caller injected one.
        //
        // Building it is blocking work: it opens the index connection and runs
        // vod's own setup queries, and the postgres client's methods drive a
        // runtime of its own, which panics on a thread that is inside tokio. It
        // therefore runs where every other vod call runs, on a blocking thread.
        let (engine, owns_engine): (Arc<dyn vodengine::Engine>, bool) = match deps.engine.clone() {
            Some(engine) => (engine, false),
            None => {
                let engine_cfg = cfg.clone();
                let built =
                    tokio::task::spawn_blocking(move || new_vod_engine(&engine_cfg, hooks)).await;
                match built {
                    Ok(Ok((engine, transcode_off))) => {
                        if let Some(reason) = transcode_off {
                            log.warn(
                                "transcoding disabled: the ffmpeg on PATH cannot run vod transcoding",
                                &[
                                    ("ffmpeg_path", cfg.ffmpeg_path.clone()),
                                    ("reason", reason),
                                ],
                            );
                        }
                        (engine, true)
                    }
                    Ok(Err(e)) => {
                        let _ = recorder.close().await;
                        database.close().await;
                        return Err(e);
                    }
                    Err(e) => {
                        let _ = recorder.close().await;
                        database.close().await;
                        return Err(format!("app: vod engine: {e}").into());
                    }
                }
            }
        };

        // 16. the scanner.
        let scanner = Arc::new(scan::Scanner::new(Arc::clone(&store), Arc::clone(&engine)));

        // 17. the scheduler settings.
        let task_live = tasksettings::TaskSettings::new(&cfg);

        // 18. the TMDB provider.
        let tmdb_base = if deps.tmdb_base_url.is_empty() {
            cfg.tmdb_base_url.clone()
        } else {
            deps.tmdb_base_url.clone()
        };
        let provider = match tmdb::Client::new(tmdb::Config {
            api_key: cfg.tmdb_api_key.clone(),
            base_url: tmdb_base,
            language: cfg.metadata_language.clone(),
            region: cfg.metadata_country.clone(),
            limiter: Some(Arc::clone(&task_live.limiter)),
            ..tmdb::Config::default()
        }) {
            Ok(provider) => Arc::new(provider),
            Err(e) => {
                return Err(
                    fail_engine(e.to_string(), &engine, owns_engine, &recorder, &database).await,
                )
            }
        };
        // The TVDB client always exists; it answers "not configured" until a
        // key is set, so a key saved in the admin settings applies live.
        let tvdb_client = match metadata::tvdb::Client::new(metadata::tvdb::Config {
            api_key: cfg.tvdb_api_key.clone(),
            base_url: cfg.tvdb_base_url.clone(),
            language: cfg.metadata_language.clone(),
            region: cfg.metadata_country.clone(),
        }) {
            Ok(client) => Arc::new(client),
            Err(e) => {
                return Err(
                    fail_engine(e.to_string(), &engine, owns_engine, &recorder, &database).await,
                )
            }
        };
        // Both providers are always registered; the routing decides which
        // answers for movies and for series, and follows the setting live.
        let providers: Vec<Arc<dyn metadata::Provider>> = vec![
            Arc::clone(&provider) as Arc<dyn metadata::Provider>,
            Arc::clone(&tvdb_client) as Arc<dyn metadata::Provider>,
        ];
        let routing = metadata::Routing::new(
            metadata::Choice::parse(&cfg.metadata_provider).unwrap_or_default(),
        );
        let provider_infos: Arc<dyn Fn() -> Vec<MetadataProviderInfo> + Send + Sync> = {
            let tmdb = Arc::clone(&provider);
            let tvdb = Arc::clone(&tvdb_client);
            Arc::new(move || {
                vec![
                    MetadataProviderInfo {
                        name: tmdb.name().to_string(),
                        configured: tmdb.is_configured(),
                    },
                    MetadataProviderInfo {
                        name: "tvdb".to_string(),
                        configured: tvdb.is_configured(),
                    },
                ]
            })
        };

        // 19. the metadata service.
        let still_policy = Arc::new(Live::new(metadata::StillPolicy {
            off: cfg.metadata_stills == "off",
            max_bytes: cfg.metadata_stills_max_size.saturating_mul(1_000_000_000),
            max_age: cfg.metadata_stills_max_age,
        }));
        let keep_missing = Arc::new(Live::new(cfg.metadata_episodes_without_files != "off"));
        let service = match metadata::Service::new(
            Arc::clone(&store) as Arc<dyn metadata::Store>,
            providers,
            metadata::ServiceConfig {
                data_dir: cfg.data_dir.clone(),
                ..metadata::ServiceConfig::default()
            },
        ) {
            Ok(service) => Arc::new(
                service
                    .with_still_policy(Arc::clone(&still_policy))
                    .with_keep_missing(Arc::clone(&keep_missing))
                    .with_routing(Arc::clone(&routing))
                    .with_guide_provider(
                        Arc::clone(&tvdb_client) as Arc<dyn metadata::GuideProvider>
                    )
                    // Open season requests follow the episode rows a
                    // refresh moves (an episode order change).
                    .with_regroup_hook(Arc::new(crate::acquisition::requests::RequestStore::new(
                        database.clone(),
                    ))),
            ),
            Err(e) => {
                return Err(
                    fail_engine(e.to_string(), &engine, owns_engine, &recorder, &database).await,
                )
            }
        };

        // 20. the scheduler with its metrics and lanes.
        let task_hooks = metrics::record_tasks(&registry);
        let sizes = {
            let live = Arc::clone(&task_live);
            Arc::new(move || live.sizes()) as Arc<dyn Fn() -> tasks::LaneSizes + Send + Sync>
        };
        let age_after = {
            let live = Arc::clone(&task_live);
            Arc::new(move || live.age_after()) as Arc<dyn Fn() -> Duration + Send + Sync>
        };
        let server_zone = Arc::new(crate::schedule::ServerZone::new(cfg.server_zone()));
        // Detection reads files only in its quiet hours and while nobody is
        // watching (docs/media-segments.md).
        let segments_governor = Arc::new(crate::segments::governor::Governor::new(
            crate::segments::governor::QuietHours::parse(&cfg.segments_quiet_hours).unwrap_or(None),
            Arc::clone(&server_zone),
            {
                let limit = Arc::clone(&limit);
                Arc::new(move || limit.active() > 0)
            },
        ));
        let scheduler = Arc::new(Scheduler::new(
            Arc::new(tasks::Store::new(database.clone())),
            tasks::Options {
                governor: Some(Arc::clone(&segments_governor) as Arc<dyn tasks::Governor>),
                sizes: Some(sizes),
                age_after: Some(age_after),
                on_start: Some(task_hooks.on_start),
                on_finish: Some(task_hooks.on_finish),
                ..tasks::Options::default()
            },
        ));
        task_live.set_scheduler(Arc::clone(&scheduler));
        metrics::register_lane_gauges(&registry, Arc::clone(&scheduler));
        if let Err(e) = scan::register(&scheduler, &scanner) {
            return Err(
                fail_engine(e.to_string(), &engine, owns_engine, &recorder, &database).await,
            );
        }
        let metadata_tasks = metadata::register(
            &scheduler,
            Arc::clone(&service),
            metadata::Deps {
                feeds: vec![Arc::clone(&provider) as Arc<dyn metadata::ChangesProvider>],
                clock: None,
                zone: Some(Arc::clone(&server_zone)),
            },
        );
        if let Err(e) = search::tasks::register(&scheduler, &search_index) {
            return Err(
                fail_engine(e.to_string(), &engine, owns_engine, &recorder, &database).await,
            );
        }
        let segments_tasks = if cfg.segments_detect_off || cfg.ffmpeg_path.is_empty() {
            None
        } else {
            let detect = crate::segments::tasks::Config {
                ffmpeg: std::path::PathBuf::from(&cfg.ffmpeg_path),
                decode: crate::segments::tasks::decode_for(
                    &cfg.hw_accel,
                    &cfg.hw_accel_device,
                    &cfg.hw_accel_decode,
                ),
                cache: crate::segments::cache::FeatureCache::in_data_dir(std::path::Path::new(
                    &cfg.data_dir,
                )),
                params: crate::segments::detect::Params::default(),
                scorer: credits_model(&cfg.segments_credits_model),
                new_anytime: !cfg.segments_new_off,
                trust_community: cfg.segments_trust_community,
                zone: Arc::clone(&server_zone),
            };
            match crate::segments::tasks::register(&scheduler, database.clone(), detect) {
                Ok(t) => Some(t),
                Err(e) => {
                    return Err(fail_engine(
                        e.to_string(),
                        &engine,
                        owns_engine,
                        &recorder,
                        &database,
                    )
                    .await)
                }
            }
        };
        // Community intro and credits sources. The IntroDB export is on by
        // default (one download a day, nothing about the library is sent); the
        // lookups that send ids are off by default. With all off nothing is
        // registered and no request leaves the server.
        let attributions = cfg.segments_sources().attributions();
        let community = if cfg.segments_sources().any() {
            match crate::segments::community::register(
                &scheduler,
                database.clone(),
                cfg.segments_sources(),
                crate::segments::community::Endpoints::default(),
            ) {
                Ok(c) => Some(c),
                Err(e) => {
                    return Err(fail_engine(
                        e.to_string(),
                        &engine,
                        owns_engine,
                        &recorder,
                        &database,
                    )
                    .await)
                }
            }
        } else {
            None
        };
        let title_search = Arc::new(crate::acquisition::titles::TitleSearch::from_db(
            database.clone(),
        ));
        if let Err(e) = crate::acquisition::titles::register(&scheduler, &title_search) {
            return Err(
                fail_engine(e.to_string(), &engine, owns_engine, &recorder, &database).await,
            );
        }
        // Request searches run as `request-search` jobs; the handler finds
        // the request service in the slot once it is built (23b).
        let request_jobs = match crate::acquisition::requests::register(&scheduler) {
            Ok(slot) => slot,
            Err(e) => {
                return Err(
                    fail_engine(e.to_string(), &engine, owns_engine, &recorder, &database).await,
                );
            }
        };
        if let Err(e) = crate::acquisition::wanted::register(
            &scheduler,
            &Arc::new(crate::acquisition::wanted::Wanted::new(Arc::clone(
                &title_search,
            ))),
        ) {
            return Err(
                fail_engine(e.to_string(), &engine, owns_engine, &recorder, &database).await,
            );
        }

        // Download ahead of the files users will likely play next; a saved
        // position wakes it. It shares the resume thresholds and the
        // progress store with the routes.
        let resume_max = if cfg.resume_max_percent == 0 {
            progress::DEFAULT_RESUME_MAX_PERCENT
        } else {
            cfg.resume_max_percent
        };
        let thresholds = progress::Thresholds::new(cfg.resume_min_percent, resume_max);
        let prefetch_wake = Arc::new(tokio::sync::Notify::new());
        let progress_store = Arc::new(
            progress::Store::new(database.clone(), None).with_saved(Arc::clone(&prefetch_wake)),
        );
        let fast_start = Arc::new(crate::acquisition::fast_start::FastStart::new(
            database.clone(),
            Arc::clone(&progress_store),
            Arc::clone(&store),
            Some(Arc::clone(&access_service) as Arc<dyn crate::platform::identity::Access>),
            Arc::clone(&thresholds),
        ));
        if let Err(e) = crate::acquisition::fast_start::register(&scheduler, &fast_start) {
            return Err(
                fail_engine(e.to_string(), &engine, owns_engine, &recorder, &database).await,
            );
        }

        // Usenet stream health checks; a scan wakes the seeding.
        let usenet_health = Arc::new(
            crate::acquisition::usenet_health::UsenetHealth::new(
                database.clone(),
                Arc::clone(&store),
                Some(Arc::new(crate::server::EngineInvalidator {
                    engine: Arc::clone(&engine),
                })),
            )
            .with_research(Arc::clone(&title_search) as _),
        );
        if let Err(e) = crate::acquisition::usenet_health::register(&scheduler, &usenet_health) {
            return Err(
                fail_engine(e.to_string(), &engine, owns_engine, &recorder, &database).await,
            );
        }
        // The .strm export; a catalog tree change, a scan or an access
        // change wakes it.
        let export_strm = Arc::new(
            crate::export::strm::Export::new(
                database.clone(),
                Arc::new(LibraryRootsSource {
                    store: Arc::clone(&store),
                }),
                cfg.data_dir.clone(),
                crate::export::strm::Settings::of_config(&cfg),
            )
            .with_access(Arc::clone(&access_service) as Arc<dyn crate::platform::identity::Access>),
        );
        store.on_tree_change(export_strm.waker());
        let webdav = Arc::new(crate::export::dav::Switch::new(cfg.export_webdav_enabled));
        // A change of which libraries a user may see can change what the
        // export key's user sees.
        access_service.store().on_change(export_strm.waker());
        user_service.on_access_change(export_strm.waker());
        scanner.add_after_scan(export_strm.waker());
        // The NFS export; a tree or access change makes it read the catalog
        // again. It starts listening once the timers' registry exists.
        let nfs = Arc::new(
            crate::export::nfs::Nfs::new(
                Arc::clone(&store),
                Some(Arc::clone(&access_service) as Arc<dyn crate::platform::identity::Access>),
                Arc::clone(&media_bytes),
                None,
                crate::export::nfs::Settings::of_config(&cfg),
            )
            .with_folders(
                Arc::new(LibraryRootsSource {
                    store: Arc::clone(&store),
                }),
                &cfg.data_dir,
            ),
        );
        store.on_tree_change(nfs.change_hook());
        access_service.store().on_change(nfs.change_hook());
        user_service.on_access_change(nfs.change_hook());
        if let Err(e) = crate::export::strm::register(&scheduler, &export_strm) {
            return Err(
                fail_engine(e.to_string(), &engine, owns_engine, &recorder, &database).await,
            );
        }
        // Removing the files of a download client's gone source
        // (`dependents=redownload`).
        if let Err(e) = crate::acquisition::client_redownload::register(
            &scheduler,
            Arc::new(crate::acquisition::client_redownload::Redownload::new(
                Arc::clone(&store),
                Some(Arc::new(crate::server::EngineInvalidator {
                    engine: Arc::clone(&engine),
                })),
                Some(Arc::clone(&title_search) as _),
            )),
        ) {
            return Err(
                fail_engine(e.to_string(), &engine, owns_engine, &recorder, &database).await,
            );
        }
        let health_wake = Arc::new(tokio::sync::Notify::new());
        {
            let wake = Arc::clone(&health_wake);
            scanner.add_after_scan(Arc::new(move || wake.notify_one()));
        }

        if let Err(e) = crate::admin::titles::moving::register(
            &scheduler,
            Arc::new(crate::admin::titles::moving::Mover::new(
                Arc::clone(&store),
                Some(Arc::new(crate::server::EngineInvalidator {
                    engine: Arc::clone(&engine),
                })),
            )),
        ) {
            return Err(
                fail_engine(e.to_string(), &engine, owns_engine, &recorder, &database).await,
            );
        }

        // 21. start the scheduler.
        let scheduler_token = CancellationToken::new();
        let run_token = scheduler_token.clone();
        let run_scheduler = Arc::clone(&scheduler);
        let scheduler_run = tokio::spawn(async move {
            if let Err(e) = run_scheduler.run(run_token).await {
                tracing::error!(error = %e, "tasks: scheduler stopped");
            }
        });

        // 22. the timers: the timed metadata refresh, the credits backfill
        // and the prune.
        //
        // The refresh's first pass runs here, not in the spawned loop: Go's
        // goroutine runs it while `app.New` is still constructing the server,
        // so the job exists before the first request (the parity recording's
        // metrics scrape already holds its metrics).
        let schedules =
            Arc::new(crate::admin::schedules::Registry::new().with_zone(Arc::clone(&server_zone)));
        schedules.register(
            "metadata.changes",
            "Metadata changes feed",
            &cfg.changes_schedule(),
            true,
        );
        metadata_tasks.set_changes_schedule(cfg.changes_schedule());
        let sweep_live = crate::schedule::Live::new(cfg.sweep_schedule(), Arc::clone(&server_zone));
        let prune_live_schedule =
            crate::schedule::Live::new(cfg.prune_schedule(), Arc::clone(&server_zone));
        schedules.register(
            "metadata.sweep",
            "Stored title data sweep",
            &sweep_live.get(),
            false,
        );
        schedules.register(
            "tasks.prune",
            "Job history prune",
            &prune_live_schedule.get(),
            false,
        );
        {
            let schedules = Arc::clone(&schedules);
            metadata_tasks.set_pass_hook(Arc::new(move || schedules.ran("metadata.changes")));
        }
        {
            let schedules = Arc::clone(&schedules);
            metadata_tasks.set_plan_hook(Arc::new(move |at| {
                schedules.planned("metadata.changes", at)
            }));
        }
        let timed = Arc::clone(&metadata_tasks);
        timed.start_changes_now().await;
        let timers_token = CancellationToken::new();
        let timed_token = timers_token.clone();
        let timed_handle = tokio::spawn(async move {
            timed.run_timed(timed_token).await;
        });
        if let Some(t) = segments_tasks.clone() {
            let schedule = cfg.segments_schedule();
            schedules.register(
                "segments.detect",
                "Intro and credits detection",
                &schedule,
                true,
            );
            let zone = Arc::clone(&server_zone);
            let token = timers_token.child_token();
            tokio::spawn(async move { t.run_timed(schedule, zone, token).await });
        }
        if let Some(c) = community {
            let token = timers_token.child_token();
            tokio::spawn(async move { c.run_timed(token).await });
        }
        let credits = if cfg.tmdb_api_key.is_set() {
            let tasks = Arc::clone(&metadata_tasks);
            Some(tokio::spawn(async move {
                if let Err(e) = tasks.enqueue_credits_backfill().await {
                    tracing::error!(error = %e, "credits backfill enqueue failed");
                }
            }))
        } else {
            None
        };
        let prune_token = CancellationToken::new();
        let prune_scheduler = Arc::clone(&scheduler);
        let prune_live = Arc::clone(&task_live);
        let prune_run_token = prune_token.clone();
        let prune_schedules = Arc::clone(&schedules);
        let prune_plan_schedules = Arc::clone(&schedules);
        let prune_timer = Arc::clone(&prune_live_schedule);
        let prune = tokio::spawn(async move {
            prune_scheduler
                .run_prune(
                    prune_run_token,
                    prune_timer,
                    move |at| prune_plan_schedules.planned("tasks.prune", at),
                    move || {
                        // The policy is read at the start of every pass.
                        prune_schedules.ran("tasks.prune");
                        prune_live.prune_policy()
                    },
                )
                .await;
        });

        // 23. the scan starter and timer.
        let scans = Arc::new(scan::Starter::new(
            Arc::clone(&scheduler),
            Arc::clone(&store),
        ));
        let mut scan_timer = scan::Timer::new(
            Arc::clone(&store) as Arc<dyn scan::LibraryLister>,
            Arc::clone(&scans) as Arc<dyn scan::TimedStarter>,
        );
        scan_timer.zone = Arc::clone(&server_zone);
        let scan_timer = Arc::new(scan_timer).start(CancellationToken::new());

        // 23b. the download poller: follows grabs, imports finished
        // downloads, blocklists failed ones (docs/downloaders.md).
        let requests = Arc::new(
            crate::acquisition::requests::Requests::from_db(database.clone(), Arc::clone(&store))
                .with_title_details(
                    Arc::clone(&service) as Arc<dyn crate::acquisition::requests::TitleDetails>
                )
                .with_title_art(
                    Arc::clone(&metadata_tasks) as Arc<dyn crate::acquisition::requests::TitleArt>
                )
                .with_access(
                    Arc::clone(&access_service) as Arc<dyn crate::platform::identity::Access>
                )
                .with_jobs(Arc::clone(&scheduler), Arc::clone(&request_jobs)),
        );
        let _ = request_jobs.set(Arc::downgrade(&requests));
        requests.set_approval(!cfg.acquisition_approval_off);
        // The built-in torrent engine starts on first use; on-demand files
        // read through it.
        crate::download::engine_torrent::configure(
            crate::download::engine_torrent::EngineOptions {
                folder: std::path::Path::new(&cfg.data_dir).join("torrents"),
                listen_port: Some(0),
                dht: true,
                trackers: true,
                persistence: true,
                initial_peers: Vec::new(),
            },
        );
        crate::download::engine_usenet::configure(
            std::path::Path::new(&cfg.data_dir).join("usenet"),
        );
        crate::storage::stream::install(Arc::new(
            crate::acquisition::streams::EngineOpener::new(tokio::runtime::Handle::current())
                .with_clients(crate::admin::acquisition::store::Store::new(
                    database.clone(),
                )),
        ));
        let poll_token = CancellationToken::new();
        let poll_handle = {
            use crate::acquisition::{blocklist, grab, import, poll};
            let clients = crate::admin::acquisition::store::Store::new(database.clone());
            let importer = import::Importer::new(
                Arc::clone(&store) as Arc<dyn import::Libraries>,
                crate::admin::naming::store::Store::new(database.clone()),
                crate::admin::quality::store::Store::new(database.clone()),
                Some(Arc::clone(&scans) as Arc<dyn import::ScanTrigger>),
            )
            .with_streams(Arc::new(crate::acquisition::streams::EngineStreams))
            .with_marks(database.clone());
            let poller = Arc::new(
                poll::Poller::new(
                    grab::GrabStore::new(database.clone()),
                    clients,
                    blocklist::Blocklist::new(database.clone()),
                    importer,
                )
                .with_events(crate::acquisition::redownload::events(
                    Arc::clone(&requests),
                    Arc::clone(&title_search),
                )),
            );
            // New grabs and finished built-in Usenet jobs wake the poller,
            // so their state and import follow at once.
            let waker = poller.waker();
            poll::install_waker(waker.clone());
            crate::download::engine_usenet::on_settled(move || waker.wake());
            poller.start(poll_token.clone())
        };
        let sweep_handle = Arc::clone(&requests).start_sweep(poll_token.clone());
        // The wanted engine's timers (missing, cutoff, RSS sync).
        let wanted_handle = crate::acquisition::wanted::start_timers(
            Arc::clone(&scheduler),
            Arc::clone(&schedules),
            poll_token.clone(),
        );
        crate::acquisition::usenet_repair::configure(poll_token.clone());
        let health_handle = crate::acquisition::usenet_health::start_timer(
            Arc::clone(&scheduler),
            Arc::clone(&schedules),
            database.clone(),
            health_wake,
            poll_token.clone(),
        );
        let fast_start_handle = crate::acquisition::fast_start::start_timer(
            Arc::clone(&fast_start),
            Arc::clone(&scheduler),
            Arc::clone(&schedules),
            prefetch_wake,
            crate::acquisition::fast_start::Timing::default(),
            poll_token.clone(),
        );
        let export_handle = crate::export::strm::start_timer(
            Arc::clone(&export_strm),
            Arc::clone(&scheduler),
            Arc::clone(&schedules),
            poll_token.clone(),
        );
        nfs.set_schedules(Arc::clone(&schedules));
        nfs.apply().await;

        // 24. the signer.
        let signer = match signedlink::Signer::new(&generate_signing_key()) {
            Ok(signer) => Arc::new(signer),
            Err(e) => {
                return Err(fail_engine(
                    format!("app: {e}"),
                    &engine,
                    owns_engine,
                    &recorder,
                    &database,
                )
                .await)
            }
        };

        // 25. search policy and online search.
        let search_policy = Arc::new(Live::new(OnlinePolicy {
            users_allowed: !cfg.search_online_users_denied,
            per_minute: cfg.search_online_per_minute,
        }));
        let online = {
            let policy = Arc::clone(&search_policy);
            let adapters: Vec<Arc<dyn search::online::OnlineProvider>> = vec![
                Arc::new(OnlineProviderAdapter {
                    provider: Arc::clone(&provider) as Arc<dyn metadata::Provider>,
                    routing: Arc::clone(&routing),
                    tmdb: Some(Arc::clone(&provider)),
                }),
                Arc::new(OnlineProviderAdapter {
                    provider: Arc::clone(&tvdb_client) as Arc<dyn metadata::Provider>,
                    routing: Arc::clone(&routing),
                    tmdb: None,
                }),
            ];
            Arc::new(search::online::Online::new(
                Arc::clone(&search_index),
                Arc::clone(&store) as Arc<dyn search::online::OnlineStore>,
                adapters,
                Some(Box::new(move || policy.load().as_ref().clone())),
            ))
        };

        // 26. start the sampler.
        let sampler_stop = sampler.start();

        // 27. the metadata max age and the title sweep.
        let metadata_max_age = Arc::new(AtomicI64::new(cfg.title_metadata_max_age.nanos()));
        let metadata_max_size = Arc::new(AtomicI64::new(cfg.title_metadata_max_size));
        let sweep_token = CancellationToken::new();
        let sweep = start_title_sweep(
            Arc::clone(&service),
            Arc::clone(&metadata_max_age),
            Arc::clone(&metadata_max_size),
            Arc::clone(&schedules),
            Arc::clone(&sweep_live),
            sweep_token.clone(),
        );
        // Images stored before sizes were recorded: record them once, then
        // apply the still limits.
        {
            let service = Arc::clone(&service);
            tokio::spawn(async move {
                if let Err(error) = service.clean_stills().await {
                    tracing::warn!(%error, "metadata: still clean-up at start failed");
                }
            });
        }

        // 28. the selection defaults, the server name and the scan interval
        // (the resume thresholds are made with download ahead).
        let playback_defaults = Arc::new(selection::DefaultsHolder::new(selection_defaults(&cfg)));
        let server_name = Arc::new(Live::new(cfg.server_name.clone()));
        let trusted_proxies = Arc::new(TrustedProxies::from_text(&cfg.trusted_proxies));
        let scrape_access = Arc::new(ScrapeAccess::new(cfg.metrics_token.clone()));
        let signin = Arc::new(
            crate::accounts::signin::SignIn::open(
                database.clone(),
                std::path::Path::new(&cfg.data_dir),
                cfg.public_url(),
                cfg.signin_methods,
                Arc::new(Timestamp::now),
            )
            .await,
        );
        signin.set_artwork(cfg.signin_artwork);
        let library_scan_schedule = Arc::new(Live::new(cfg.library_scan_schedule.clone()));
        let playback_ttl = Arc::new(AtomicI64::new(ttl.nanos()));
        let preferences_db = database.clone();

        // 29. the settings service with the applier: every setter from
        // `app.go` and `tasksettings.go`.
        let applier: Arc<dyn Applier> = Arc::new(SettingsApplier {
            limit: Arc::clone(&limit),
            level: Arc::clone(&log_handle),
            ttl: Arc::clone(&playback_ttl),
            search: Arc::clone(&search_index),
            policy: Arc::clone(&search_policy),
            still_policy: Arc::clone(&still_policy),
            keep_missing: Arc::clone(&keep_missing),
            max_age: Arc::clone(&metadata_max_age),
            max_size: Arc::clone(&metadata_max_size),
            tasks: Arc::clone(&task_live),
            thresholds: Arc::clone(&thresholds),
            defaults: Arc::clone(&playback_defaults),
            server_name: Arc::clone(&server_name),
            trusted_proxies: Arc::clone(&trusted_proxies),
            scrape_access: Arc::clone(&scrape_access),
            signin: Arc::clone(&signin),
            library_scan_schedule: Arc::clone(&library_scan_schedule),
            zone: Arc::clone(&server_zone),
            changes: Arc::clone(&metadata_tasks),
            metadata_service: Arc::clone(&service),
            sweep: Arc::clone(&sweep_live),
            prune: Arc::clone(&prune_live_schedule),
            schedules: Arc::clone(&schedules),
            engine: Arc::clone(&engine),
            tmdb: Arc::clone(&provider),
            tvdb: Arc::clone(&tvdb_client),
            routing: Arc::clone(&routing),
            requests: Arc::clone(&requests),
            export_strm: Arc::clone(&export_strm),
            webdav: Arc::clone(&webdav),
            nfs: Arc::clone(&nfs),
        });
        let settings_service = Arc::new(Settings::new(
            env_cfg,
            settings_store,
            Some(applier),
            settings::service::Options {
                running_work_dir: cfg.transcode_work_dir.clone(),
                running: config::settings()
                    .into_iter()
                    .filter(|s| s.startup)
                    .map(|s| {
                        let text = s.format(&config::config_value(&cfg, &s.key));
                        (s.key, text)
                    })
                    .collect(),
                ignored_work_dir: ignored_work_dir.unwrap_or_default(),
                libraries: Some(Arc::new(LibraryRootsSource {
                    store: Arc::clone(&store),
                })),
                export: vec![Arc::clone(&export_strm) as _, Arc::clone(&nfs) as _],
            },
        ));

        // 30. the stored log's purge and the end of the debug window.
        schedules.register(
            "logs.purge",
            "Stored log purge",
            &crate::schedule::Schedule::Every(Duration(crate::timestamp::HOUR.0)),
            false,
        );
        let logs_token = CancellationToken::new();
        let logs_maintenance = start_logs_maintenance(
            Arc::clone(&log_handle),
            Arc::clone(&settings_service),
            Arc::clone(&schedules),
            crate::admin::issues::Store::new(database.clone()),
            logs_token.clone(),
        );

        // 31. the daily database snapshot (SQLite files only).
        let snapshots = if snapshots_apply(&cfg) {
            schedules.register(
                SNAPSHOT_TIMER,
                "Database snapshot",
                &crate::schedule::Schedule::Every(Duration(crate::timestamp::DAY.0)),
                false,
            );
            let token = CancellationToken::new();
            let handle = start_snapshots(
                database.clone(),
                db::backup::dir(&cfg.data_dir),
                Arc::clone(&schedules),
                token.clone(),
            );
            Some((token, handle))
        } else {
            None
        };

        let reindex = Arc::new(search::tasks::Starter::new(Arc::clone(&scheduler)));
        let lounge_deps = Arc::new(crate::lounge::catalog_deps::CatalogDeps::new(
            Arc::clone(&store),
            Arc::clone(&access_service),
            Arc::clone(&scanner) as Arc<dyn crate::playback::start::Prober>,
        ));
        let lounges = match crate::lounge::registry::Registry::boot(
            Arc::new(crate::lounge::store::Store::new(database.clone())),
            lounge_deps,
            Arc::new(Timestamp::now),
            CancellationToken::new(),
        )
        .await
        {
            Ok(lounges) => {
                lounges.metrics().register(&registry);
                scanner.set_lounges(lounges.clone());
                Arc::new(lounges)
            }
            Err(e) => {
                database.close().await;
                return Err(format!("app: lounges: {e}").into());
            }
        };
        let app = Arc::new(App {
            config: cfg,
            log,
            db: database,
            store,
            users: user_service,
            signin,
            access: access_service,
            engine,
            search: search_index,
            online,
            scans,
            scanner,
            lounges,
            segments: segments_tasks,
            attributions,
            metadata: metadata_tasks,
            still_fetcher: Arc::new(metadata::StillDownloads::new(Arc::clone(&service))),
            reindex,
            schedules,
            tasks: scheduler,
            signer,
            progress: progress_store,
            fast_start,
            thresholds,
            playback_defaults,
            preferences: Arc::new(preferences::Store::new(preferences_db, None)),
            activity: recorder,
            metrics: registry,
            media_bytes,
            history,
            sessions: session_reg,
            transcode_limit: limit,
            settings: settings_service,
            metadata_providers: provider_infos,
            started_at: Timestamp::now(),
            task_live,
            log_handle,
            owns_engine,
            server_name,
            trusted_proxies,
            scrape_access,
            library_scan_schedule,
            playback_ttl,
            search_policy,
            metadata_max_age,
            memory: deps
                .memory
                .clone()
                .unwrap_or_else(|| Arc::new(crate::admin::dashboard::NoMemory)),
            sampler: Mutex::new(Some(sampler_stop)),
            sweep: Mutex::new(Some((sweep_token, sweep))),
            timers: Mutex::new(Some((timers_token, timed_handle))),
            prune: Mutex::new(Some((prune_token, prune))),
            logs_maintenance: Mutex::new(Some((logs_token, logs_maintenance))),
            snapshots: Mutex::new(snapshots),
            credits: Mutex::new(credits),
            scan_timer: Mutex::new(Some(scan_timer)),
            requests,
            export_strm,
            webdav,
            nfs,
            downloads: Mutex::new(Some((
                poll_token,
                vec![
                    poll_handle,
                    sweep_handle,
                    wanted_handle,
                    health_handle,
                    fast_start_handle,
                    export_handle,
                ],
            ))),
            scheduler_run: Mutex::new(Some((scheduler_token, scheduler_run))),
            closed: Mutex::new(false),
        });
        Ok(app)
    }

    /// The name the admin dashboard shows; empty for none.
    pub fn server_name(&self) -> String {
        self.server_name.load().as_ref().clone()
    }

    /// The scan schedule (an interval, cron text or `manual`) a new library
    /// gets when its create request names none.
    pub fn library_scan_schedule_default(&self) -> String {
        self.library_scan_schedule.load().as_ref().clone()
    }

    /// The online search policy in effect.
    pub fn online_policy(&self) -> OnlinePolicy {
        self.search_policy.load().as_ref().clone()
    }

    /// The provider-data max age in effect, applied at the next sweep.
    pub fn title_metadata_max_age(&self) -> Duration {
        Duration(self.metadata_max_age.load(Ordering::Relaxed))
    }

    /// How long a link issued now stays valid. Read for every new link.
    pub fn playback_link_ttl(&self) -> Duration {
        Duration(self.playback_ttl.load(Ordering::Relaxed))
    }

    /// Whether a scan, metadata job or title move is queued, running or
    /// paused for the library. A store failure counts as busy.
    pub async fn busy(&self, library_id: &str) -> bool {
        for kind in [scan::JOB_KIND, metadata::JOB_KIND] {
            match self.tasks.store().active_job(kind, library_id).await {
                Ok(job) => {
                    if job.is_some() {
                        return true;
                    }
                }
                Err(_) => return true,
            }
        }
        crate::admin::titles::moving::library_moving(self.tasks.store(), library_id).await
    }

    /// Stops the background work and releases the database, in Go's order:
    /// the sampler, the sweep, the scan timer and the tasks; then the engine
    /// if this app built it, the activity recorder and the database.
    pub async fn close(&self) -> std::result::Result<(), String> {
        {
            let mut closed = self.closed.lock().expect("app: closed lock");
            if *closed {
                return Ok(());
            }
            *closed = true;
        }
        let mut errors: Vec<String> = Vec::new();

        // Take every handle before awaiting, so no lock guard is held across a
        // suspension point.
        let sampler = self.sampler.lock().expect("app: sampler").take();
        let sweep = self.sweep.lock().expect("app: sweep").take();
        let scan_timer = self.scan_timer.lock().expect("app: scan timer").take();
        let downloads = self.downloads.lock().expect("app: downloads").take();
        let timers = self.timers.lock().expect("app: timers").take();
        let prune = self.prune.lock().expect("app: prune").take();
        let logs_maintenance = self.logs_maintenance.lock().expect("app: logs").take();
        let snapshots = self.snapshots.lock().expect("app: snapshots").take();
        let credits = self.credits.lock().expect("app: credits").take();
        let scheduler_run = self.scheduler_run.lock().expect("app: scheduler").take();

        if let Some(stop) = sampler {
            stop.stop().await;
        }
        if let Some((token, handle)) = sweep {
            token.cancel();
            let _ = handle.await;
        }
        if let Some(handle) = scan_timer {
            handle.stop().await;
        }
        if let Some((token, handles)) = downloads {
            token.cancel();
            for handle in handles {
                let _ = handle.await;
            }
        }
        if let Some((token, handle)) = timers {
            token.cancel();
            let _ = handle.await;
        }
        if let Some((token, handle)) = prune {
            token.cancel();
            let _ = handle.await;
        }
        if let Some((token, handle)) = logs_maintenance {
            token.cancel();
            let _ = handle.await;
        }
        if let Some((token, handle)) = snapshots {
            token.cancel();
            let _ = handle.await;
        }
        if let Some(handle) = credits {
            let _ = handle.await;
        }
        self.lounges.shutdown().await;
        self.nfs.close().await;
        // The scheduler stops before the engine, so no worker is mid-probe.
        if let Some((token, handle)) = scheduler_run {
            token.cancel();
            self.tasks.close().await;
            let _ = handle.await;
        }
        if self.owns_engine {
            if let Err(e) = self.engine.close().await {
                errors.push(e.to_string());
            }
        }
        self.activity.close().await;
        self.db.close().await;
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("\n"))
        }
    }
}

impl crate::catalog::libraries::Busy for App {
    fn busy<'a>(
        &'a self,
        library_id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
        Box::pin(App::busy(self, library_id))
    }
}

/// The library roots the work dir must stay out of, read from the catalog on
/// every check (handoff O23).
struct LibraryRootsSource {
    store: Arc<Store>,
}

impl LibraryRoots for LibraryRootsSource {
    fn root_paths(
        &self,
    ) -> settings::workdir::BoxFuture<'_, std::result::Result<Vec<String>, String>> {
        let store = Arc::clone(&self.store);
        Box::pin(async move {
            let libraries = store.list_libraries().await.map_err(|e| e.to_string())?;
            Ok(libraries
                .into_iter()
                .map(|library| library.root_path)
                .collect())
        })
    }
}

/// Adapts a metadata provider to online search, as Go's `onlineProvider` did.
struct OnlineProviderAdapter {
    provider: Arc<dyn metadata::Provider>,
    routing: Arc<metadata::Routing>,
    tmdb: Option<Arc<tmdb::Client>>,
}

#[async_trait::async_trait]
impl search::online::OnlineProvider for OnlineProviderAdapter {
    fn name(&self) -> &str {
        self.provider.name()
    }

    fn serves(&self, kind: &str) -> bool {
        let kind = if kind == crate::search::KIND_SERIES {
            metadata::Kind::Series
        } else {
            metadata::Kind::Movie
        };
        self.routing.serves(self.provider.name(), kind)
    }

    fn as_mixed(&self) -> Option<&dyn search::online::MixedOnlineProvider> {
        self.tmdb.as_deref().map(|client| client as _)
    }

    async fn search(
        &self,
        kind: &str,
        query: &str,
        year: i64,
    ) -> std::result::Result<Vec<search::online::OnlineResult>, search::online::ProviderError> {
        let q = metadata::Query {
            title: query.to_string(),
            year,
        };
        let candidates = match kind {
            crate::search::KIND_MOVIE => self.provider.search_movie(&q).await,
            crate::search::KIND_SERIES => match self.provider.as_series() {
                Some(series) => series.search_series(&q).await,
                None => return Ok(Vec::new()),
            },
            _ => Ok(Vec::new()),
        };
        let candidates = candidates.map_err(online_provider_error)?;
        let mut results = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            results.push(online_result(candidate, self.provider.as_poster_resolver()).await);
        }
        Ok(results)
    }
}

#[async_trait::async_trait]
impl search::online::MixedOnlineProvider for tmdb::Client {
    async fn search_mixed(
        &self,
        query: &str,
    ) -> std::result::Result<
        Vec<(&'static str, search::online::OnlineResult)>,
        search::online::ProviderError,
    > {
        let candidates = tmdb::Client::search_mixed(self, query)
            .await
            .map_err(online_provider_error)?;
        let mut results = Vec::with_capacity(candidates.len());
        for (kind, candidate) in candidates {
            let kind = match kind {
                metadata::Kind::Movie => search::KIND_MOVIE,
                metadata::Kind::Series => search::KIND_SERIES,
            };
            results.push((kind, online_result(candidate, Some(self)).await));
        }
        Ok(results)
    }
}

fn online_provider_error(error: metadata::Error) -> search::online::ProviderError {
    match error {
        metadata::Error::NotConfigured => search::online::ProviderError::NotConfigured,
        error => search::online::ProviderError::Failed(error.to_string()),
    }
}

async fn online_result(
    candidate: metadata::Candidate,
    resolver: Option<&dyn metadata::PosterResolver>,
) -> search::online::OnlineResult {
    let poster_url = match resolver {
        Some(resolver) if !candidate.poster_path.is_empty() => resolver
            .poster_url(&candidate.poster_path)
            .await
            .unwrap_or_default(),
        _ => String::new(),
    };
    search::online::OnlineResult {
        provider_id: candidate.external_id,
        title: candidate.title,
        original_title: candidate.original_title,
        original_language: candidate.original_language,
        year: candidate.year,
        date: candidate.date,
        overview: candidate.overview,
        poster_url,
        popularity: candidate.popularity,
    }
}

/// The app's implementation of the settings applier: every live component.
struct SettingsApplier {
    signin: Arc<crate::accounts::signin::SignIn>,
    limit: Arc<admission::Limiter>,
    level: Arc<dyn logging::Handle>,
    ttl: Arc<AtomicI64>,
    search: Arc<search::Index>,
    policy: Arc<Live<OnlinePolicy>>,
    still_policy: Arc<Live<metadata::StillPolicy>>,
    keep_missing: Arc<Live<bool>>,
    max_age: Arc<AtomicI64>,
    max_size: Arc<AtomicI64>,
    tasks: Arc<tasksettings::TaskSettings>,
    thresholds: Arc<progress::Thresholds>,
    defaults: Arc<selection::DefaultsHolder>,
    server_name: Arc<Live<String>>,
    trusted_proxies: Arc<TrustedProxies>,
    scrape_access: Arc<ScrapeAccess>,
    library_scan_schedule: Arc<Live<String>>,
    zone: Arc<crate::schedule::ServerZone>,
    changes: Arc<metadata::Tasks>,
    metadata_service: Arc<metadata::Service>,
    /// The title sweep's schedule.
    sweep: Arc<crate::schedule::Live>,
    /// The job history prune's schedule.
    prune: Arc<crate::schedule::Live>,
    schedules: Arc<crate::admin::schedules::Registry>,
    engine: Arc<dyn vodengine::Engine>,
    tmdb: Arc<tmdb::Client>,
    tvdb: Arc<metadata::tvdb::Client>,
    routing: Arc<metadata::Routing>,
    requests: Arc<crate::acquisition::requests::Requests>,
    export_strm: Arc<crate::export::strm::Export>,
    webdav: Arc<crate::export::dav::Switch>,
    nfs: Arc<crate::export::nfs::Nfs>,
}

impl Applier for SettingsApplier {
    fn set_nfs_setting(&self, key: &str, value: &SettingValue) {
        self.nfs.set_setting(key, value);
    }

    fn set_export_setting(&self, key: &str, value: &SettingValue) {
        self.export_strm.set_setting(key, value.text());
    }

    fn set_webdav_enabled(&self, on: bool) {
        self.webdav.set(on);
    }

    fn set_requests_need_approval(&self, on: bool) {
        self.requests.set_approval(on);
    }

    fn set_signin_setting(&self, key: &str, value: &SettingValue) {
        match key {
            "KOWNIP_SERVER_PUBLIC_URL" => {
                let text = value.text().trim();
                // The settings service checked the URL; an unusable one is off.
                let url = (!text.is_empty())
                    .then(|| config::publicurl::PublicUrl::parse(text).ok())
                    .flatten();
                self.signin.set_public_url(url);
                self.export_strm.set_setting(key, text);
            }
            "KOWNIP_ACCOUNTS_SIGNIN_METHODS" => self.signin.set_methods(
                crate::platform::config::SigninMethods::parse(value.text()).unwrap_or_default(),
            ),
            "KOWNIP_SIGNIN_ARTWORK" => self.signin.set_artwork(
                crate::platform::config::SigninArtwork::parse(value.text()).unwrap_or_default(),
            ),
            _ => {}
        }
    }

    fn set_metadata_provider(&self, choice: &str) {
        if let Some(choice) = metadata::Choice::parse(choice) {
            self.routing.set(choice);
        }
    }

    fn set_secret(&self, key: &str, secret: &Secret) {
        match key {
            "KOWNIP_METADATA_TMDB_API_KEY" => self.tmdb.set_api_key(secret.clone()),
            "KOWNIP_METADATA_TVDB_API_KEY" => self.tvdb.set_api_key(secret.clone()),
            "KOWNIP_METRICS_TOKEN" => self.scrape_access.set_token(secret.clone()),
            _ => {}
        }
    }

    fn set_log_level(&self, level: Level) {
        self.level.set_level(level);
    }

    fn set_logs_setting(&self, key: &str, value: &SettingValue) {
        self.level.set_logs_setting(key, value);
    }

    fn set_transcode_max_streams(&self, n: i64) {
        self.limit.set_max_streams(n);
    }

    fn set_transcode_max_concurrent(&self, n: i64) {
        self.limit.set_max_concurrent(n);
    }

    fn set_playback_link_ttl(&self, ttl: Duration) {
        let ttl = if ttl.nanos() == 0 {
            config::DEFAULT_PLAYBACK_LINK_TTL
        } else {
            ttl
        };
        self.ttl.store(ttl.nanos(), Ordering::Relaxed);
        self.limit.set_ttl(ttl);
    }

    fn set_playback_setting(&self, key: &str, value: &SettingValue) {
        match key {
            "KOWNIP_PLAYBACK_RESUME_MIN_PERCENT" => self.thresholds.set_min(value.integer()),
            "KOWNIP_PLAYBACK_RESUME_MAX_PERCENT" => self.thresholds.set_max(value.integer()),
            _ => {
                let mut defaults = self.defaults.get();
                match key {
                    "KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_LANGUAGE" => {
                        defaults.subtitle_language = value.text().to_string()
                    }
                    "KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_MODE" => {
                        defaults.subtitle_mode = value.text().to_string()
                    }
                    "KOWNIP_PLAYBACK_AUDIO_DEFAULT_LANGUAGE" => {
                        defaults.audio_language = value.text().to_string()
                    }
                    "KOWNIP_PLAYBACK_AUDIO_USE_DEFAULT_TRACK" => {
                        defaults.audio_no_default_track = value.text() != "true"
                    }
                    _ => return,
                }
                self.defaults.set(defaults);
            }
        }
    }

    fn set_server_setting(&self, key: &str, value: &SettingValue) {
        match key {
            "KOWNIP_SERVER_NAME" => self.server_name.store(value.text().to_string()),
            "KOWNIP_SERVER_TRUSTED_PROXIES" => self
                .trusted_proxies
                .set(client_addr::parse_list(value.text()).unwrap_or_default()),
            "KOWNIP_LIBRARIES_DEFAULT_SCAN_SCHEDULE" => {
                self.library_scan_schedule.store(value.text().to_string())
            }
            "KOWNIP_SERVER_TIMEZONE" => {
                self.zone.set(crate::schedule::zone_or_host(value.text()));
                self.changes.zone_changed();
                self.sweep.zone_changed();
                self.prune.zone_changed();
            }
            _ => {}
        }
    }

    fn set_task_setting(&self, key: &str, value: &SettingValue) {
        let timer = match key {
            "KOWNIP_METADATA_CHANGES_SCHEDULE" => Some((
                "metadata.changes",
                config::DEFAULT_METADATA_CHANGES_SCHEDULE,
            )),
            "KOWNIP_METADATA_SWEEP_SCHEDULE" => {
                Some(("metadata.sweep", config::DEFAULT_METADATA_SWEEP_SCHEDULE))
            }
            "KOWNIP_JOBS_PRUNE_SCHEDULE" => {
                Some(("tasks.prune", config::DEFAULT_JOBS_PRUNE_SCHEDULE))
            }
            _ => None,
        };
        if let Some((id, default)) = timer {
            let schedule =
                crate::schedule::Schedule::parse(value.text(), false).unwrap_or_else(|_| {
                    crate::schedule::Schedule::parse(default, false)
                        .expect("the default schedule is valid")
                });
            self.schedules.set_schedule(id, &schedule);
            match id {
                "metadata.changes" => self.changes.set_changes_schedule(schedule),
                "metadata.sweep" => self.sweep.set(schedule),
                _ => self.prune.set(schedule),
            }
            return;
        }
        self.tasks.set(key, value);
    }

    fn set_search_setting(&self, key: &str, value: &SettingValue) {
        match key {
            "KOWNIP_METADATA_STILLS"
            | "KOWNIP_METADATA_STILLS_MAX_SIZE"
            | "KOWNIP_METADATA_STILLS_MAX_AGE" => {
                let mut policy = self.still_policy.load().as_ref().clone();
                match key {
                    "KOWNIP_METADATA_STILLS" => policy.off = value.text() == "off",
                    "KOWNIP_METADATA_STILLS_MAX_SIZE" => {
                        policy.max_bytes = value.integer().saturating_mul(1_000_000_000)
                    }
                    _ => policy.max_age = Duration::parse(value.text()).unwrap_or_default(),
                }
                self.still_policy.store(policy);
                let service = Arc::clone(&self.metadata_service);
                tokio::spawn(async move {
                    if let Err(error) = service.clean_stills().await {
                        tracing::warn!(%error, "metadata: still cleanup failed");
                    }
                });
            }
            "KOWNIP_METADATA_EPISODES_WITHOUT_FILES" => {
                let keep = value.text() != "off";
                self.keep_missing.store(keep);
                if !keep {
                    let service = Arc::clone(&self.metadata_service);
                    tokio::spawn(async move {
                        if let Err(error) = service.clean_episodes_without_files().await {
                            tracing::warn!(%error, "metadata: episode cleanup failed");
                        }
                    });
                }
            }
            "KOWNIP_SEARCH_ONLINE_FOR_USERS" | "KOWNIP_SEARCH_ONLINE_PER_MINUTE" => {
                let mut policy = self.policy.load().as_ref().clone();
                if key == "KOWNIP_SEARCH_ONLINE_FOR_USERS" {
                    policy.users_allowed = value.text() == "true";
                } else {
                    policy.per_minute = value.integer();
                }
                self.policy.store(policy);
            }
            "KOWNIP_SEARCH_METADATA_MAX_AGE" => {
                if let Ok(d) = Duration::parse(value.text()) {
                    self.max_age.store(d.nanos(), Ordering::Relaxed);
                }
            }
            "KOWNIP_SEARCH_METADATA_MAX_SIZE" => {
                let gigabytes = value.integer();
                self.max_size.store(gigabytes, Ordering::Relaxed);
                let service = Arc::clone(&self.metadata_service);
                tokio::spawn(async move {
                    if let Err(error) = service
                        .sweep_cache_size(gigabytes.saturating_mul(1_000_000_000))
                        .await
                    {
                        tracing::warn!(%error, "metadata: cache size cleanup failed");
                    }
                });
            }
            "KOWNIP_SEARCH_ALIAS_LANGUAGES" | "KOWNIP_SEARCH_ALIAS_COUNTRIES" => {
                let (mut languages, mut countries) = self.search.alias_filter();
                if key == "KOWNIP_SEARCH_ALIAS_LANGUAGES" {
                    languages = split_list(value.text());
                } else {
                    countries = split_list(value.text());
                }
                self.search.set_alias_filter(&languages, &countries);
            }
            _ => {}
        }
    }

    fn set_hardware(&self, settings: settings::service::HardwareSettings) {
        let engine = Arc::clone(&self.engine);
        let hardware = vodengine::HWSettings {
            accel: settings.mode,
            device: settings.device,
            decode: settings.decode,
            max_sessions: settings.max_sessions,
            prefer: settings.prefer,
        };
        // It applies to streams that start afterwards; a stub engine has
        // nothing to change but accepts the call.
        tokio::spawn(async move {
            if let Err(e) = engine.set_hardware(&hardware).await {
                tracing::warn!(error = %e, "hardware settings not applied");
            }
        });
    }
}

/// Maps the playback settings in `cfg` to the track defaults.
fn selection_defaults(cfg: &Config) -> selection::Defaults {
    selection::Defaults {
        audio_language: cfg.audio_default_language.clone(),
        audio_no_default_track: !cfg.audio_use_default_track,
        subtitle_language: cfg.subtitle_default_language.clone(),
        subtitle_mode: cfg.subtitle_default_mode.clone(),
    }
}

/// Splits a comma-separated setting into its trimmed parts.
fn split_list(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

/// Checks the stored transcode work dir against the libraries and the disk. An
/// unusable one is removed from `stored`, so the environment or default
/// applies for this run, and returned so the settings report it.
async fn ignore_unusable_work_dir(
    log: &Arc<dyn Log>,
    store: &Store,
    stored: &mut HashMap<String, String>,
) -> Result<Option<String>> {
    const KEY: &str = "KOWNIP_TRANSCODE_WORK_DIR";
    let Some(raw) = stored.get(KEY).cloned() else {
        return Ok(None);
    };
    let roots = store
        .list_libraries()
        .await
        .map_err(|e| format!("app: library roots: {e}"))?
        .into_iter()
        .map(|library| library.root_path)
        .collect::<Vec<_>>();
    if let Err(reason) = settings::workdir::check_stored_work_dir(&raw, &roots) {
        log.warn(
            "stored setting ignored; using the environment or default for this run",
            &[
                ("key", KEY.to_string()),
                ("stored", raw.clone()),
                ("reason", reason),
            ],
        );
        stored.remove(KEY);
        return Ok(Some(raw));
    }
    Ok(None)
}

/// Builds the real vod engine over the catalog, as Go's `newVodEngine` did.
///
/// The second value is set when the engine came up with transcoding off
/// because the ffmpeg moss found on PATH cannot run vod transcoding (a missing
/// decoder, no libzimg, too old); it holds vod's reason. An ffmpeg the admin
/// named with KOWNIP_TRANSCODE_FFMPEG_PATH is never second-guessed: if vod rejects it,
/// that is the error. Hardware that is missing needs no such step, because
/// vod's own probe and policy already send those streams to software.
fn new_vod_engine(
    cfg: &Config,
    hooks: vodengine::Hooks,
) -> Result<(Arc<dyn vodengine::Engine>, Option<String>)> {
    let index = vodengine::indexdb::open(&cfg.db_driver, &cfg.db_dsn)
        .map_err(|e| format!("app: vod engine: {e}"))?;
    let dialect = if cfg.db_driver == "postgres" {
        vodengine::IndexDialect::Postgres
    } else {
        vodengine::IndexDialect::Sqlite
    };
    let locator = local::DbLocator::new(&cfg.db_driver, &cfg.db_dsn)
        .map_err(|e| format!("app: vod engine: {e}"))?;
    let source = Arc::new(local::new(Arc::new(locator))) as Arc<dyn vodengine::Source>;
    let open = |ffmpeg_path: &str| {
        vodengine::adapter::open_engine(vodengine::adapter::EngineOptions {
            source: Arc::clone(&source),
            segment_duration_ms: cfg.segment_duration_ms,
            index_db: index.clone(),
            index_dialect: dialect.clone(),
            hooks: hooks.clone(),
            transcode: vodengine::TranscodeOptions {
                ffmpeg_path: ffmpeg_path.to_string(),
                work_dir: cfg.transcode_work_dir.clone(),
                cache_bytes: cfg.transcode_cache_bytes,
                max_concurrent: cfg.transcode_max_concurrent,
                hw_accel: cfg.hw_accel.clone(),
                hw_device: cfg.hw_accel_device.clone(),
                hw_decode: cfg.hw_accel_decode.clone(),
                hw_max_sessions: cfg.hw_accel_max_sessions,
                hw_prefer: cfg.hw_accel_prefer.clone(),
                ..vodengine::TranscodeOptions::default()
            },
            authorizer: None,
        })
    };
    match open(&cfg.ffmpeg_path) {
        Ok(engine) => Ok((Arc::new(engine), None)),
        Err(first) if !cfg.ffmpeg_path.is_empty() && !cfg.ffmpeg_explicit => {
            // Retry with transcoding off. If that fails too the ffmpeg was not
            // the problem, and the second error is the one worth reporting.
            let engine = open("").map_err(|e| format!("app: vod engine: {}", e.message()))?;
            Ok((Arc::new(engine), Some(first.message().to_string())))
        }
        Err(e) => Err(format!("app: vod engine: {}", e.message()).into()),
    }
}

/// The one cleanup path for a failure after the engine exists.
async fn fail_engine(
    message: String,
    engine: &Arc<dyn vodengine::Engine>,
    owns_engine: bool,
    recorder: &Arc<activity::Recorder>,
    database: &Db,
) -> Error {
    if owns_engine {
        let _ = engine.close().await;
    }
    let _ = recorder.close().await;
    database.close().await;
    message.into()
}

/// The title sweep: once a minute, then daily, until cancelled.
fn start_title_sweep(
    service: Arc<metadata::Service>,
    max_age: Arc<AtomicI64>,
    max_size: Arc<AtomicI64>,
    schedules: Arc<crate::admin::schedules::Registry>,
    schedule: Arc<crate::schedule::Live>,
    token: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        // An interval first runs a minute after start; a cron schedule waits
        // for its first time. After a pass, the schedule decides.
        let mut first = true;
        loop {
            let now = Timestamp::now();
            let at = if first && schedule.is_interval() {
                now.add(Duration(crate::timestamp::MINUTE.0))
            } else {
                schedule
                    .next(now)
                    .unwrap_or(now.add(Duration(crate::timestamp::DAY.0)))
            };
            schedules.planned("metadata.sweep", at);
            let wait = Duration(((at.0 - now.0).max(0)) * 1_000_000);
            tokio::select! {
                _ = token.cancelled() => return,
                _ = schedule.changed() => {
                    // A new schedule or time zone: plan again, without a pass.
                    first = false;
                    continue;
                }
                _ = tokio::time::sleep(wait.std()) => {}
            }
            first = false;
            let age = Duration(max_age.load(Ordering::Relaxed));
            let swept = service.sweep_titles(age, &token).await;
            let gigabytes = max_size.load(Ordering::Relaxed);
            if let Err(error) = service
                .sweep_cache_size(gigabytes.saturating_mul(1_000_000_000))
                .await
            {
                tracing::warn!(%error, "metadata: cache size cleanup failed");
            }
            if let Err(error) = service.clean_stills().await {
                tracing::warn!(%error, "metadata: still cleanup failed");
            }
            schedules.ran("metadata.sweep");
            match swept {
                Ok(result) => {
                    if result.refreshed + result.deleted + result.failed > 0 {
                        tracing::info!(
                            refreshed = result.refreshed,
                            deleted = result.deleted,
                            failed = result.failed,
                            "metadata: swept stored provider data"
                        );
                    }
                }
                Err(e) => {
                    if !token.is_cancelled() {
                        tracing::warn!(error = %e, "metadata: sweep of stored provider data failed");
                    }
                }
            }
        }
    })
}

/// Purges the stored log every hour (the first time a minute after start) and
/// clears `KOWNIP_LOGS_DEBUG_UNTIL` once the window has passed. The filters
/// already drop back on their own; clearing the setting tells the admin
/// portal.
fn start_logs_maintenance(
    handle: Arc<dyn logging::Handle>,
    settings: Arc<Settings>,
    schedules: Arc<crate::admin::schedules::Registry>,
    issues: crate::admin::issues::Store,
    token: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut next_purge = Timestamp::now().add(Duration(crate::timestamp::MINUTE.0));
        schedules.planned("logs.purge", next_purge);
        let mut cleared: Option<Timestamp> = None;
        loop {
            tokio::select! {
                _ = token.cancelled() => return,
                _ = tokio::time::sleep(std::time::Duration::from_secs(30)) => {}
            }
            let now = Timestamp::now();
            if let Some(until) = handle.debug_until() {
                // Once per window: a value from the environment stays.
                if until <= now && cleared != Some(until) {
                    cleared = Some(until);
                    let patch = std::collections::BTreeMap::from([(
                        config::LOGS_DEBUG_UNTIL.to_string(),
                        serde_json::value::RawValue::from_string("null".to_string())
                            .expect("null is JSON"),
                    )]);
                    if let Err(e) = settings.patch(patch).await {
                        tracing::warn!(error = ?e, "logs: cannot clear the debug window");
                    }
                }
            }
            if now >= next_purge {
                let purge = Arc::clone(&handle);
                let _ = tokio::task::spawn_blocking(move || purge.purge()).await;
                // Resolved issues go after a month; open ones stay.
                let before = Timestamp(now.0 - crate::admin::issues::RESOLVED_MAX_AGE_MS);
                if let Err(e) = issues.purge_resolved(before).await {
                    tracing::warn!(error = %e, "issues: purge failed");
                }
                schedules.ran("logs.purge");
                next_purge = Timestamp::now().add(Duration(crate::timestamp::HOUR.0));
                schedules.planned("logs.purge", next_purge);
            }
        }
    })
}

/// The id of the daily snapshot timer on the Schedules page.
const SNAPSHOT_TIMER: &str = "db.backup";

/// Whether the database is a SQLite file, the only kind the snapshots cover.
fn snapshots_apply(cfg: &Config) -> bool {
    cfg.db_driver == "sqlite" && !db::is_memory_dsn(&cfg.db_dsn)
}

/// Applies the pending migrations. On a SQLite file that already has applied
/// migrations, it first writes a snapshot, so a failed or wrong migration can
/// be undone by restoring that file. When the snapshot fails, no migration
/// runs and the server does not start.
async fn migrate_with_snapshot(cfg: &Config, database: &Db) -> std::result::Result<(), String> {
    let plan = db::plan(database).await.map_err(|e| e.to_string())?;
    if snapshots_apply(cfg) && plan.applied > 0 && !plan.pending.is_empty() {
        let dir = db::backup::dir(&cfg.data_dir);
        let path = db::backup::snapshot(
            database,
            &dir,
            db::backup::LABEL_PRE_MIGRATE,
            Timestamp::now(),
        )
        .await
        .map_err(|e| format!("app: snapshot before migrations (no migration ran): {e}"))?;
        tracing::info!(
            path = %path.display(),
            pending = plan.pending.len(),
            "db: wrote a snapshot before migrations"
        );
        if let Err(e) = db::backup::prune(&dir, db::backup::KEEP) {
            tracing::warn!(error = %e, "db: cannot prune old snapshots");
        }
    }
    db::migrate(database).await.map_err(|e| e.to_string())
}

/// Writes a database snapshot ten minutes after start and then once a day,
/// and keeps the newest [`db::backup::KEEP`]. A failed snapshot is a warning;
/// the next one is tried a day later.
fn start_snapshots(
    database: Db,
    dir: std::path::PathBuf,
    schedules: Arc<crate::admin::schedules::Registry>,
    token: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut next = Timestamp::now().add(Duration(10 * crate::timestamp::MINUTE.0));
        loop {
            schedules.planned(SNAPSHOT_TIMER, next);
            let wait = Duration((next.0 - Timestamp::now().0).max(0) * 1_000_000);
            tokio::select! {
                _ = token.cancelled() => return,
                _ = tokio::time::sleep(wait.std()) => {}
            }
            match db::backup::snapshot(&database, &dir, db::backup::LABEL_DAILY, Timestamp::now())
                .await
            {
                Ok(path) => tracing::info!(path = %path.display(), "db: wrote the daily snapshot"),
                Err(e) => tracing::warn!(error = %e, "db: the daily snapshot failed"),
            }
            if let Err(e) = db::backup::prune(&dir, db::backup::KEEP) {
                tracing::warn!(error = %e, "db: cannot prune old snapshots");
            }
            schedules.ran(SNAPSHOT_TIMER);
            next = Timestamp::now().add(Duration(crate::timestamp::DAY.0));
        }
    })
}

/// A signing key for this run: 32 random bytes in hex. It is kept nowhere, so
/// links issued before a restart stop verifying.
fn generate_signing_key() -> Secret {
    Secret::new(crate::platform::random::hex(32))
}

/// The credits model of `KOWNIP_SEGMENTS_CREDITS_MODEL` (kownip/moss#8):
/// `None` when the setting is empty or the model cannot be opened (logged;
/// detection runs without it).
fn credits_model(path: &str) -> Option<Arc<dyn crate::segments::detect::score::FrameScorer>> {
    if path.is_empty() {
        return None;
    }
    match crate::segments::detect::score::load(std::path::Path::new(path)) {
        Ok(model) => Some(model),
        Err(error) => {
            tracing::warn!(%error, "segments: running without a credits model");
            None
        }
    }
}
