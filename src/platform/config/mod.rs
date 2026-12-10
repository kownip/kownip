//! Loads moss settings from KOWNIP_* environment variables. Port of
//! `internal/platform/config`.
//!
//! The loader reads through the [`Env`] trait rather than `std::env` directly,
//! so tests can present an exact environment without mutating the process's;
//! [`load`] is the real entry point.

mod check;
pub mod nfs;
pub mod publicurl;
pub mod settings;

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::platform::secrets::Secret;
use crate::timestamp::{Duration, HOUR, MINUTE, SECOND};

pub use check::{BoxFuture, SettingsCheck};
pub use settings::{
    apply_stored, lookup_setting, resolve, settings, Resolved, Setting, SettingType, SettingValue,
    Source,
};

/// A friendlier alias for the resolved settings list.
pub type ResolvedSetting = Resolved;

/// 150 days: provider data is fetched again well inside TMDB's 6-month cache
/// limit even with a day between sweeps.
pub const DEFAULT_TITLE_METADATA_MAX_AGE: Duration = Duration(3600 * HOUR.nanos());

/// How long a background task waits before it counts as normal.
/// When moss checks the metadata provider for changed titles
/// (KOWNIP_METADATA_CHANGES_SCHEDULE): every 24 hours.
pub const DEFAULT_METADATA_CHANGES_SCHEDULE: &str = "24h0m0s";

/// When stored title data is swept for stale entries
/// (KOWNIP_METADATA_SWEEP_SCHEDULE): every 24 hours.
pub const DEFAULT_METADATA_SWEEP_SCHEDULE: &str = "24h0m0s";

/// When finished jobs are pruned (KOWNIP_JOBS_PRUNE_SCHEDULE): every hour.
pub const DEFAULT_JOBS_PRUNE_SCHEDULE: &str = "1h0m0s";
pub const DEFAULT_TASK_AGE_AFTER: Duration = Duration(6 * HOUR.nanos());

/// Finished jobs kept (KOWNIP_JOBS_KEEP).
pub const DEFAULT_JOB_KEEP: i64 = 200;
/// Age after which a finished job is pruned (KOWNIP_JOBS_MAX_AGE).
pub const DEFAULT_JOB_MAX_AGE: Duration = Duration(30 * 24 * HOUR.nanos());
/// Age after which a job log line is pruned (KOWNIP_JOBS_LOG_MAX_AGE).
pub const DEFAULT_JOB_LOG_MAX_AGE: Duration = Duration(7 * 24 * HOUR.nanos());
/// TMDB requests per second, every caller (KOWNIP_METADATA_TMDB_RATE).
pub const DEFAULT_TMDB_RATE: i64 = 40;
/// Request bucket size (KOWNIP_METADATA_TMDB_BURST).
pub const DEFAULT_TMDB_BURST: i64 = 40;
/// Percent of the rate background tasks may use (KOWNIP_METADATA_TMDB_TASK_SHARE).
pub const DEFAULT_TMDB_TASK_SHARE: i64 = 80;

/// The memory vod may keep parsed media files in, in bytes
/// (KOWNIP_PLAYBACK_MEDIA_CACHE_BYTES): 1 GiB.
pub const DEFAULT_MEDIA_CACHE_BYTES: i64 = 1 << 30;

/// The stored log's size cap in MB (KOWNIP_LOGS_MAX_SIZE_MB).
pub const DEFAULT_LOGS_MAX_SIZE_MB: i64 = 256;
/// How long debug and trace rows are kept (KOWNIP_LOGS_MAX_AGE_LOW).
pub const DEFAULT_LOGS_MAX_AGE_LOW: Duration = Duration(2 * 24 * HOUR.nanos());
/// How long info and request rows are kept (KOWNIP_LOGS_MAX_AGE_NORMAL).
pub const DEFAULT_LOGS_MAX_AGE_NORMAL: Duration = Duration(14 * 24 * HOUR.nanos());
/// How long warnings, errors and panics are kept (KOWNIP_LOGS_MAX_AGE_HIGH).
pub const DEFAULT_LOGS_MAX_AGE_HIGH: Duration = Duration(90 * 24 * HOUR.nanos());
/// The settings key of the debug logging window.
pub const LOGS_DEBUG_UNTIL: &str = "KOWNIP_LOGS_DEBUG_UNTIL";

/// The log folder when `KOWNIP_SERVER_LOG_DIR` is unset: `logs` in the data
/// directory.
pub fn default_log_dir(data_dir: &str) -> String {
    Path::new(data_dir)
        .join("logs")
        .to_string_lossy()
        .into_owned()
}

/// Covers a long film plus pauses.
pub const DEFAULT_PLAYBACK_LINK_TTL: Duration = Duration(6 * HOUR.nanos());
/// The gap after which a playback session is idle.
pub const DEFAULT_SESSION_IDLE: Duration = Duration(30 * SECOND.nanos());
/// The gap after which a playback session is no longer listed.
pub const DEFAULT_SESSION_DROP: Duration = Duration(5 * MINUTE.nanos());
/// The sign-in session lifetime, renewed by activity.
pub const DEFAULT_AUTH_SESSION_TTL: Duration = Duration(720 * HOUR.nanos());
/// The hard cap on a sign-in session, counted from sign-in.
pub const DEFAULT_AUTH_SESSION_MAX_AGE: Duration = Duration(2160 * HOUR.nanos());

/// A configuration problem. Several validation problems are joined with a
/// newline, as Go's `errors.Join` renders them.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct Error(String);

impl Error {
    pub(crate) fn msg(message: impl Into<String>) -> Self {
        Error(message.into())
    }

    /// The message, for callers that need to match on it.
    pub fn message(&self) -> &str {
        &self.0
    }

    fn join(errors: Vec<Error>) -> Option<Error> {
        if errors.is_empty() {
            return None;
        }
        Some(Error(
            errors
                .into_iter()
                .map(|e| e.0)
                .collect::<Vec<_>>()
                .join("\n"),
        ))
    }
}

/// The process environment, as the loader sees it.
pub trait Env {
    /// The variable's value, `None` when it is unset (`Some("")` when set but
    /// empty).
    fn var(&self, key: &str) -> Option<String>;
    /// The user's home directory, as `os.UserHomeDir`.
    fn home_dir(&self) -> Option<PathBuf>;
    /// Looks a binary up on PATH, as `exec.LookPath`.
    fn lookup_path(&self, name: &str) -> Option<PathBuf>;
}

/// The real process environment.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemEnv;

impl Env for SystemEnv {
    fn var(&self, key: &str) -> Option<String> {
        std::env::var_os(key).map(|value| value.to_string_lossy().into_owned())
    }

    fn home_dir(&self) -> Option<PathBuf> {
        match self.var("HOME") {
            Some(home) if !home.is_empty() => Some(PathBuf::from(home)),
            _ => None,
        }
    }

    fn lookup_path(&self, name: &str) -> Option<PathBuf> {
        if name.contains('/') {
            return executable(Path::new(name)).then(|| PathBuf::from(name));
        }
        let path = self.var("PATH")?;
        for dir in path.split(':') {
            if dir.is_empty() {
                continue;
            }
            let candidate = Path::new(dir).join(name);
            if executable(&candidate) {
                return Some(candidate);
            }
        }
        None
    }
}

fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(meta) => meta.is_file() && meta.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

/// The process configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// KOWNIP_SERVER_HTTP_ADDR, "127.0.0.1:8080".
    pub http_addr: String,
    /// KOWNIP_SERVER_DATA_DIR, "data".
    pub data_dir: String,
    /// KOWNIP_SERVER_CONFIG, `<data dir>/settings.toml`: the file that holds the
    /// settings an admin changed.
    pub settings_file: String,
    /// KOWNIP_SERVER_WEB_DIR, empty for none. When set, moss serves it at /app/.
    pub web_dir: String,
    /// KOWNIP_SERVER_DB_DRIVER, "sqlite" | "postgres".
    pub db_driver: String,
    /// KOWNIP_SERVER_DB_DSN; defaults to <data dir>/moss.db for sqlite.
    pub db_dsn: String,
    /// KOWNIP_SERVER_LOG_LEVEL, "debug" | "info" | "warn" | "error".
    pub log_level: String,
    /// KOWNIP_SERVER_LOG_DIR; defaults to <data dir>/logs. Holds `moss.log`.
    pub log_dir: String,
    /// KOWNIP_LOGS_STDERR (default true): whether log lines also go to stderr.
    pub logs_stderr: bool,
    /// KOWNIP_LOGS_MAX_SIZE_MB: the size cap of `logs.db`.
    pub logs_max_size_mb: i64,
    /// KOWNIP_LOGS_MAX_AGE_LOW: how long debug rows are kept.
    pub logs_max_age_low: Duration,
    /// KOWNIP_LOGS_MAX_AGE_NORMAL: how long info and request rows are kept.
    pub logs_max_age_normal: Duration,
    /// KOWNIP_LOGS_MAX_AGE_HIGH: how long warnings and errors are kept.
    pub logs_max_age_high: Duration,
    /// KOWNIP_LOGS_DEBUG_UNTIL: debug logging is on until this RFC 3339 time.
    /// Empty means off.
    pub logs_debug_until: String,
    /// KOWNIP_TRANSCODE_SEGMENT_DURATION_MS, 0 means vod's default (4000).
    pub segment_duration_ms: u64,
    /// KOWNIP_TRANSCODE_FFMPEG_PATH. Unset, it is the ffmpeg on PATH. Empty means
    /// transcoding is disabled and every playback answer stays a remux.
    pub ffmpeg_path: String,
    /// Whether KOWNIP_TRANSCODE_FFMPEG_PATH named a binary (set and not empty). An ffmpeg the admin named must work
    /// or moss refuses to start; one moss found on PATH that vod cannot use
    /// only turns transcoding off, so the server still serves remuxes.
    pub ffmpeg_explicit: bool,
    /// KOWNIP_TRANSCODE_WORK_DIR; defaults to <data dir>/transcode.
    pub transcode_work_dir: String,
    /// KOWNIP_TRANSCODE_CACHE_BYTES. Zero means vod's default.
    pub transcode_cache_bytes: i64,
    /// KOWNIP_PLAYBACK_MEDIA_CACHE_BYTES, writable, read at start: the byte cap
    /// of vod's parsed-media cache. At least 1.
    pub media_cache_bytes: i64,
    /// KOWNIP_TRANSCODE_MAX_CONCURRENT. Zero means unlimited.
    pub transcode_max_concurrent: i64,
    /// KOWNIP_TRANSCODE_HWACCEL: "none" (default) or one backend name.
    pub hw_accel: String,
    /// KOWNIP_TRANSCODE_HWACCEL_DEVICE.
    pub hw_accel_device: String,
    /// KOWNIP_TRANSCODE_HWACCEL_DECODE.
    pub hw_accel_decode: String,
    /// KOWNIP_TRANSCODE_HWACCEL_MAX_SESSIONS.
    pub hw_accel_max_sessions: i64,
    /// KOWNIP_TRANSCODE_HWACCEL_PREFER.
    pub hw_accel_prefer: String,
    /// KOWNIP_TRANSCODE_MAX_STREAMS. Zero means unlimited.
    pub transcode_max_streams: i64,
    /// KOWNIP_JOBS_WORKERS: the task scheduler's total lane size. Zero means auto.
    pub task_workers: i64,
    /// KOWNIP_JOBS_DISK_SLOTS. Zero means auto.
    pub task_disk_slots: i64,
    /// KOWNIP_JOBS_CPU_SLOTS. Zero means auto.
    pub task_cpu_slots: i64,
    /// KOWNIP_JOBS_TMDB_SLOTS. Zero means auto.
    pub task_tmdb_slots: i64,
    /// KOWNIP_JOBS_KEEP. Zero means the default.
    pub job_keep: i64,
    /// KOWNIP_JOBS_MAX_AGE. Zero means the default.
    pub job_max_age: Duration,
    /// KOWNIP_JOBS_LOG_MAX_AGE. Zero means the default.
    pub job_log_max_age: Duration,
    /// KOWNIP_METADATA_TMDB_RATE. Zero means the default.
    pub tmdb_rate: i64,
    /// KOWNIP_METADATA_TMDB_BURST. Zero means the default.
    pub tmdb_burst: i64,
    /// KOWNIP_METADATA_TMDB_TASK_SHARE. Zero means the default.
    pub tmdb_task_share: i64,
    /// KOWNIP_JOBS_AGE_AFTER.
    pub task_age_after: Duration,
    /// KOWNIP_METADATA_CHANGES_SCHEDULE: an interval or cron text. Empty means the default.
    pub metadata_changes_schedule: String,
    /// KOWNIP_METADATA_SWEEP_SCHEDULE: an interval or cron text. Empty means the default.
    pub metadata_sweep_schedule: String,
    /// KOWNIP_SEGMENTS_DETECT=false turns intro and credits detection off.
    pub segments_detect_off: bool,
    /// KOWNIP_SEGMENTS_QUIET_HOURS: `HH:MM-HH:MM` server time when detection
    /// may read files; empty means any time.
    pub segments_quiet_hours: String,
    /// KOWNIP_SEGMENTS_SCHEDULE: how often libraries are planned for
    /// detection (interval or cron). Empty means every 6 hours.
    pub segments_schedule: String,
    /// KOWNIP_SEGMENTS_NEW_ANYTIME=false makes seasons with new episodes wait
    /// for the quiet hours too (by default they are read right away).
    pub segments_new_off: bool,
    /// KOWNIP_SEGMENTS_INTRODB=false stops the daily IntroDB export import
    /// (on by default when the config is loaded from the environment).
    pub segments_introdb: bool,
    /// KOWNIP_SEGMENTS_THEINTRODB=true asks TheIntroDB about each episode and movie.
    pub segments_theintrodb: bool,
    /// KOWNIP_SEGMENTS_ANISKIP=true asks AniSkip about anime episodes.
    pub segments_aniskip: bool,
    /// KOWNIP_SEGMENTS_TRUST_COMMUNITY=false reads every season. By default
    /// (on when loaded from the environment) episodes whose community times
    /// pass the file check are read only as a per-season sample that checks
    /// the community intros; such a movie is not read.
    pub segments_trust_community: bool,
    /// KOWNIP_SEGMENTS_CREDITS_MODEL: the credits model file; empty = none.
    pub segments_credits_model: String,
    /// Full-size still download mode.
    pub metadata_stills: String,
    /// Still storage limit in GB.
    pub metadata_stills_max_size: i64,
    /// Still retention since last view.
    pub metadata_stills_max_age: Duration,
    /// `keep` or `off`: rows for episodes the provider lists and no file backs.
    pub metadata_episodes_without_files: String,
    /// KOWNIP_JOBS_PRUNE_SCHEDULE: an interval or cron text. Empty means the default.
    pub jobs_prune_schedule: String,
    /// KOWNIP_SERVER_TIMEZONE: an IANA zone name. Empty means the host's zone.
    pub timezone: String,
    /// KOWNIP_METADATA_TMDB_API_KEY or KOWNIP_METADATA_TMDB_API_KEY_FILE; optional.
    pub tmdb_api_key: Secret,
    /// KOWNIP_METADATA_TMDB_BASE_URL, empty means the real API.
    pub tmdb_base_url: String,
    /// KOWNIP_METADATA_TVDB_API_KEY or KOWNIP_METADATA_TVDB_API_KEY_FILE, else `~/.config/moss-tvdb-key`;
    /// optional. With it, seasons and episodes come from TVDB's aired order.
    pub tvdb_api_key: Secret,
    /// KOWNIP_METADATA_TVDB_BASE_URL, empty means the real API.
    pub tvdb_base_url: String,
    /// Search is denied to non-admins when set.
    pub search_online_users_denied: bool,
    /// KOWNIP_SEARCH_ONLINE_PER_MINUTE.
    pub search_online_per_minute: i64,
    /// KOWNIP_SEARCH_ALIAS_LANGUAGES.
    pub search_alias_languages: String,
    /// KOWNIP_SEARCH_ALIAS_COUNTRIES.
    pub search_alias_countries: String,
    /// Users' requests are searched without an administrator's approval
    /// (KOWNIP_ACQUISITION_REQUIRE_APPROVAL=false).
    pub acquisition_approval_off: bool,
    /// KOWNIP_SEARCH_METADATA_MAX_AGE.
    pub title_metadata_max_age: Duration,
    /// KOWNIP_SEARCH_METADATA_MAX_SIZE in GB. 0 means no limit.
    pub title_metadata_max_size: i64,
    /// KOWNIP_PLAYBACK_LINK_TTL ("6h").
    pub playback_link_ttl: Duration,
    /// KOWNIP_ACCOUNTS_SESSION_IDLE ("30s").
    pub session_idle: Duration,
    /// KOWNIP_ACCOUNTS_SESSION_DROP ("5m").
    pub session_drop: Duration,
    /// KOWNIP_ACCOUNTS_SESSION_TTL ("720h").
    pub auth_session_ttl: Duration,
    /// KOWNIP_ACCOUNTS_SESSION_MAX_AGE ("2160h").
    pub auth_session_max_age: Duration,
    /// KOWNIP_ACCOUNTS_COOKIE_SECURE.
    pub cookie_secure: bool,
    /// KOWNIP_ACCOUNTS_SIGNIN_METHODS: which ways to sign in are on.
    pub signin_methods: SigninMethods,
    /// KOWNIP_SIGNIN_ARTWORK: what the sign-in page shows beside the form.
    pub signin_artwork: SigninArtwork,
    /// KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_LANGUAGE.
    pub subtitle_default_language: String,
    /// KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_MODE.
    pub subtitle_default_mode: String,
    /// KOWNIP_PLAYBACK_AUDIO_DEFAULT_LANGUAGE.
    pub audio_default_language: String,
    /// KOWNIP_PLAYBACK_AUDIO_USE_DEFAULT_TRACK (default true).
    pub audio_use_default_track: bool,
    /// KOWNIP_PLAYBACK_RESUME_MIN_PERCENT (default 0).
    pub resume_min_percent: i64,
    /// KOWNIP_PLAYBACK_RESUME_MAX_PERCENT (default 90).
    pub resume_max_percent: i64,
    /// KOWNIP_SERVER_NAME, writable; empty for none.
    pub server_name: String,
    /// KOWNIP_SERVER_PUBLIC_URL, writable, read at start; empty for none.
    pub public_url: String,
    /// KOWNIP_SERVER_TRUSTED_PROXIES, writable: the reverse proxies whose
    /// `X-Forwarded-For` is read, in canonical text.
    pub trusted_proxies: String,
    /// KOWNIP_SERVER_TLS, writable, read at start: serve HTTPS too.
    pub tls: bool,
    /// KOWNIP_SERVER_TLS_PORT, writable, read at start.
    pub tls_port: u16,
    /// KOWNIP_SERVER_TLS_CERT, writable, read at start: the PEM file.
    pub tls_cert: String,
    /// KOWNIP_SERVER_TLS_KEY, writable, read at start: the PEM file.
    pub tls_key: String,
    /// KOWNIP_SERVER_TLS_REDIRECT, writable, read at start: the plain port
    /// sends its clients to HTTPS.
    pub tls_redirect: bool,
    /// KOWNIP_METRICS_TOKEN or KOWNIP_METRICS_TOKEN_FILE, writable: the bearer
    /// token a scraper on another computer sends to read `/metrics`. Empty
    /// means none.
    pub metrics_token: Secret,
    /// KOWNIP_LIBRARIES_DEFAULT_SCAN_SCHEDULE, writable, default manual.
    pub library_scan_schedule: String,
    /// KOWNIP_MEDIA_DIR, writable; where the admin folder browser opens.
    /// Empty for none.
    pub media_dir: String,
    /// KOWNIP_METADATA_LANGUAGE (BCP 47), default en-US.
    pub metadata_language: String,
    /// KOWNIP_METADATA_COUNTRY, default US.
    pub metadata_country: String,
    /// KOWNIP_METADATA_PROVIDER, writable: tmdb, tvdb or hybrid; default tmdb.
    pub metadata_provider: String,
    /// KOWNIP_EXPORT_STRM_ENABLED, writable: the `.strm` export runs.
    pub export_strm_enabled: bool,
    /// KOWNIP_EXPORT_STRM_DIR, writable: the folder the `.strm` export
    /// writes. Empty for none.
    pub export_strm_dir: String,
    /// KOWNIP_EXPORT_STRM_KEY, writable: the id of the access key whose URLs
    /// the `.strm` files hold. Empty for none.
    pub export_strm_key: String,
    /// KOWNIP_EXPORT_STRM_BASE_URL, writable: the URL the `.strm` files
    /// start with. Empty for the public URL.
    pub export_strm_base_url: String,
    /// KOWNIP_EXPORT_STRM_FILES, writable: `on_demand` or `all`.
    pub export_strm_files: String,
    /// KOWNIP_EXPORT_WEBDAV_ENABLED, writable: `/dav/` serves the export
    /// tree over WebDAV.
    pub export_webdav_enabled: bool,
    /// KOWNIP_EXPORT_NFS_ENABLED, writable: the NFSv3 export listens on
    /// `127.0.0.1`.
    pub export_nfs_enabled: bool,
    /// KOWNIP_EXPORT_NFS_PORT, writable: the NFS export's port.
    pub export_nfs_port: u16,
    /// KOWNIP_EXPORT_MOUNT_KEY, writable: the id of the access key whose
    /// user's libraries the NFS export and the library mount show. Empty for none.
    pub export_mount_key: String,
    /// KOWNIP_EXPORT_MOUNT_PATH, writable: the folder moss mounts the NFS
    /// export at (canonical). Empty for no mount.
    pub export_mount_path: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            http_addr: String::new(),
            data_dir: String::new(),
            settings_file: String::new(),
            web_dir: String::new(),
            db_driver: String::new(),
            db_dsn: String::new(),
            log_level: String::new(),
            log_dir: String::new(),
            logs_stderr: false,
            logs_max_size_mb: 0,
            logs_max_age_low: Duration::ZERO,
            logs_max_age_normal: Duration::ZERO,
            logs_max_age_high: Duration::ZERO,
            logs_debug_until: String::new(),
            segment_duration_ms: 0,
            ffmpeg_path: String::new(),
            ffmpeg_explicit: false,
            transcode_work_dir: String::new(),
            transcode_cache_bytes: 0,
            media_cache_bytes: DEFAULT_MEDIA_CACHE_BYTES,
            transcode_max_concurrent: 0,
            hw_accel: String::new(),
            hw_accel_device: String::new(),
            hw_accel_decode: String::new(),
            hw_accel_max_sessions: 0,
            hw_accel_prefer: String::new(),
            transcode_max_streams: 0,
            task_workers: 0,
            task_disk_slots: 0,
            task_cpu_slots: 0,
            task_tmdb_slots: 0,
            job_keep: 0,
            job_max_age: Duration::ZERO,
            job_log_max_age: Duration::ZERO,
            tmdb_rate: 0,
            tmdb_burst: 0,
            tmdb_task_share: 0,
            task_age_after: Duration::ZERO,
            metadata_changes_schedule: String::new(),
            metadata_sweep_schedule: String::new(),
            segments_detect_off: false,
            segments_quiet_hours: String::new(),
            segments_schedule: String::new(),
            segments_new_off: false,
            segments_introdb: false,
            segments_theintrodb: false,
            segments_aniskip: false,
            segments_trust_community: false,
            segments_credits_model: String::new(),
            metadata_stills: "all".into(),
            metadata_stills_max_size: 0,
            metadata_stills_max_age: Duration::ZERO,
            metadata_episodes_without_files: "keep".into(),
            jobs_prune_schedule: String::new(),
            timezone: String::new(),
            tmdb_api_key: Secret::default(),
            tmdb_base_url: String::new(),
            tvdb_api_key: Secret::default(),
            tvdb_base_url: String::new(),
            search_online_users_denied: false,
            search_online_per_minute: 0,
            search_alias_languages: String::new(),
            search_alias_countries: String::new(),
            acquisition_approval_off: false,
            title_metadata_max_age: Duration::ZERO,
            title_metadata_max_size: 0,
            playback_link_ttl: Duration::ZERO,
            session_idle: Duration::ZERO,
            session_drop: Duration::ZERO,
            auth_session_ttl: Duration::ZERO,
            auth_session_max_age: Duration::ZERO,
            cookie_secure: false,
            signin_methods: SigninMethods::Both,
            signin_artwork: SigninArtwork::Forest,
            subtitle_default_language: String::new(),
            subtitle_default_mode: String::new(),
            audio_default_language: String::new(),
            audio_use_default_track: false,
            resume_min_percent: 0,
            resume_max_percent: 0,
            server_name: String::new(),
            public_url: String::new(),
            trusted_proxies: String::new(),
            tls: false,
            tls_port: crate::platform::tls::DEFAULT_PORT,
            tls_cert: String::new(),
            tls_key: String::new(),
            tls_redirect: false,
            metrics_token: Secret::default(),
            library_scan_schedule: String::new(),
            media_dir: String::new(),
            metadata_language: String::new(),
            metadata_country: String::new(),
            metadata_provider: String::new(),
            export_strm_enabled: false,
            export_strm_dir: String::new(),
            export_strm_key: String::new(),
            export_strm_base_url: String::new(),
            export_strm_files: String::new(),
            export_webdav_enabled: false,
            export_nfs_enabled: false,
            export_nfs_port: nfs::DEFAULT_PORT,
            export_mount_key: String::new(),
            export_mount_path: String::new(),
        }
    }
}

/// Reads the process environment and applies defaults. Call [`Config::validate`]
/// on the result.
pub fn load() -> Result<Config, Error> {
    load_with(&SystemEnv)
}

impl Config {
    /// Fills the settings file path from the data directory when no
    /// `KOWNIP_SERVER_CONFIG` was given.
    pub fn default_settings_file(&mut self) {
        if self.settings_file.is_empty() {
            self.settings_file = Path::new(&self.data_dir)
                .join("settings.toml")
                .to_string_lossy()
                .into_owned();
        }
    }
}

/// Reads the environment through `env` and applies defaults.
pub fn load_with(env: &dyn Env) -> Result<Config, Error> {
    let mut cfg = Config {
        http_addr: env_str(env, "KOWNIP_SERVER_HTTP_ADDR", "127.0.0.1:8080"),
        data_dir: env_str(env, "KOWNIP_SERVER_DATA_DIR", "data"),
        settings_file: env_str(env, "KOWNIP_SERVER_CONFIG", ""),
        web_dir: env_str(env, "KOWNIP_SERVER_WEB_DIR", ""),
        db_driver: env_str(env, "KOWNIP_SERVER_DB_DRIVER", "sqlite"),
        db_dsn: env_str(env, "KOWNIP_SERVER_DB_DSN", ""),
        log_level: env_str(env, "KOWNIP_SERVER_LOG_LEVEL", "info").to_lowercase(),
        ffmpeg_path: default_ffmpeg(env),
        ffmpeg_explicit: env
            .var("KOWNIP_TRANSCODE_FFMPEG_PATH")
            .is_some_and(|v| !v.is_empty()),
        tmdb_base_url: env_str(env, "KOWNIP_METADATA_TMDB_BASE_URL", ""),
        tvdb_base_url: env_str(env, "KOWNIP_METADATA_TVDB_BASE_URL", ""),
        search_alias_languages: env_str(env, "KOWNIP_SEARCH_ALIAS_LANGUAGES", "en"),
        search_alias_countries: env_str(env, "KOWNIP_SEARCH_ALIAS_COUNTRIES", "US"),
        subtitle_default_language: env_str(
            env,
            "KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_LANGUAGE",
            "none",
        ),
        subtitle_default_mode: env_str(env, "KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_MODE", "off"),
        audio_default_language: env_str(env, "KOWNIP_PLAYBACK_AUDIO_DEFAULT_LANGUAGE", "none"),
        audio_use_default_track: true,
        resume_max_percent: 90,
        server_name: env_str(env, "KOWNIP_SERVER_NAME", ""),
        public_url: env_str(env, "KOWNIP_SERVER_PUBLIC_URL", "")
            .trim()
            .to_string(),
        trusted_proxies: env_str(
            env,
            "KOWNIP_SERVER_TRUSTED_PROXIES",
            crate::platform::http::client_addr::DEFAULT_TRUSTED_PROXIES,
        ),
        library_scan_schedule: env_str(env, "KOWNIP_LIBRARIES_DEFAULT_SCAN_SCHEDULE", "manual"),
        media_dir: env_str(env, "KOWNIP_MEDIA_DIR", "").trim().to_string(),
        metadata_changes_schedule: env_str(env, "KOWNIP_METADATA_CHANGES_SCHEDULE", ""),
        metadata_sweep_schedule: env_str(env, "KOWNIP_METADATA_SWEEP_SCHEDULE", ""),
        segments_quiet_hours: env_str(env, "KOWNIP_SEGMENTS_QUIET_HOURS", "")
            .trim()
            .to_string(),
        segments_schedule: env_str(env, "KOWNIP_SEGMENTS_SCHEDULE", "")
            .trim()
            .to_string(),
        jobs_prune_schedule: env_str(env, "KOWNIP_JOBS_PRUNE_SCHEDULE", ""),
        timezone: env_str(env, "KOWNIP_SERVER_TIMEZONE", ""),
        metadata_language: env_str(env, "KOWNIP_METADATA_LANGUAGE", "en-US"),
        metadata_country: env_str(env, "KOWNIP_METADATA_COUNTRY", "US"),
        metadata_provider: env_str(env, "KOWNIP_METADATA_PROVIDER", "tmdb"),
        export_strm_files: "on_demand".to_string(),
        ..Config::default()
    };

    for key in [
        "KOWNIP_METADATA_STILLS",
        "KOWNIP_METADATA_STILLS_MAX_SIZE",
        "KOWNIP_METADATA_STILLS_MAX_AGE",
        "KOWNIP_METADATA_EPISODES_WITHOUT_FILES",
        "KOWNIP_SEARCH_METADATA_MAX_SIZE",
        "KOWNIP_EXPORT_STRM_ENABLED",
        "KOWNIP_EXPORT_STRM_DIR",
        "KOWNIP_EXPORT_STRM_KEY",
        "KOWNIP_EXPORT_STRM_BASE_URL",
        "KOWNIP_EXPORT_STRM_FILES",
        "KOWNIP_EXPORT_WEBDAV_ENABLED",
        "KOWNIP_EXPORT_NFS_ENABLED",
        "KOWNIP_EXPORT_NFS_PORT",
        "KOWNIP_EXPORT_MOUNT_KEY",
        "KOWNIP_EXPORT_MOUNT_PATH",
        "KOWNIP_SERVER_TLS",
        "KOWNIP_SERVER_TLS_PORT",
        "KOWNIP_SERVER_TLS_CERT",
        "KOWNIP_SERVER_TLS_KEY",
        "KOWNIP_SERVER_TLS_REDIRECT",
        "KOWNIP_PLAYBACK_MEDIA_CACHE_BYTES",
    ] {
        if let Some(raw) = non_empty(env, key) {
            let value = lookup_setting(key)
                .expect("registered")
                .parse(&raw)
                .map_err(|e| Error::msg(format!("config: {e}")))?;
            settings::apply_value(&mut cfg, key, &value);
        }
    }
    cfg.tmdb_api_key = tmdb_secret(env)?;
    cfg.tvdb_api_key = tvdb_secret(env)?;
    cfg.metrics_token = secret_env(env, "KOWNIP_METRICS_TOKEN")?;

    if cfg.db_dsn.is_empty() && cfg.db_driver == "sqlite" {
        cfg.db_dsn = Path::new(&cfg.data_dir)
            .join("moss.db")
            .to_string_lossy()
            .into_owned();
    }

    cfg.playback_link_ttl = DEFAULT_PLAYBACK_LINK_TTL;
    if let Some(raw) = non_empty(env, "KOWNIP_PLAYBACK_LINK_TTL") {
        cfg.playback_link_ttl = parse_duration_env(&raw, "KOWNIP_PLAYBACK_LINK_TTL")?;
    }
    cfg.session_idle = DEFAULT_SESSION_IDLE;
    if let Some(raw) = non_empty(env, "KOWNIP_ACCOUNTS_SESSION_IDLE") {
        cfg.session_idle = parse_duration_env(&raw, "KOWNIP_ACCOUNTS_SESSION_IDLE")?;
    }
    cfg.session_drop = DEFAULT_SESSION_DROP;
    if let Some(raw) = non_empty(env, "KOWNIP_ACCOUNTS_SESSION_DROP") {
        cfg.session_drop = parse_duration_env(&raw, "KOWNIP_ACCOUNTS_SESSION_DROP")?;
    }
    cfg.auth_session_ttl = DEFAULT_AUTH_SESSION_TTL;
    if let Some(raw) = non_empty(env, "KOWNIP_ACCOUNTS_SESSION_TTL") {
        cfg.auth_session_ttl = parse_duration_env(&raw, "KOWNIP_ACCOUNTS_SESSION_TTL")?;
    }
    cfg.auth_session_max_age = DEFAULT_AUTH_SESSION_MAX_AGE;
    if let Some(raw) = non_empty(env, "KOWNIP_ACCOUNTS_SESSION_MAX_AGE") {
        cfg.auth_session_max_age = parse_duration_env(&raw, "KOWNIP_ACCOUNTS_SESSION_MAX_AGE")?;
    }
    if let Some(raw) = non_empty(env, "KOWNIP_ACCOUNTS_COOKIE_SECURE") {
        cfg.cookie_secure = parse_bool(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_ACCOUNTS_COOKIE_SECURE {raw:?}: invalid syntax"
            ))
        })?;
    }
    if let Some(raw) = non_empty(env, "KOWNIP_ACCOUNTS_SIGNIN_METHODS") {
        cfg.signin_methods = SigninMethods::parse(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_ACCOUNTS_SIGNIN_METHODS {raw:?}: want both, password or passkey"
            ))
        })?;
    }
    if let Some(raw) = non_empty(env, "KOWNIP_SIGNIN_ARTWORK") {
        cfg.signin_artwork = SigninArtwork::parse(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_SIGNIN_ARTWORK {raw:?}: want forest or posters"
            ))
        })?;
    }
    if let Some(raw) = non_empty(env, "KOWNIP_TRANSCODE_SEGMENT_DURATION_MS") {
        cfg.segment_duration_ms = parse_u64_digits(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_TRANSCODE_SEGMENT_DURATION_MS {raw:?}: invalid syntax"
            ))
        })?;
    }
    load_logs(env, &mut cfg)?;
    cfg.transcode_work_dir = Path::new(&cfg.data_dir)
        .join("transcode")
        .to_string_lossy()
        .into_owned();
    if let Some(raw) = non_empty(env, "KOWNIP_TRANSCODE_WORK_DIR") {
        cfg.transcode_work_dir = raw;
    }
    if let Some(raw) = non_empty(env, "KOWNIP_TRANSCODE_CACHE_BYTES") {
        cfg.transcode_cache_bytes = parse_i64(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_TRANSCODE_CACHE_BYTES {raw:?}: invalid syntax"
            ))
        })?;
    }
    if let Some(raw) = non_empty(env, "KOWNIP_TRANSCODE_MAX_CONCURRENT") {
        cfg.transcode_max_concurrent = parse_i64(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_TRANSCODE_MAX_CONCURRENT {raw:?}: invalid syntax"
            ))
        })?;
    }
    cfg.hw_accel = env_str(env, "KOWNIP_TRANSCODE_HWACCEL", "");
    cfg.hw_accel_device = env_str(env, "KOWNIP_TRANSCODE_HWACCEL_DEVICE", "");
    cfg.hw_accel_decode = env_str(env, "KOWNIP_TRANSCODE_HWACCEL_DECODE", "off");
    cfg.hw_accel_prefer = env_str(env, "KOWNIP_TRANSCODE_HWACCEL_PREFER", "efficiency");
    if let Some(raw) = non_empty(env, "KOWNIP_TRANSCODE_HWACCEL_MAX_SESSIONS") {
        cfg.hw_accel_max_sessions = parse_i64(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_TRANSCODE_HWACCEL_MAX_SESSIONS {raw:?}: invalid syntax"
            ))
        })?;
    }
    if let Some(raw) = non_empty(env, "KOWNIP_TRANSCODE_MAX_STREAMS") {
        cfg.transcode_max_streams = parse_i64(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_TRANSCODE_MAX_STREAMS {raw:?}: invalid syntax"
            ))
        })?;
    }
    cfg.task_age_after = DEFAULT_TASK_AGE_AFTER;
    if let Some(raw) = non_empty(env, "KOWNIP_JOBS_AGE_AFTER") {
        let d = Duration::parse(&raw).unwrap_or_default();
        if d.nanos() <= 0 {
            return Err(Error::msg(format!(
                "config: KOWNIP_JOBS_AGE_AFTER {raw:?}: must be a positive duration such as 6h"
            )));
        }
        cfg.task_age_after = d;
    }
    for (key, dst) in [
        ("KOWNIP_JOBS_MAX_AGE", &mut cfg.job_max_age),
        ("KOWNIP_JOBS_LOG_MAX_AGE", &mut cfg.job_log_max_age),
    ] {
        if let Some(raw) = non_empty(env, key) {
            let d = Duration::parse(&raw).unwrap_or_default();
            if d.nanos() <= 0 {
                return Err(Error::msg(format!(
                    "config: {key} {raw:?}: must be a positive duration such as 720h"
                )));
            }
            *dst = d;
        }
    }
    cfg.search_online_per_minute = 10;
    cfg.title_metadata_max_age = DEFAULT_TITLE_METADATA_MAX_AGE;
    if let Some(raw) = non_empty(env, "KOWNIP_SEARCH_METADATA_MAX_AGE") {
        let d = Duration::parse(&raw).unwrap_or_default();
        if d.nanos() <= 0 {
            return Err(Error::msg(format!(
                "config: KOWNIP_SEARCH_METADATA_MAX_AGE {raw:?}: must be a positive duration such as 3600h"
            )));
        }
        cfg.title_metadata_max_age = d;
    }
    if let Some(raw) = non_empty(env, "KOWNIP_SEARCH_ONLINE_FOR_USERS") {
        let b = parse_bool(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_SEARCH_ONLINE_FOR_USERS {raw:?}: invalid syntax"
            ))
        })?;
        cfg.search_online_users_denied = !b;
    }
    if let Some(raw) = non_empty(env, "KOWNIP_SEGMENTS_DETECT") {
        let b = parse_bool(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_SEGMENTS_DETECT {raw:?}: invalid syntax"
            ))
        })?;
        cfg.segments_detect_off = !b;
    }
    if let Some(raw) = non_empty(env, "KOWNIP_SEGMENTS_NEW_ANYTIME") {
        let b = parse_bool(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_SEGMENTS_NEW_ANYTIME {raw:?}: invalid syntax"
            ))
        })?;
        cfg.segments_new_off = !b;
    }
    // Off unless set to true: community data is opt-in (night question 6). A
    // value an admin saved still wins; only an install that never chose changes.
    cfg.segments_introdb = match non_empty(env, "KOWNIP_SEGMENTS_INTRODB") {
        Some(raw) => parse_bool(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_SEGMENTS_INTRODB {raw:?}: invalid syntax"
            ))
        })?,
        None => false,
    };
    if let Some(raw) = non_empty(env, "KOWNIP_SEGMENTS_THEINTRODB") {
        cfg.segments_theintrodb = parse_bool(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_SEGMENTS_THEINTRODB {raw:?}: invalid syntax"
            ))
        })?;
    }
    if let Some(raw) = non_empty(env, "KOWNIP_SEGMENTS_ANISKIP") {
        cfg.segments_aniskip = parse_bool(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_SEGMENTS_ANISKIP {raw:?}: invalid syntax"
            ))
        })?;
    }
    // Off unless set to true: community data is opt-in (night question 6). A
    // value an admin saved still wins; only an install that never chose changes.
    cfg.segments_trust_community = match non_empty(env, "KOWNIP_SEGMENTS_TRUST_COMMUNITY") {
        Some(raw) => parse_bool(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_SEGMENTS_TRUST_COMMUNITY {raw:?}: invalid syntax"
            ))
        })?,
        None => false,
    };
    if let Some(raw) = non_empty(env, "KOWNIP_SEGMENTS_CREDITS_MODEL") {
        cfg.segments_credits_model = raw;
    }
    crate::segments::governor::QuietHours::parse(&cfg.segments_quiet_hours)
        .map_err(|e| Error::msg(format!("config: KOWNIP_SEGMENTS_QUIET_HOURS: {e}")))?;
    if !cfg.segments_schedule.is_empty() {
        crate::schedule::Schedule::parse(&cfg.segments_schedule, false)
            .map_err(|e| Error::msg(format!("config: KOWNIP_SEGMENTS_SCHEDULE: {e}")))?;
    }
    if let Some(raw) = non_empty(env, "KOWNIP_ACQUISITION_REQUIRE_APPROVAL") {
        let b = parse_bool(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_ACQUISITION_REQUIRE_APPROVAL {raw:?}: invalid syntax"
            ))
        })?;
        cfg.acquisition_approval_off = !b;
    }
    if let Some(raw) = non_empty(env, "KOWNIP_SEARCH_ONLINE_PER_MINUTE") {
        match parse_i64(&raw) {
            Some(n) if n >= 0 => cfg.search_online_per_minute = n,
            _ => {
                return Err(Error::msg(format!(
                "config: KOWNIP_SEARCH_ONLINE_PER_MINUTE {raw:?}: must be a whole number, 0 or more"
            )))
            }
        }
    }
    for (key, dst) in [
        ("KOWNIP_JOBS_WORKERS", &mut cfg.task_workers),
        ("KOWNIP_JOBS_DISK_SLOTS", &mut cfg.task_disk_slots),
        ("KOWNIP_JOBS_CPU_SLOTS", &mut cfg.task_cpu_slots),
        ("KOWNIP_JOBS_TMDB_SLOTS", &mut cfg.task_tmdb_slots),
        ("KOWNIP_JOBS_KEEP", &mut cfg.job_keep),
        ("KOWNIP_METADATA_TMDB_RATE", &mut cfg.tmdb_rate),
        ("KOWNIP_METADATA_TMDB_BURST", &mut cfg.tmdb_burst),
        ("KOWNIP_METADATA_TMDB_TASK_SHARE", &mut cfg.tmdb_task_share),
    ] {
        if let Some(raw) = non_empty(env, key) {
            *dst = parse_i64(&raw)
                .ok_or_else(|| Error::msg(format!("config: {key} {raw:?}: invalid syntax")))?;
        }
    }
    if let Some(raw) = non_empty(env, "KOWNIP_PLAYBACK_AUDIO_USE_DEFAULT_TRACK") {
        cfg.audio_use_default_track = parse_bool(&raw).ok_or_else(|| {
            Error::msg(format!(
                "config: KOWNIP_PLAYBACK_AUDIO_USE_DEFAULT_TRACK {raw:?}: invalid syntax"
            ))
        })?;
    }
    load_checked_settings(env, &mut cfg)?;
    Ok(cfg)
}

/// Reads the log settings from the environment, with the registry's rules.
fn load_logs(env: &dyn Env, cfg: &mut Config) -> Result<(), Error> {
    cfg.log_dir = default_log_dir(&cfg.data_dir);
    if let Some(raw) = non_empty(env, "KOWNIP_SERVER_LOG_DIR") {
        cfg.log_dir = raw;
    }
    cfg.logs_stderr = true;
    cfg.logs_max_size_mb = DEFAULT_LOGS_MAX_SIZE_MB;
    cfg.logs_max_age_low = DEFAULT_LOGS_MAX_AGE_LOW;
    cfg.logs_max_age_normal = DEFAULT_LOGS_MAX_AGE_NORMAL;
    cfg.logs_max_age_high = DEFAULT_LOGS_MAX_AGE_HIGH;
    for key in [
        "KOWNIP_LOGS_STDERR",
        "KOWNIP_LOGS_MAX_SIZE_MB",
        "KOWNIP_LOGS_MAX_AGE_LOW",
        "KOWNIP_LOGS_MAX_AGE_NORMAL",
        "KOWNIP_LOGS_MAX_AGE_HIGH",
        LOGS_DEBUG_UNTIL,
    ] {
        let Some(raw) = non_empty(env, key) else {
            continue;
        };
        // Cannot fail: every key in the loop is registered.
        let s = lookup_setting(key).expect("setting is registered");
        let v = s
            .parse(&raw)
            .map_err(|e| Error::msg(format!("config: {e}")))?;
        settings::apply_value(cfg, key, &v);
    }
    Ok(())
}

/// Reads the playback percentages and the enum settings from the environment,
/// rejecting values the settings registry would refuse.
fn load_checked_settings(env: &dyn Env, cfg: &mut Config) -> Result<(), Error> {
    for key in [
        "KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_MODE",
        "KOWNIP_LIBRARIES_DEFAULT_SCAN_SCHEDULE",
        "KOWNIP_METADATA_CHANGES_SCHEDULE",
        "KOWNIP_METADATA_SWEEP_SCHEDULE",
        "KOWNIP_JOBS_PRUNE_SCHEDULE",
        "KOWNIP_SERVER_TIMEZONE",
    ] {
        let Some(raw) = non_empty(env, key) else {
            continue;
        };
        // Cannot fail: the key is one of the two literals in the loop above,
        // and the registry's tests pin every registered key.
        let s = lookup_setting(key).expect("setting is registered");
        s.parse(&raw)
            .map_err(|e| Error::msg(format!("config: {e}")))?;
    }
    for key in [
        "KOWNIP_PLAYBACK_RESUME_MIN_PERCENT",
        "KOWNIP_PLAYBACK_RESUME_MAX_PERCENT",
    ] {
        let Some(raw) = non_empty(env, key) else {
            continue;
        };
        // Cannot fail: the key is one of the two literals in the loop above.
        let s = lookup_setting(key).expect("setting is registered");
        let v = s
            .parse(&raw)
            .map_err(|e| Error::msg(format!("config: {e}")))?;
        if key == "KOWNIP_PLAYBACK_RESUME_MIN_PERCENT" {
            cfg.resume_min_percent = v.integer();
        } else {
            cfg.resume_max_percent = v.integer();
        }
    }
    Ok(())
}

impl Config {
    /// The checked public URL; None when unset or invalid (validate reports invalid).
    pub fn public_url(&self) -> Option<publicurl::PublicUrl> {
        if self.public_url.is_empty() {
            None
        } else {
            publicurl::PublicUrl::parse(&self.public_url).ok()
        }
    }

    /// Reports every invalid setting in one error.
    pub fn validate(&self) -> Result<(), Error> {
        let mut errs: Vec<Error> = Vec::new();

        if self.playback_link_ttl.nanos() < 0 {
            errs.push(Error::msg(
                "config: KOWNIP_PLAYBACK_LINK_TTL must not be negative",
            ));
        }
        if self.session_idle.nanos() < 0 {
            errs.push(Error::msg(
                "config: KOWNIP_ACCOUNTS_SESSION_IDLE must not be negative",
            ));
        }
        if self.session_drop.nanos() < 0 {
            errs.push(Error::msg(
                "config: KOWNIP_ACCOUNTS_SESSION_DROP must not be negative",
            ));
        }
        if self.session_idle.nanos() > 0
            && self.session_drop.nanos() > 0
            && self.session_drop < self.session_idle
        {
            errs.push(Error::msg(
                "config: KOWNIP_ACCOUNTS_SESSION_DROP must not be shorter than KOWNIP_ACCOUNTS_SESSION_IDLE",
            ));
        }
        if self.auth_session_ttl.nanos() < 0 {
            errs.push(Error::msg(
                "config: KOWNIP_ACCOUNTS_SESSION_TTL must not be negative",
            ));
        }
        if self.auth_session_max_age.nanos() < 0 {
            errs.push(Error::msg(
                "config: KOWNIP_ACCOUNTS_SESSION_MAX_AGE must not be negative",
            ));
        }
        if self.auth_session_ttl.nanos() > 0
            && self.auth_session_max_age.nanos() > 0
            && self.auth_session_max_age < self.auth_session_ttl
        {
            errs.push(Error::msg(
                "config: KOWNIP_ACCOUNTS_SESSION_MAX_AGE must not be shorter than KOWNIP_ACCOUNTS_SESSION_TTL",
            ));
        }
        if self.transcode_cache_bytes < 0 {
            errs.push(Error::msg(
                "config: KOWNIP_TRANSCODE_CACHE_BYTES must not be negative",
            ));
        }
        if self.hw_accel_max_sessions < 0 {
            errs.push(Error::msg(
                "config: KOWNIP_TRANSCODE_HWACCEL_MAX_SESSIONS must not be negative",
            ));
        }
        if self.transcode_max_concurrent < 0 {
            errs.push(Error::msg(
                "config: KOWNIP_TRANSCODE_MAX_CONCURRENT must not be negative",
            ));
        }
        if self.transcode_max_streams < 0 {
            errs.push(Error::msg(
                "config: KOWNIP_TRANSCODE_MAX_STREAMS must not be negative",
            ));
        }

        for (key, value) in [
            ("KOWNIP_JOBS_WORKERS", self.task_workers),
            ("KOWNIP_JOBS_DISK_SLOTS", self.task_disk_slots),
            ("KOWNIP_JOBS_CPU_SLOTS", self.task_cpu_slots),
            ("KOWNIP_JOBS_TMDB_SLOTS", self.task_tmdb_slots),
            ("KOWNIP_JOBS_KEEP", self.job_keep),
            ("KOWNIP_METADATA_TMDB_RATE", self.tmdb_rate),
            ("KOWNIP_METADATA_TMDB_BURST", self.tmdb_burst),
            ("KOWNIP_METADATA_TMDB_TASK_SHARE", self.tmdb_task_share),
        ] {
            if value < 0 {
                errs.push(Error::msg(format!("config: {key} must not be negative")));
            }
        }

        if self.tmdb_task_share > 100 {
            errs.push(Error::msg(
                "config: KOWNIP_METADATA_TMDB_TASK_SHARE must be at most 100",
            ));
        }
        if self.job_max_age.nanos() < 0 || self.job_log_max_age.nanos() < 0 {
            errs.push(Error::msg(
                "config: KOWNIP_JOBS_MAX_AGE and KOWNIP_JOBS_LOG_MAX_AGE must not be negative",
            ));
        }

        if self.http_addr.is_empty() {
            errs.push(Error::msg("config: KOWNIP_SERVER_HTTP_ADDR is required"));
        } else if let Err(e) = split_host_port(&self.http_addr) {
            errs.push(Error::msg(format!(
                "config: KOWNIP_SERVER_HTTP_ADDR {:?} must be host:port: {e}",
                self.http_addr
            )));
        }

        if self.data_dir.is_empty() {
            errs.push(Error::msg("config: KOWNIP_SERVER_DATA_DIR is required"));
        }
        if !self.public_url.is_empty() {
            if let Err(e) = publicurl::PublicUrl::parse(&self.public_url) {
                errs.push(Error::msg(format!(
                    "config: KOWNIP_SERVER_PUBLIC_URL {:?} {e}",
                    self.public_url
                )));
            }
        }
        if let Err(e) = crate::platform::http::client_addr::parse_list(&self.trusted_proxies) {
            errs.push(Error::msg(format!(
                "config: KOWNIP_SERVER_TRUSTED_PROXIES: {e}"
            )));
        }
        if !self.web_dir.is_empty() {
            if let Err(e) = check_web_dir(&self.web_dir) {
                errs.push(e);
            }
        }

        match self.db_driver.as_str() {
            "sqlite" | "postgres" => {}
            other => errs.push(Error::msg(format!(
                "config: KOWNIP_SERVER_DB_DRIVER {other:?} must be sqlite or postgres"
            ))),
        }
        if self.db_dsn.is_empty() {
            errs.push(Error::msg(format!(
                "config: KOWNIP_SERVER_DB_DSN is required for {}",
                self.db_driver
            )));
        }

        match self.log_level.as_str() {
            "debug" | "info" | "warn" | "error" => {}
            other => errs.push(Error::msg(format!(
                "config: KOWNIP_SERVER_LOG_LEVEL {other:?} must be debug, info, warn or error"
            ))),
        }

        Error::join(errs).map_or(Ok(()), Err)
    }

    /// When the metadata provider is checked for changes: the setting, or
    /// every 24 hours when it is empty or unreadable.
    pub fn changes_schedule(&self) -> crate::schedule::Schedule {
        crate::schedule::Schedule::parse(&self.metadata_changes_schedule, false).unwrap_or_else(
            |_| {
                crate::schedule::Schedule::parse(DEFAULT_METADATA_CHANGES_SCHEDULE, false)
                    .expect("the default schedule is valid")
            },
        )
    }

    /// When libraries are planned for intro and credits detection: the
    /// setting, or every 6 hours.
    /// The community sources that are on.
    pub fn segments_sources(&self) -> crate::segments::community::Sources {
        crate::segments::community::Sources {
            introdb: self.segments_introdb,
            theintrodb: self.segments_theintrodb,
            aniskip: self.segments_aniskip,
        }
    }

    pub fn segments_schedule(&self) -> crate::schedule::Schedule {
        crate::schedule::Schedule::parse(&self.segments_schedule, false).unwrap_or_else(|_| {
            crate::schedule::Schedule::parse(crate::segments::tasks::DEFAULT_SCHEDULE, false)
                .expect("the default schedule is valid")
        })
    }

    /// When stored title data is swept: the setting, or every 24 hours when it
    /// is empty or unreadable.
    pub fn sweep_schedule(&self) -> crate::schedule::Schedule {
        crate::schedule::Schedule::parse(&self.metadata_sweep_schedule, false).unwrap_or_else(
            |_| {
                crate::schedule::Schedule::parse(DEFAULT_METADATA_SWEEP_SCHEDULE, false)
                    .expect("the default schedule is valid")
            },
        )
    }

    /// When finished jobs are pruned: the setting, or every hour when it is
    /// empty or unreadable.
    pub fn prune_schedule(&self) -> crate::schedule::Schedule {
        crate::schedule::Schedule::parse(&self.jobs_prune_schedule, false).unwrap_or_else(|_| {
            crate::schedule::Schedule::parse(DEFAULT_JOBS_PRUNE_SCHEDULE, false)
                .expect("the default schedule is valid")
        })
    }

    /// The server time zone: the setting, or the host's.
    pub fn server_zone(&self) -> chrono_tz::Tz {
        crate::schedule::zone_or_host(&self.timezone)
    }

    /// The job history rules with the defaults applied. The log age never
    /// exceeds the job age: a log outlives its job only until the job is
    /// pruned, and the shorter bound wins.
    pub fn job_retention(&self) -> (i64, Duration, Duration) {
        let mut keep = self.job_keep;
        let mut max_age = self.job_max_age;
        let mut log_max_age = self.job_log_max_age;
        if keep <= 0 {
            keep = DEFAULT_JOB_KEEP;
        }
        if max_age.nanos() <= 0 {
            max_age = DEFAULT_JOB_MAX_AGE;
        }
        if log_max_age.nanos() <= 0 {
            log_max_age = DEFAULT_JOB_LOG_MAX_AGE;
        }
        (keep, max_age, log_max_age.min(max_age))
    }

    /// The TMDB limiter settings with the defaults applied; the share is a
    /// fraction between 0 and 1.
    pub fn tmdb_limits(&self) -> (f64, i64, f64) {
        let mut rate = self.tmdb_rate;
        let mut burst = self.tmdb_burst;
        let mut share = self.tmdb_task_share;
        if rate <= 0 {
            rate = DEFAULT_TMDB_RATE;
        }
        if burst <= 0 {
            burst = DEFAULT_TMDB_BURST;
        }
        if share <= 0 {
            share = DEFAULT_TMDB_TASK_SHARE;
        }
        (rate as f64, burst, share as f64 / 100.0)
    }
}

impl fmt::Display for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Printing a Config must never print a secret; Secret's Display
        // handles that. `Debug` (derived) is the idiomatic equivalent of Go's
        // %+v.
        write!(f, "{self:?}")
    }
}

/// The TMDB key a build may ship, set at compile time with
/// `KOWNIP_BUNDLED_TMDB_KEY`. Empty in source: no key is committed. It is the
/// last resort, after a stored key, the environment and the local key file.
pub(crate) const BUNDLED_TMDB_KEY: Option<&str> = option_env!("KOWNIP_BUNDLED_TMDB_KEY");

/// The environment, the local key file, then the build's own key.
fn tmdb_secret(env: &dyn Env) -> Result<Secret, Error> {
    let found = tmdb_secret_local(env)?;
    if found.is_set() {
        return Ok(found);
    }
    Ok(Secret::new(
        BUNDLED_TMDB_KEY.map(str::trim).unwrap_or_default(),
    ))
}

/// Uses the local key file only when neither environment option is set.
fn tmdb_secret_local(env: &dyn Env) -> Result<Secret, Error> {
    if non_empty(env, "KOWNIP_METADATA_TMDB_API_KEY").is_some()
        || non_empty(env, "KOWNIP_METADATA_TMDB_API_KEY_FILE").is_some()
    {
        return secret_env(env, "KOWNIP_METADATA_TMDB_API_KEY");
    }
    let Some(home) = env.home_dir() else {
        return Ok(Secret::default());
    };
    if home.as_os_str().is_empty() {
        return Ok(Secret::default());
    }
    let path = home.join(".config").join("moss-tmdb-key");
    let data = match std::fs::read_to_string(&path) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Secret::default()),
        Err(e) => return Err(Error::msg(format!("config: TMDB key file: {e}"))),
    };
    let content = data.trim();
    if content.is_empty() {
        return Err(Error::msg(format!(
            "config: TMDB key file {:?} is empty",
            path.display().to_string()
        )));
    }
    Ok(Secret::new(content))
}

/// As [`tmdb_secret`], for the TVDB key; the local file is `~/.config/moss-tvdb-key`.
fn tvdb_secret(env: &dyn Env) -> Result<Secret, Error> {
    if non_empty(env, "KOWNIP_METADATA_TVDB_API_KEY").is_some()
        || non_empty(env, "KOWNIP_METADATA_TVDB_API_KEY_FILE").is_some()
    {
        return secret_env(env, "KOWNIP_METADATA_TVDB_API_KEY");
    }
    let Some(home) = env.home_dir().filter(|h| !h.as_os_str().is_empty()) else {
        return Ok(Secret::default());
    };
    let path = home.join(".config").join("moss-tvdb-key");
    let data = match std::fs::read_to_string(&path) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Secret::default()),
        Err(e) => return Err(Error::msg(format!("config: TVDB key file: {e}"))),
    };
    Ok(Secret::new(data.trim()))
}

/// Reads a secret from the variable `key`, or from the file named by
/// `key+"_FILE"`. Setting both is an error. Errors name the variable or path,
/// never the value.
fn secret_env(env: &dyn Env, key: &str) -> Result<Secret, Error> {
    let value = env.var(key).unwrap_or_default();
    let file_key = format!("{key}_FILE");
    let path = env.var(&file_key).unwrap_or_default();
    if !value.is_empty() && !path.is_empty() {
        return Err(Error::msg(format!(
            "config: set {key} or {file_key}, not both"
        )));
    }
    if !path.is_empty() {
        let data = std::fs::read_to_string(&path)
            .map_err(|e| Error::msg(format!("config: {file_key}: {e}")))?;
        let content = data.trim();
        if content.is_empty() {
            return Err(Error::msg(format!("config: {file_key} {path:?} is empty")));
        }
        return Ok(Secret::new(content));
    }
    Ok(Secret::new(value))
}

/// The value of `key`, or `fallback` when it is unset or empty.
fn env_str(env: &dyn Env, key: &str, fallback: &str) -> String {
    match env.var(key) {
        Some(value) if !value.is_empty() => value,
        _ => fallback.to_string(),
    }
}

/// The value of `key` when it is set and not empty.
fn non_empty(env: &dyn Env, key: &str) -> Option<String> {
    match env.var(key) {
        Some(value) if !value.is_empty() => Some(value),
        _ => None,
    }
}

fn parse_duration_env(raw: &str, key: &str) -> Result<Duration, Error> {
    Duration::parse(raw).map_err(|e| Error::msg(format!("config: {key} {raw:?}: {e}")))
}

/// `strconv.ParseBool`: the accepted spellings of true and false.
fn parse_bool(raw: &str) -> Option<bool> {
    match raw {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Some(true),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Some(false),
        _ => None,
    }
}

/// `strconv.ParseInt(raw, 10, 64)`.
fn parse_i64(raw: &str) -> Option<i64> {
    raw.parse::<i64>().ok()
}

/// `strconv.ParseUint(raw, 10, 64)`: digits only, no sign.
fn parse_u64_digits(raw: &str) -> Option<u64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u64>().ok()
}

/// Reports why `dir` cannot be the web app: it must be a directory holding the
/// app's index.html.
fn check_web_dir(dir: &str) -> Result<(), Error> {
    let meta = std::fs::metadata(dir)
        .map_err(|e| Error::msg(format!("config: KOWNIP_SERVER_WEB_DIR {dir:?}: {e}")))?;
    if !meta.is_dir() {
        return Err(Error::msg(format!(
            "config: KOWNIP_SERVER_WEB_DIR {dir:?} is not a directory"
        )));
    }
    let index = Path::new(dir).join("index.html");
    if let Err(e) = std::fs::metadata(&index) {
        return Err(Error::msg(format!(
            "config: KOWNIP_SERVER_WEB_DIR {dir:?} has no index.html: {e}"
        )));
    }
    Ok(())
}

/// The ffmpeg path: `KOWNIP_TRANSCODE_FFMPEG_PATH` when it is set (an empty value turns
/// transcoding off on purpose), else the ffmpeg on PATH, else empty.
fn default_ffmpeg(env: &dyn Env) -> String {
    if let Some(value) = env.var("KOWNIP_TRANSCODE_FFMPEG_PATH") {
        return value;
    }
    match env.lookup_path("ffmpeg") {
        Some(path) => path.to_string_lossy().into_owned(),
        None => String::new(),
    }
}

/// `net.SplitHostPort`, enough to validate a listen address.
fn split_host_port(addr: &str) -> Result<(String, String), &'static str> {
    if let Some(rest) = addr.strip_prefix('[') {
        let Some(end) = rest.find(']') else {
            return Err("missing ']' in address");
        };
        let host = &rest[..end];
        let after = &rest[end + 1..];
        let Some(port) = after.strip_prefix(':') else {
            return Err("missing port in address");
        };
        if port.is_empty() {
            return Err("missing port in address");
        }
        return Ok((host.to_string(), port.to_string()));
    }
    match addr.rfind(':') {
        Some(i) => {
            let host = &addr[..i];
            let port = &addr[i + 1..];
            if host.contains(':') {
                return Err("too many colons in address");
            }
            if port.is_empty() {
                return Err("missing port in address");
            }
            Ok((host.to_string(), port.to_string()))
        }
        None => Err("missing port in address"),
    }
}

/// The secret `cfg` holds for `key` (the environment, key file or built-in
/// layer), or an empty one for a key that is not a configurable secret.
pub fn secret_value(cfg: &Config, key: &str) -> Secret {
    match key {
        "KOWNIP_METADATA_TMDB_API_KEY" => cfg.tmdb_api_key.clone(),
        "KOWNIP_METADATA_TVDB_API_KEY" => cfg.tvdb_api_key.clone(),
        "KOWNIP_METRICS_TOKEN" => cfg.metrics_token.clone(),
        _ => Secret::default(),
    }
}

pub(crate) fn secret_configured(cfg: &Config, key: &str) -> bool {
    match key {
        "KOWNIP_METADATA_TMDB_API_KEY" => cfg.tmdb_api_key.is_set(),
        "KOWNIP_METADATA_TVDB_API_KEY" => cfg.tvdb_api_key.is_set(),
        "KOWNIP_METRICS_TOKEN" => cfg.metrics_token.is_set(),
        _ => false,
    }
}

/// The effective text value for a non-secret key.
pub(crate) fn config_value(cfg: &Config, key: &str) -> SettingValue {
    match key {
        "KOWNIP_SERVER_HTTP_ADDR" => SettingValue::Text(cfg.http_addr.clone()),
        "KOWNIP_SEARCH_ONLINE_FOR_USERS" => {
            SettingValue::Text((!cfg.search_online_users_denied).to_string())
        }
        "KOWNIP_SEARCH_ONLINE_PER_MINUTE" => SettingValue::Integer(cfg.search_online_per_minute),
        "KOWNIP_SEARCH_ALIAS_LANGUAGES" => SettingValue::Text(cfg.search_alias_languages.clone()),
        "KOWNIP_SEARCH_METADATA_MAX_AGE" => {
            SettingValue::Text(cfg.title_metadata_max_age.to_string())
        }
        "KOWNIP_SEARCH_METADATA_MAX_SIZE" => SettingValue::Integer(cfg.title_metadata_max_size),
        "KOWNIP_SEARCH_ALIAS_COUNTRIES" => SettingValue::Text(cfg.search_alias_countries.clone()),
        "KOWNIP_ACQUISITION_REQUIRE_APPROVAL" => {
            SettingValue::Text((!cfg.acquisition_approval_off).to_string())
        }
        "KOWNIP_SERVER_DATA_DIR" => SettingValue::Text(cfg.data_dir.clone()),
        "KOWNIP_SERVER_CONFIG" => SettingValue::Text(cfg.settings_file.clone()),
        "KOWNIP_SERVER_WEB_DIR" => SettingValue::Text(cfg.web_dir.clone()),
        "KOWNIP_SERVER_DB_DRIVER" => SettingValue::Text(cfg.db_driver.clone()),
        "KOWNIP_SERVER_DB_DSN" => SettingValue::Text(cfg.db_dsn.clone()),
        "KOWNIP_SERVER_LOG_LEVEL" => SettingValue::Text(cfg.log_level.clone()),
        "KOWNIP_SERVER_LOG_DIR" => SettingValue::Text(cfg.log_dir.clone()),
        "KOWNIP_LOGS_STDERR" => SettingValue::Text(cfg.logs_stderr.to_string()),
        "KOWNIP_LOGS_MAX_SIZE_MB" => SettingValue::Integer(cfg.logs_max_size_mb),
        "KOWNIP_LOGS_MAX_AGE_LOW" => SettingValue::Text(cfg.logs_max_age_low.to_string()),
        "KOWNIP_LOGS_MAX_AGE_NORMAL" => SettingValue::Text(cfg.logs_max_age_normal.to_string()),
        "KOWNIP_LOGS_MAX_AGE_HIGH" => SettingValue::Text(cfg.logs_max_age_high.to_string()),
        LOGS_DEBUG_UNTIL => SettingValue::Text(cfg.logs_debug_until.clone()),
        "KOWNIP_TRANSCODE_SEGMENT_DURATION_MS" => {
            SettingValue::Integer(cfg.segment_duration_ms as i64)
        }
        "KOWNIP_PLAYBACK_LINK_TTL" => {
            if cfg.playback_link_ttl.nanos() == 0 {
                SettingValue::Text(DEFAULT_PLAYBACK_LINK_TTL.to_string())
            } else {
                SettingValue::Text(cfg.playback_link_ttl.to_string())
            }
        }
        "KOWNIP_TRANSCODE_FFMPEG_PATH" => SettingValue::Text(cfg.ffmpeg_path.clone()),
        "KOWNIP_TRANSCODE_WORK_DIR" => SettingValue::Text(cfg.transcode_work_dir.clone()),
        "KOWNIP_TRANSCODE_HWACCEL" => {
            if cfg.hw_accel.is_empty() {
                SettingValue::Text("none".to_string())
            } else {
                SettingValue::Text(cfg.hw_accel.clone())
            }
        }
        "KOWNIP_TRANSCODE_HWACCEL_DEVICE" => SettingValue::Text(cfg.hw_accel_device.clone()),
        "KOWNIP_TRANSCODE_HWACCEL_DECODE" => SettingValue::Text(cfg.hw_accel_decode.clone()),
        "KOWNIP_TRANSCODE_HWACCEL_MAX_SESSIONS" => SettingValue::Integer(cfg.hw_accel_max_sessions),
        "KOWNIP_TRANSCODE_HWACCEL_PREFER" => SettingValue::Text(cfg.hw_accel_prefer.clone()),
        "KOWNIP_TRANSCODE_CACHE_BYTES" => SettingValue::Integer(cfg.transcode_cache_bytes),
        "KOWNIP_PLAYBACK_MEDIA_CACHE_BYTES" => SettingValue::Integer(cfg.media_cache_bytes),
        "KOWNIP_TRANSCODE_MAX_CONCURRENT" => SettingValue::Integer(cfg.transcode_max_concurrent),
        "KOWNIP_TRANSCODE_MAX_STREAMS" => SettingValue::Integer(cfg.transcode_max_streams),
        "KOWNIP_JOBS_KEEP" => {
            let (keep, _, _) = cfg.job_retention();
            SettingValue::Integer(keep)
        }
        "KOWNIP_JOBS_MAX_AGE" => {
            let (_, max_age, _) = cfg.job_retention();
            SettingValue::Text(max_age.to_string())
        }
        "KOWNIP_JOBS_LOG_MAX_AGE" => {
            let (_, _, mut log_age) = cfg.job_retention();
            if cfg.job_log_max_age.nanos() > 0 {
                // show what was set; job_retention applies the cap
                log_age = cfg.job_log_max_age;
            }
            SettingValue::Text(log_age.to_string())
        }
        "KOWNIP_METADATA_TMDB_RATE" => {
            let (rate, _, _) = cfg.tmdb_limits();
            SettingValue::Integer(rate as i64)
        }
        "KOWNIP_METADATA_TMDB_BURST" => {
            let (_, burst, _) = cfg.tmdb_limits();
            SettingValue::Integer(burst)
        }
        "KOWNIP_METADATA_TMDB_TASK_SHARE" => {
            let (_, _, share) = cfg.tmdb_limits();
            SettingValue::Integer((share * 100.0 + 0.5) as i64)
        }
        "KOWNIP_JOBS_WORKERS" => SettingValue::Integer(cfg.task_workers),
        "KOWNIP_JOBS_DISK_SLOTS" => SettingValue::Integer(cfg.task_disk_slots),
        "KOWNIP_JOBS_CPU_SLOTS" => SettingValue::Integer(cfg.task_cpu_slots),
        "KOWNIP_JOBS_TMDB_SLOTS" => SettingValue::Integer(cfg.task_tmdb_slots),
        "KOWNIP_JOBS_AGE_AFTER" => {
            let mut d = cfg.task_age_after;
            if d.nanos() == 0 {
                d = DEFAULT_TASK_AGE_AFTER;
            }
            SettingValue::Text(d.to_string())
        }
        "KOWNIP_METADATA_CHANGES_SCHEDULE" => SettingValue::Text(cfg.changes_schedule().text()),
        "KOWNIP_METADATA_SWEEP_SCHEDULE" => SettingValue::Text(cfg.sweep_schedule().text()),
        "KOWNIP_METADATA_STILLS" => SettingValue::Text(cfg.metadata_stills.clone()),
        "KOWNIP_METADATA_STILLS_MAX_SIZE" => SettingValue::Integer(cfg.metadata_stills_max_size),
        "KOWNIP_METADATA_STILLS_MAX_AGE" => {
            SettingValue::Text(cfg.metadata_stills_max_age.to_string())
        }
        "KOWNIP_METADATA_EPISODES_WITHOUT_FILES" => {
            SettingValue::Text(cfg.metadata_episodes_without_files.clone())
        }
        "KOWNIP_JOBS_PRUNE_SCHEDULE" => SettingValue::Text(cfg.prune_schedule().text()),
        "KOWNIP_SEGMENTS_DETECT" => SettingValue::Text((!cfg.segments_detect_off).to_string()),
        "KOWNIP_SEGMENTS_QUIET_HOURS" => SettingValue::Text(cfg.segments_quiet_hours.clone()),
        "KOWNIP_SEGMENTS_SCHEDULE" => SettingValue::Text(cfg.segments_schedule().text()),
        "KOWNIP_SEGMENTS_NEW_ANYTIME" => SettingValue::Text((!cfg.segments_new_off).to_string()),
        "KOWNIP_SEGMENTS_INTRODB" => SettingValue::Text(cfg.segments_introdb.to_string()),
        "KOWNIP_SEGMENTS_THEINTRODB" => SettingValue::Text(cfg.segments_theintrodb.to_string()),
        "KOWNIP_SEGMENTS_ANISKIP" => SettingValue::Text(cfg.segments_aniskip.to_string()),
        "KOWNIP_SEGMENTS_TRUST_COMMUNITY" => {
            SettingValue::Text(cfg.segments_trust_community.to_string())
        }
        "KOWNIP_SEGMENTS_CREDITS_MODEL" => SettingValue::Text(cfg.segments_credits_model.clone()),
        "KOWNIP_ACCOUNTS_SESSION_TTL" => {
            let mut ttl = cfg.auth_session_ttl;
            if ttl.nanos() == 0 {
                ttl = DEFAULT_AUTH_SESSION_TTL;
            }
            SettingValue::Text(ttl.to_string())
        }
        "KOWNIP_ACCOUNTS_SESSION_MAX_AGE" => {
            let mut max_age = cfg.auth_session_max_age;
            if max_age.nanos() == 0 {
                max_age = DEFAULT_AUTH_SESSION_MAX_AGE;
            }
            SettingValue::Text(max_age.to_string())
        }
        "KOWNIP_ACCOUNTS_COOKIE_SECURE" => SettingValue::Text(cfg.cookie_secure.to_string()),
        "KOWNIP_ACCOUNTS_SIGNIN_METHODS" => {
            SettingValue::Text(cfg.signin_methods.as_str().to_string())
        }
        "KOWNIP_SIGNIN_ARTWORK" => SettingValue::Text(cfg.signin_artwork.as_str().to_string()),
        "KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_LANGUAGE" => {
            SettingValue::Text(cfg.subtitle_default_language.clone())
        }
        "KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_MODE" => {
            SettingValue::Text(cfg.subtitle_default_mode.clone())
        }
        "KOWNIP_PLAYBACK_AUDIO_DEFAULT_LANGUAGE" => {
            SettingValue::Text(cfg.audio_default_language.clone())
        }
        "KOWNIP_PLAYBACK_AUDIO_USE_DEFAULT_TRACK" => {
            SettingValue::Text(cfg.audio_use_default_track.to_string())
        }
        "KOWNIP_PLAYBACK_RESUME_MIN_PERCENT" => SettingValue::Integer(cfg.resume_min_percent),
        "KOWNIP_PLAYBACK_RESUME_MAX_PERCENT" => SettingValue::Integer(cfg.resume_max_percent),
        "KOWNIP_SERVER_NAME" => SettingValue::Text(cfg.server_name.clone()),
        "KOWNIP_SERVER_PUBLIC_URL" => SettingValue::Text(cfg.public_url.clone()),
        "KOWNIP_SERVER_TRUSTED_PROXIES" => SettingValue::Text(cfg.trusted_proxies.clone()),
        "KOWNIP_SERVER_TLS" => SettingValue::Text(cfg.tls.to_string()),
        "KOWNIP_SERVER_TLS_PORT" => SettingValue::Integer(i64::from(cfg.tls_port)),
        "KOWNIP_SERVER_TLS_CERT" => SettingValue::Text(cfg.tls_cert.clone()),
        "KOWNIP_SERVER_TLS_KEY" => SettingValue::Text(cfg.tls_key.clone()),
        "KOWNIP_SERVER_TLS_REDIRECT" => SettingValue::Text(cfg.tls_redirect.to_string()),
        "KOWNIP_LIBRARIES_DEFAULT_SCAN_SCHEDULE" => {
            SettingValue::Text(cfg.library_scan_schedule.clone())
        }
        "KOWNIP_MEDIA_DIR" => SettingValue::Text(cfg.media_dir.clone()),
        "KOWNIP_EXPORT_STRM_ENABLED" => SettingValue::Text(cfg.export_strm_enabled.to_string()),
        "KOWNIP_EXPORT_STRM_DIR" => SettingValue::Text(cfg.export_strm_dir.clone()),
        "KOWNIP_EXPORT_STRM_KEY" => SettingValue::Text(cfg.export_strm_key.clone()),
        "KOWNIP_EXPORT_STRM_BASE_URL" => SettingValue::Text(cfg.export_strm_base_url.clone()),
        "KOWNIP_EXPORT_STRM_FILES" => SettingValue::Text(cfg.export_strm_files.clone()),
        "KOWNIP_EXPORT_WEBDAV_ENABLED" => SettingValue::Text(cfg.export_webdav_enabled.to_string()),
        "KOWNIP_EXPORT_NFS_ENABLED" => SettingValue::Text(cfg.export_nfs_enabled.to_string()),
        "KOWNIP_EXPORT_NFS_PORT" => SettingValue::Integer(i64::from(cfg.export_nfs_port)),
        "KOWNIP_EXPORT_MOUNT_KEY" => SettingValue::Text(cfg.export_mount_key.clone()),
        "KOWNIP_EXPORT_MOUNT_PATH" => SettingValue::Text(cfg.export_mount_path.clone()),
        "KOWNIP_METADATA_LANGUAGE" => SettingValue::Text(cfg.metadata_language.clone()),
        "KOWNIP_METADATA_COUNTRY" => SettingValue::Text(cfg.metadata_country.clone()),
        "KOWNIP_METADATA_PROVIDER" => SettingValue::Text(cfg.metadata_provider.clone()),
        _ => SettingValue::Text(String::new()),
    }
}

#[cfg(test)]
mod tests;

/// Which ways to sign in are on (`KOWNIP_ACCOUNTS_SIGNIN_METHODS`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SigninMethods {
    /// Passwords and passkeys.
    #[default]
    Both,
    /// Passwords only: no passkey sign-in and no new passkeys.
    Password,
    /// Passkeys only: password sign-in is refused while passkeys can work.
    Passkey,
}

impl SigninMethods {
    /// The setting's text form; None for an unknown value.
    pub fn parse(raw: &str) -> Option<SigninMethods> {
        match raw.trim() {
            "both" => Some(SigninMethods::Both),
            "password" => Some(SigninMethods::Password),
            "passkey" => Some(SigninMethods::Passkey),
            _ => None,
        }
    }

    /// The setting's text form.
    pub fn as_str(self) -> &'static str {
        match self {
            SigninMethods::Both => "both",
            SigninMethods::Password => "password",
            SigninMethods::Passkey => "passkey",
        }
    }
}

/// What the sign-in page shows beside the form (`KOWNIP_SIGNIN_ARTWORK`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SigninArtwork {
    /// The forest photo that ships with the web app.
    #[default]
    Forest,
    /// Posters from the library, served on `/images/signin/{slot}`.
    Posters,
}

impl SigninArtwork {
    /// The setting's text form; None for an unknown value.
    pub fn parse(raw: &str) -> Option<SigninArtwork> {
        match raw.trim() {
            "forest" => Some(SigninArtwork::Forest),
            "posters" => Some(SigninArtwork::Posters),
            _ => None,
        }
    }

    /// The setting's text form.
    pub fn as_str(self) -> &'static str {
        match self {
            SigninArtwork::Forest => "forest",
            SigninArtwork::Posters => "posters",
        }
    }
}
