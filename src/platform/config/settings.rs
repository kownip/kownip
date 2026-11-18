//! The MOSS_* settings registry and the three-layer resolution (stored, then
//! environment, then default). Port of `internal/platform/config/settings.go`.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use crate::timestamp::Duration;

use super::{config_value, secret_configured, Config, Error};

/// How a setting's value is read and edited.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SettingType {
    /// A whole number.
    Integer,
    /// Free text.
    #[default]
    Str,
    /// A Go duration such as `6h`.
    Duration,
    /// One of a fixed list.
    Enum,
    /// A filesystem path.
    Path,
    /// A secret, readable but never writable.
    Secret,
}

impl SettingType {
    /// The wire name, as the settings API renders it.
    pub fn as_str(self) -> &'static str {
        match self {
            SettingType::Integer => "integer",
            SettingType::Str => "string",
            SettingType::Duration => "duration",
            SettingType::Enum => "enum",
            SettingType::Path => "path",
            SettingType::Secret => "secret",
        }
    }
}

impl fmt::Display for SettingType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The layer an effective value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Set through the settings API and stored in the database.
    Stored,
    /// Set in the process environment.
    Env,
    /// The registry default.
    Default,
}

impl Source {
    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Stored => "stored",
            Source::Env => "env",
            Source::Default => "default",
        }
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One MOSS_* setting. The registry is the single list the settings API renders,
/// so adding a setting here adds it to the screen without a client release.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Setting {
    /// The environment variable name.
    pub key: String,
    /// The dotted registry key (`admin.settings.<page>.<name>`); the settings
    /// API accepts it as an alias of `key`, and admin search finds settings by
    /// it.
    pub name: String,
    /// The setting's short title.
    pub label: String,
    /// The admin settings page the setting belongs to.
    pub page: String,
    /// How the value is read and edited.
    pub setting_type: SettingType,
    /// The textual value used when neither a stored value nor the environment
    /// supplies one. `has_default` is false for a default computed from other
    /// settings (the database DSN and the transcode work dir).
    pub default: String,
    /// Whether `default` is a real registry default.
    pub has_default: bool,
    /// Whether the settings API may change it.
    pub writable: bool,
    /// Whether a settings screen hides it until the person asks for advanced
    /// settings.
    pub advanced: bool,
    /// Whether an empty value means the default, so a value stored or set
    /// before the empty choice was removed from `options` still loads.
    pub empty_means_default: bool,
    /// The smallest accepted value of an integer setting.
    pub min: i64,
    /// The largest accepted value, when it is above zero.
    pub max: i64,
    /// The accepted values of an enum setting.
    pub options: Vec<String>,
    /// The one-line description shown beside the setting.
    pub description: String,
}

/// One parsed setting value: `Integer` for integer settings, `Text` for every
/// other type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingValue {
    /// An integer setting's value.
    Integer(i64),
    /// Every other setting's value, in canonical text form.
    Text(String),
}

impl SettingValue {
    /// The integer, or zero for a text value.
    pub fn integer(&self) -> i64 {
        match self {
            SettingValue::Integer(n) => *n,
            SettingValue::Text(_) => 0,
        }
    }

    /// The text, or empty for an integer value.
    pub fn text(&self) -> &str {
        match self {
            SettingValue::Integer(_) => "",
            SettingValue::Text(s) => s,
        }
    }
}

/// One setting with the value in effect and where it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    /// The setting itself.
    pub setting: Setting,
    /// The value in effect.
    pub value: SettingValue,
    /// The layer the value came from.
    pub source: Source,
    /// Whether a secret is configured. Meaningless for a non-secret setting.
    pub set: bool,
    /// Whether the value in effect differs from the one the running process
    /// uses, so the change applies only after a restart.
    pub restart_required: bool,
}

impl Resolved {
    /// The environment variable name.
    pub fn key(&self) -> &str {
        &self.setting.key
    }
}

fn setting(
    key: &str,
    name: &str,
    label: &str,
    page: &str,
    setting_type: SettingType,
    description: &str,
) -> Setting {
    Setting {
        key: key.to_string(),
        name: name.to_string(),
        label: label.to_string(),
        page: page.to_string(),
        setting_type,
        description: description.to_string(),
        ..Setting::default()
    }
}

impl Setting {
    fn default_value(mut self, value: &str) -> Setting {
        self.default = value.to_string();
        self.has_default = true;
        self
    }

    fn writable(mut self) -> Setting {
        self.writable = true;
        self
    }

    fn advanced(mut self) -> Setting {
        self.advanced = true;
        self
    }

    fn min(mut self, value: i64) -> Setting {
        self.min = value;
        self
    }

    fn max(mut self, value: i64) -> Setting {
        self.max = value;
        self
    }

    fn options(mut self, values: &[&str]) -> Setting {
        self.options = values.iter().map(|v| (*v).to_string()).collect();
        self
    }

    fn empty_means_default(mut self) -> Setting {
        self.empty_means_default = true;
        self
    }
}

/// The registry, in display order.
fn registry() -> Vec<Setting> {
    vec![
        setting(
            "MOSS_HTTP_ADDR",
            "admin.settings.server.http_addr",
            "Listen address",
            "server",
            SettingType::Str,
            "The address the server listens on.",
        )
        .default_value("127.0.0.1:8080")
        .advanced(),
        setting(
            "MOSS_DATA_DIR",
            "admin.settings.server.data_dir",
            "Data directory",
            "server",
            SettingType::Path,
            "The directory for the database, artwork and transcoded segments.",
        )
        .default_value("data")
        .advanced(),
        setting(
            "MOSS_WEB_DIR",
            "admin.settings.server.web_dir",
            "Web app directory",
            "server",
            SettingType::Path,
            "The built web app to serve at /app/. Empty serves no web app. Set at start-up only.",
        )
        .default_value("")
        .advanced(),
        setting(
            "MOSS_DB_DRIVER",
            "admin.settings.server.db_driver",
            "Database driver",
            "server",
            SettingType::Enum,
            "The database driver.",
        )
        .default_value("sqlite")
        .options(&["sqlite", "postgres"])
        .advanced(),
        setting(
            "MOSS_DB_DSN",
            "admin.settings.server.db_dsn",
            "Database connection",
            "server",
            SettingType::Str,
            "The database connection string; defaults to <data dir>/moss.db for SQLite.",
        )
        .advanced(),
        setting(
            "MOSS_LOG_LEVEL",
            "admin.settings.server.log_level",
            "Log level",
            "server",
            SettingType::Enum,
            "The process log level.",
        )
        .default_value("info")
        .options(&["debug", "info", "warn", "error"])
        .advanced()
        .writable(),
        setting(
            "MOSS_SEGMENT_DURATION_MS",
            "admin.settings.transcode.segment_duration_ms",
            "Segment length",
            "transcode",
            SettingType::Integer,
            "The transcoded segment length in milliseconds; 0 uses vod's default.",
        )
        .default_value("0")
        .advanced(),
        setting(
            "MOSS_PLAYBACK_LINK_TTL",
            "admin.settings.playback.link_ttl",
            "Playback link lifetime",
            "playback",
            SettingType::Duration,
            "How long a signed playback link stays valid, as a duration such as 6h.",
        )
        .default_value("6h")
        .advanced()
        .writable(),
        setting(
            "MOSS_SUBTITLE_DEFAULT_LANGUAGE",
            "admin.settings.playback.subtitle_default_language",
            "Default subtitle language",
            "playback",
            SettingType::Str,
            "ISO 639-1 language for subtitles when a playback request does not choose; none for no language. A request's own languages win.",
        )
        .default_value("none")
        .writable(),
        setting(
            "MOSS_SUBTITLE_DEFAULT_MODE",
            "admin.settings.playback.subtitle_default_mode",
            "Default subtitle mode",
            "playback",
            SettingType::Enum,
            "When subtitles show by default: off; forced_only for forced subtitles in the audio language; foreign_only when the audio is not in the subtitle language; always. A request's own subtitle_mode wins.",
        )
        .default_value("off")
        .options(&["off", "forced_only", "foreign_only", "always"])
        .writable(),
        setting(
            "MOSS_AUDIO_DEFAULT_LANGUAGE",
            "admin.settings.playback.audio_default_language",
            "Default audio language",
            "playback",
            SettingType::Str,
            "ISO 639-1 language for audio when a playback request names none; none for no language. A request's own languages win.",
        )
        .default_value("none")
        .writable(),
        setting(
            "MOSS_AUDIO_USE_DEFAULT_TRACK",
            "admin.settings.playback.audio_use_default_track",
            "Use the file's default audio track",
            "playback",
            SettingType::Enum,
            "When no preferred language matches, take the track the file marks as default (true) or the first audio track (false).",
        )
        .default_value("true")
        .options(&["true", "false"])
        .writable(),
        setting(
            "MOSS_RESUME_MIN_PERCENT",
            "admin.settings.playback.resume_min_percent",
            "Resume minimum",
            "playback",
            SettingType::Integer,
            "A title resumes only when its saved position is at least this percent of its length; 0 resumes any position.",
        )
        .default_value("0")
        .min(0)
        .max(100)
        .writable(),
        setting(
            "MOSS_RESUME_MAX_PERCENT",
            "admin.settings.playback.resume_max_percent",
            "Watched threshold",
            "playback",
            SettingType::Integer,
            "A position at or above this percent of the length counts as watched.",
        )
        .default_value("90")
        .min(1)
        .max(100)
        .writable(),
        setting(
            "MOSS_SERVER_NAME",
            "admin.settings.server.name",
            "Server name",
            "server",
            SettingType::Str,
            "The name of this server, shown on the admin dashboard. Empty for no name.",
        )
        .default_value("")
        .writable(),
        setting(
            "MOSS_LIBRARY_SCAN_INTERVAL",
            "admin.settings.libraries.default_scan_interval",
            "Default scan interval for new libraries",
            "libraries",
            SettingType::Enum,
            "How often a new library is scanned automatically; manual means only when asked. Libraries that already exist keep their own interval.",
        )
        .default_value("manual")
        .options(&["manual", "15m", "1h", "6h", "24h"])
        .writable(),
        setting(
            "MOSS_METADATA_LANGUAGE",
            "admin.settings.metadata.language",
            "Metadata language",
            "metadata",
            SettingType::Str,
            "The language TMDB titles and overviews are fetched in, as a BCP 47 tag such as en-US. Read at start; restart to change it.",
        )
        .default_value("en-US"),
        setting(
            "MOSS_METADATA_COUNTRY",
            "admin.settings.metadata.country",
            "Metadata country",
            "metadata",
            SettingType::Str,
            "The ISO 3166-1 country whose content rating TMDB matches are shown with. Read at start; restart to change it.",
        )
        .default_value("US"),
        setting(
            "MOSS_FFMPEG_PATH",
            "admin.settings.transcode.ffmpeg_path",
            "ffmpeg binary",
            "transcode",
            SettingType::Path,
            "The ffmpeg binary. Unset, moss uses the ffmpeg on PATH; set it empty to disable transcoding.",
        )
        .default_value("")
        .advanced(),
        setting(
            "MOSS_TRANSCODE_WORK_DIR",
            "admin.settings.transcode.work_dir",
            "Transcode work directory",
            "transcode",
            SettingType::Path,
            "Where vod keeps transcoded segments; defaults to <data dir>/transcode. vod owns the contents. Applies at the next restart.",
        )
        .writable(),
        setting(
            "MOSS_TRANSCODE_CACHE_BYTES",
            "admin.settings.transcode.cache_bytes",
            "Segment cache size",
            "transcode",
            SettingType::Integer,
            "The finished-segment cache size in bytes; 0 uses vod's default.",
        )
        .default_value("0")
        .min(0)
        .advanced(),
        setting(
            "MOSS_TRANSCODE_MAX_CONCURRENT",
            "admin.settings.transcode.max_concurrent",
            "Concurrent transcodes",
            "transcode",
            SettingType::Integer,
            "Running ffmpeg processes; 0 means unlimited.",
        )
        .default_value("0")
        .min(0)
        .advanced()
        .writable(),
        setting(
            "MOSS_HWACCEL",
            "admin.settings.transcode.hwaccel",
            "Hardware encoding",
            "transcode",
            SettingType::Enum,
            "The GPU backend streams are encoded with; none turns hardware encoding off. KOW offers the backends vod's startup probe found usable (nvenc, amf, rkmpp and v4l2m2m are experimental). smart, which picks one by itself, is still accepted. Applies to streams that start afterwards.",
        )
        .default_value("none")
        .options(&[
            "none",
            "smart",
            "videotoolbox",
            "qsv",
            "vaapi",
            "nvenc",
            "amf",
            "rkmpp",
            "v4l2m2m",
        ])
        .writable(),
        setting(
            "MOSS_HWACCEL_DEVICE",
            "admin.settings.transcode.hwaccel_device",
            "Hardware device",
            "transcode",
            SettingType::Str,
            "The render node or GPU index, for example /dev/dri/renderD128; empty picks one. A new device is probed again in the background, and applies to streams that start afterwards.",
        )
        .default_value("")
        .advanced()
        .writable(),
        setting(
            "MOSS_HWACCEL_DECODE",
            "admin.settings.transcode.hwaccel_decode",
            "Hardware decode",
            "transcode",
            SettingType::Enum,
            "Decode and scale on the GPU as well as encode. Only VideoToolbox does this today. Applies to streams that start afterwards.",
        )
        .default_value("off")
        .options(&["on", "off"])
        .advanced()
        .writable()
        .empty_means_default(),
        setting(
            "MOSS_HWACCEL_MAX_SESSIONS",
            "admin.settings.transcode.hwaccel_max_sessions",
            "Hardware sessions",
            "transcode",
            SettingType::Integer,
            "Concurrent hardware encodes before vod falls back to software; 0 means no limit. Applies to streams that start afterwards.",
        )
        .default_value("0")
        .min(0)
        .advanced()
        .writable(),
        setting(
            "MOSS_HWACCEL_PREFER",
            "admin.settings.transcode.hwaccel_prefer",
            "Prefer hardware",
            "transcode",
            SettingType::Enum,
            "efficiency prefers hardware to save CPU; speed prefers whichever encodes fastest. Applies to streams that start afterwards.",
        )
        .default_value("efficiency")
        .options(&["efficiency", "speed"])
        .advanced()
        .writable()
        .empty_means_default(),
        setting(
            "MOSS_TRANSCODE_MAX_STREAMS",
            "admin.settings.transcode.max_streams",
            "Transcoded viewers",
            "transcode",
            SettingType::Integer,
            "Playback viewers admitted to transcoding; 0 means unlimited.",
        )
        .default_value("0")
        .min(0)
        .writable(),
        setting(
            "MOSS_TASK_WORKERS",
            "admin.settings.jobs.workers",
            "Task workers",
            "jobs",
            SettingType::Integer,
            "Background tasks (scan, probe, metadata) that run at once in total; 0 picks max(4, CPU cores).",
        )
        .default_value("0")
        .min(0)
        .writable(),
        setting(
            "MOSS_TASK_DISK_SLOTS",
            "admin.settings.jobs.disk_slots",
            "Disk tasks at once",
            "jobs",
            SettingType::Integer,
            "Background tasks that read files (walk, probe) at once; 0 means 4.",
        )
        .default_value("0")
        .min(0)
        .writable(),
        setting(
            "MOSS_TASK_CPU_SLOTS",
            "admin.settings.jobs.cpu_slots",
            "CPU tasks at once",
            "jobs",
            SettingType::Integer,
            "CPU-heavy background tasks at once; 0 picks max(1, CPU cores / 2).",
        )
        .default_value("0")
        .min(0)
        .advanced()
        .writable(),
        setting(
            "MOSS_TASK_TMDB_SLOTS",
            "admin.settings.jobs.tmdb_slots",
            "Metadata lookups at once",
            "jobs",
            SettingType::Integer,
            "Background tasks that call the metadata provider at once; 0 means 1.",
        )
        .default_value("0")
        .min(0)
        .advanced()
        .writable(),
        setting(
            "MOSS_TASK_AGE_AFTER",
            "admin.settings.jobs.age_after",
            "Background task aging",
            "jobs",
            SettingType::Duration,
            "How long a background task may wait before it is ordered like normal work, so maintenance cannot starve. 0 means 6h.",
        )
        .default_value("6h0m0s")
        .advanced()
        .writable(),
        setting(
            "MOSS_JOB_KEEP",
            "admin.settings.jobs.keep",
            "Finished jobs kept",
            "jobs",
            SettingType::Integer,
            "Newest finished jobs kept in the job history; older ones are deleted with their log.",
        )
        .default_value("200")
        .min(1)
        .advanced()
        .writable(),
        setting(
            "MOSS_JOB_MAX_AGE",
            "admin.settings.jobs.max_age",
            "Job history age",
            "jobs",
            SettingType::Duration,
            "A finished job older than this is deleted with its log. 0 means 720h.",
        )
        .default_value("720h0m0s")
        .advanced()
        .writable(),
        setting(
            "MOSS_JOB_LOG_MAX_AGE",
            "admin.settings.jobs.log_max_age",
            "Job log age",
            "jobs",
            SettingType::Duration,
            "Job log lines older than this are deleted, and never outlive the job history age. 0 means 168h.",
        )
        .default_value("168h0m0s")
        .advanced()
        .writable(),
        setting(
            "MOSS_TMDB_RATE",
            "admin.settings.metadata.tmdb_rate",
            "TMDB requests per second",
            "metadata",
            SettingType::Integer,
            "Requests per second moss sends to TMDB, for searches and background lookups together.",
        )
        .default_value("40")
        .min(1)
        .advanced()
        .writable(),
        setting(
            "MOSS_TMDB_BURST",
            "admin.settings.metadata.tmdb_burst",
            "TMDB request burst",
            "metadata",
            SettingType::Integer,
            "Requests that may go to TMDB at once before the rate limit holds them back.",
        )
        .default_value("40")
        .min(1)
        .advanced()
        .writable(),
        setting(
            "MOSS_TMDB_TASK_SHARE",
            "admin.settings.metadata.tmdb_task_share",
            "TMDB share for background work",
            "metadata",
            SettingType::Integer,
            "Percent of the TMDB rate background lookups may use; the rest stays free for searches.",
        )
        .default_value("80")
        .min(1)
        .max(100)
        .advanced()
        .writable(),
        setting(
            "MOSS_SESSION_TTL",
            "admin.settings.accounts.session_ttl",
            "Session idle lifetime",
            "accounts",
            SettingType::Duration,
            "How long a sign-in session lasts without activity; activity renews it.",
        )
        .default_value("720h0m0s")
        .advanced(),
        setting(
            "MOSS_SESSION_MAX_AGE",
            "admin.settings.accounts.session_max_age",
            "Session maximum age",
            "accounts",
            SettingType::Duration,
            "The longest a sign-in session lasts, counted from sign-in, however active.",
        )
        .default_value("2160h0m0s")
        .advanced(),
        setting(
            "MOSS_COOKIE_SECURE",
            "admin.settings.accounts.cookie_secure",
            "Secure sign-in cookie",
            "accounts",
            SettingType::Enum,
            "Whether the sign-in cookie is marked Secure; set true behind a TLS proxy.",
        )
        .default_value("false")
        .options(&["true", "false"])
        .advanced(),
        setting(
            "MOSS_SIGNING_KEY",
            "admin.settings.playback.signing_key",
            "Playback signing key",
            "playback",
            SettingType::Secret,
            "The HMAC key for signed playback links.",
        )
        .advanced(),
        setting(
            "MOSS_SETUP_CODE",
            "admin.settings.accounts.setup_code",
            "First-run setup code",
            "accounts",
            SettingType::Secret,
            "Presets the first-run setup code; otherwise moss logs a random one while no user exists.",
        )
        .advanced(),
        setting(
            "MOSS_TMDB_API_KEY",
            "admin.settings.metadata.tmdb_api_key",
            "TMDB API key",
            "metadata",
            SettingType::Secret,
            "The TMDB API key; metadata lookups are skipped without it.",
        ),
        setting(
            "MOSS_SEARCH_ONLINE_FOR_USERS",
            "admin.settings.search.online_for_users",
            "Online search for users",
            "search",
            SettingType::Enum,
            "Whether users who are not administrators may search the metadata providers online; administrators always may.",
        )
        .default_value("true")
        .options(&["true", "false"])
        .writable(),
        setting(
            "MOSS_SEARCH_ONLINE_PER_MINUTE",
            "admin.settings.search.online_per_minute",
            "Online searches per minute",
            "search",
            SettingType::Integer,
            "Online searches one user may send to the providers per minute; cached answers do not count. 0 means no limit.",
        )
        .default_value("10")
        .min(0)
        .writable(),
        setting(
            "MOSS_SEARCH_METADATA_MAX_AGE",
            "admin.settings.search.metadata_max_age",
            "Provider data lifetime",
            "search",
            SettingType::Duration,
            "How long stored provider metadata is kept before it is fetched again, or deleted when no library holds it. TMDB allows at most 6 months (4320h); longer values are capped.",
        )
        .default_value("3600h0m0s")
        .writable(),
        setting(
            "MOSS_SEARCH_ALIAS_LANGUAGES",
            "admin.settings.search.alias_languages",
            "Searchable title languages",
            "search",
            SettingType::Str,
            "Comma-separated ISO 639-1 languages whose translated titles are searchable, besides each title's original language. Reindex search to apply it to existing titles.",
        )
        .default_value("en")
        .writable(),
        setting(
            "MOSS_SEARCH_ALIAS_COUNTRIES",
            "admin.settings.search.alias_countries",
            "Searchable alternative-title countries",
            "search",
            SettingType::Str,
            "Comma-separated ISO 3166-1 countries whose alternative titles are searchable. Reindex search to apply it to existing titles.",
        )
        .default_value("US")
        .writable(),
    ]
}

/// Every setting in display order. The caller may modify the returned list
/// without affecting the registry.
pub fn settings() -> Vec<Setting> {
    registry()
}

/// The setting with `key`, which may be its environment variable or its dotted
/// registry name.
pub fn lookup_setting(key: &str) -> Option<Setting> {
    registry()
        .into_iter()
        .find(|s| s.key == key || s.name == key)
}

impl Setting {
    /// Validates `raw` as the setting's type and returns the canonical value.
    /// It applies the same rules as [`Config::validate`] for that key.
    pub fn parse(&self, raw: &str) -> Result<SettingValue, Error> {
        match self.setting_type {
            SettingType::Integer => {
                let n: i64 = raw
                    .parse()
                    .map_err(|_| Error::msg(format!("{} must be an integer", self.key)))?;
                if n < self.min {
                    return Err(Error::msg(format!(
                        "{} must be at least {}",
                        self.key, self.min
                    )));
                }
                if self.max > 0 && n > self.max {
                    return Err(Error::msg(format!(
                        "{} must be at most {}",
                        self.key, self.max
                    )));
                }
                Ok(SettingValue::Integer(n))
            }
            SettingType::Duration => {
                let d = Duration::parse(raw).map_err(|_| {
                    Error::msg(format!("{} must be a duration such as 6h", self.key))
                })?;
                if d.nanos() < 0 {
                    return Err(Error::msg(format!("{} must not be negative", self.key)));
                }
                Ok(SettingValue::Text(d.to_string()))
            }
            SettingType::Enum => {
                let mut value = raw;
                if value.is_empty() && self.empty_means_default {
                    value = &self.default;
                }
                if self.options.iter().any(|option| option == value) {
                    return Ok(SettingValue::Text(value.to_string()));
                }
                Err(Error::msg(format!(
                    "{} must be one of {}",
                    self.key,
                    self.options.join(", ")
                )))
            }
            SettingType::Str | SettingType::Path => Ok(SettingValue::Text(raw.to_string())),
            SettingType::Secret => Err(Error::msg(format!("{} is not writable", self.key))),
        }
    }

    /// The stored/JSON form of `value`.
    pub fn format(&self, value: &SettingValue) -> String {
        match value {
            SettingValue::Integer(n) => n.to_string(),
            SettingValue::Text(s) => s.clone(),
        }
    }
}

/// Merges the three layers for every setting: a stored value beats the
/// environment and the environment beats the default. `cfg` is the
/// configuration [`super::load`] built from the environment and defaults;
/// `stored` holds the writable values set through the settings API.
///
/// `lookup_env` behaves like `os.LookupEnv`: `None` means unset and `Some("")`
/// counts as unset, matching `load`.
pub fn resolve<F>(
    cfg: &Config,
    stored: &HashMap<String, String>,
    lookup_env: F,
) -> Result<Vec<Resolved>, Error>
where
    F: Fn(&str) -> Option<String>,
{
    let mut out = Vec::with_capacity(registry().len());
    for s in registry() {
        let mut resolved = Resolved {
            setting: s.clone(),
            value: SettingValue::Text(String::new()),
            source: Source::Default,
            set: false,
            restart_required: false,
        };
        if s.setting_type == SettingType::Secret {
            resolved.set = secret_configured(cfg, &s.key);
            resolved.source = Source::Default;
            if env_set(&s, &lookup_env) {
                resolved.source = Source::Env;
            }
            out.push(resolved);
            continue;
        }

        resolved.value = config_value(cfg, &s.key);
        resolved.source = Source::Default;
        if env_set(&s, &lookup_env) {
            resolved.source = Source::Env;
        }
        if s.writable {
            if let Some(raw) = stored.get(&s.key) {
                let value = s
                    .parse(raw)
                    .map_err(|e| Error::msg(format!("config: stored {}: {}", s.key, e)))?;
                resolved.value = value;
                resolved.source = Source::Stored;
                normalize_value(&mut resolved);
            }
        }
        out.push(resolved);
    }
    Ok(out)
}

/// Returns `cfg` with every valid stored writable setting applied. An unknown
/// key is ignored; an invalid value is an error, because the row was validated
/// before it was stored and a bad one means the database was edited by hand.
pub fn apply_stored(cfg: &Config, stored: &HashMap<String, String>) -> Result<Config, Error> {
    let mut out = cfg.clone();
    let keys: BTreeMap<&String, &String> = stored.iter().collect();
    for (key, raw) in keys {
        let Some(s) = lookup_setting(key) else {
            continue;
        };
        if !s.writable {
            continue;
        }
        let v = s
            .parse(raw)
            .map_err(|e| Error::msg(format!("config: stored {}: {}", key, e)))?;
        apply_value(&mut out, key, &v);
    }
    Ok(out)
}

fn apply_value(cfg: &mut Config, key: &str, v: &SettingValue) {
    let text = v.text();
    let int = v.integer();
    match key {
        "MOSS_SEARCH_ONLINE_FOR_USERS" => cfg.search_online_users_denied = text != "true",
        "MOSS_SEARCH_ONLINE_PER_MINUTE" => cfg.search_online_per_minute = int,
        "MOSS_SEARCH_ALIAS_LANGUAGES" => cfg.search_alias_languages = text.to_string(),
        "MOSS_SEARCH_METADATA_MAX_AGE" => {
            // parse already checked it
            cfg.title_metadata_max_age = Duration::parse(text).unwrap_or_default();
        }
        "MOSS_SEARCH_ALIAS_COUNTRIES" => cfg.search_alias_countries = text.to_string(),
        "MOSS_LOG_LEVEL" => cfg.log_level = text.to_string(),
        "MOSS_TRANSCODE_MAX_STREAMS" => cfg.transcode_max_streams = int,
        "MOSS_JOB_KEEP" => cfg.job_keep = int,
        "MOSS_JOB_MAX_AGE" => {
            cfg.job_max_age = Duration::parse(text).unwrap_or_default();
        }
        "MOSS_JOB_LOG_MAX_AGE" => {
            cfg.job_log_max_age = Duration::parse(text).unwrap_or_default();
        }
        "MOSS_TMDB_RATE" => cfg.tmdb_rate = int,
        "MOSS_TMDB_BURST" => cfg.tmdb_burst = int,
        "MOSS_TMDB_TASK_SHARE" => cfg.tmdb_task_share = int,
        "MOSS_TASK_WORKERS" => cfg.task_workers = int,
        "MOSS_TASK_DISK_SLOTS" => cfg.task_disk_slots = int,
        "MOSS_TASK_CPU_SLOTS" => cfg.task_cpu_slots = int,
        "MOSS_TASK_TMDB_SLOTS" => cfg.task_tmdb_slots = int,
        "MOSS_TASK_AGE_AFTER" => {
            let mut d = Duration::parse(text).unwrap_or_default();
            if d.nanos() == 0 {
                d = super::DEFAULT_TASK_AGE_AFTER;
            }
            cfg.task_age_after = d;
        }
        "MOSS_TRANSCODE_MAX_CONCURRENT" => cfg.transcode_max_concurrent = int,
        "MOSS_TRANSCODE_WORK_DIR" => cfg.transcode_work_dir = text.to_string(),
        "MOSS_HWACCEL" => cfg.hw_accel = text.to_string(),
        "MOSS_HWACCEL_DEVICE" => cfg.hw_accel_device = text.to_string(),
        "MOSS_HWACCEL_DECODE" => cfg.hw_accel_decode = text.to_string(),
        "MOSS_HWACCEL_MAX_SESSIONS" => cfg.hw_accel_max_sessions = int,
        "MOSS_HWACCEL_PREFER" => cfg.hw_accel_prefer = text.to_string(),
        "MOSS_PLAYBACK_LINK_TTL" => {
            let mut d = Duration::parse(text).unwrap_or_default();
            if d.nanos() == 0 {
                d = super::DEFAULT_PLAYBACK_LINK_TTL;
            }
            cfg.playback_link_ttl = d;
        }
        "MOSS_SUBTITLE_DEFAULT_LANGUAGE" => cfg.subtitle_default_language = text.to_string(),
        "MOSS_SUBTITLE_DEFAULT_MODE" => cfg.subtitle_default_mode = text.to_string(),
        "MOSS_AUDIO_DEFAULT_LANGUAGE" => cfg.audio_default_language = text.to_string(),
        "MOSS_AUDIO_USE_DEFAULT_TRACK" => cfg.audio_use_default_track = text == "true",
        "MOSS_RESUME_MIN_PERCENT" => cfg.resume_min_percent = int,
        "MOSS_RESUME_MAX_PERCENT" => cfg.resume_max_percent = int,
        "MOSS_SERVER_NAME" => cfg.server_name = text.to_string(),
        "MOSS_LIBRARY_SCAN_INTERVAL" => cfg.library_scan_interval = text.to_string(),
        _ => {}
    }
}

/// Maps the zero duration to its effective value. [`Config`] treats a zero link
/// TTL as "use the default", so the settings screen reports the value the
/// process really uses.
fn normalize_value(r: &mut Resolved) {
    if r.key() == "MOSS_PLAYBACK_LINK_TTL" && r.value.text() == "0s" {
        r.value = SettingValue::Text(super::DEFAULT_PLAYBACK_LINK_TTL.to_string());
    }
}

/// Whether the environment supplies this setting. An empty variable counts as
/// unset, matching [`super::load`].
fn env_set<F>(s: &Setting, lookup_env: &F) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    if matches!(lookup_env(&s.key), Some(v) if !v.is_empty()) {
        return true;
    }
    if s.setting_type == SettingType::Secret {
        let file_key = format!("{}_FILE", s.key);
        if matches!(lookup_env(&file_key), Some(v) if !v.is_empty()) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timestamp::{HOUR, MINUTE};

    #[test]
    fn registry_covers_config() {
        let want = [
            "MOSS_HTTP_ADDR",
            "MOSS_DATA_DIR",
            "MOSS_WEB_DIR",
            "MOSS_DB_DRIVER",
            "MOSS_DB_DSN",
            "MOSS_LOG_LEVEL",
            "MOSS_SEGMENT_DURATION_MS",
            "MOSS_PLAYBACK_LINK_TTL",
            "MOSS_SUBTITLE_DEFAULT_LANGUAGE",
            "MOSS_SUBTITLE_DEFAULT_MODE",
            "MOSS_AUDIO_DEFAULT_LANGUAGE",
            "MOSS_AUDIO_USE_DEFAULT_TRACK",
            "MOSS_RESUME_MIN_PERCENT",
            "MOSS_RESUME_MAX_PERCENT",
            "MOSS_SERVER_NAME",
            "MOSS_LIBRARY_SCAN_INTERVAL",
            "MOSS_METADATA_LANGUAGE",
            "MOSS_METADATA_COUNTRY",
            "MOSS_FFMPEG_PATH",
            "MOSS_TRANSCODE_WORK_DIR",
            "MOSS_TRANSCODE_CACHE_BYTES",
            "MOSS_TRANSCODE_MAX_CONCURRENT",
            "MOSS_HWACCEL",
            "MOSS_HWACCEL_DEVICE",
            "MOSS_HWACCEL_DECODE",
            "MOSS_HWACCEL_MAX_SESSIONS",
            "MOSS_HWACCEL_PREFER",
            "MOSS_TRANSCODE_MAX_STREAMS",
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
            "MOSS_SESSION_TTL",
            "MOSS_SESSION_MAX_AGE",
            "MOSS_COOKIE_SECURE",
            "MOSS_SIGNING_KEY",
            "MOSS_SETUP_CODE",
            "MOSS_TMDB_API_KEY",
            "MOSS_SEARCH_ONLINE_FOR_USERS",
            "MOSS_SEARCH_ONLINE_PER_MINUTE",
            "MOSS_SEARCH_METADATA_MAX_AGE",
            "MOSS_SEARCH_ALIAS_LANGUAGES",
            "MOSS_SEARCH_ALIAS_COUNTRIES",
        ];
        let got = settings();
        assert_eq!(got.len(), want.len());
        let mut writable = std::collections::HashSet::new();
        for (i, s) in got.iter().enumerate() {
            assert_eq!(s.key, want[i], "settings[{i}]");
            assert!(!s.description.is_empty(), "{} has no description", s.key);
            if s.writable {
                writable.insert(s.key.clone());
            }
        }
        for key in [
            "MOSS_LOG_LEVEL",
            "MOSS_TRANSCODE_MAX_STREAMS",
            "MOSS_TRANSCODE_MAX_CONCURRENT",
            "MOSS_PLAYBACK_LINK_TTL",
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
            assert!(writable.contains(key), "{key} should be writable");
        }
    }

    #[test]
    fn parses_settings_values() {
        let tests: &[(&str, &str, Option<SettingValue>)] = &[
            ("MOSS_TASK_WORKERS", "0", Some(SettingValue::Integer(0))),
            ("MOSS_TASK_DISK_SLOTS", "8", Some(SettingValue::Integer(8))),
            ("MOSS_TASK_TMDB_SLOTS", "-1", None),
            (
                "MOSS_TASK_AGE_AFTER",
                "12h",
                Some(SettingValue::Text("12h0m0s".into())),
            ),
            ("MOSS_TASK_AGE_AFTER", "-1h", None),
            (
                "MOSS_TRANSCODE_MAX_STREAMS",
                "0",
                Some(SettingValue::Integer(0)),
            ),
            ("MOSS_TRANSCODE_MAX_STREAMS", "-1", None),
            (
                "MOSS_LOG_LEVEL",
                "debug",
                Some(SettingValue::Text("debug".into())),
            ),
            ("MOSS_LOG_LEVEL", "verbose", None),
            (
                "MOSS_PLAYBACK_LINK_TTL",
                "90m",
                Some(SettingValue::Text("1h30m0s".into())),
            ),
            ("MOSS_PLAYBACK_LINK_TTL", "long", None),
            ("MOSS_PLAYBACK_LINK_TTL", "-1h", None),
        ];
        for (key, raw, want) in tests {
            let s = lookup_setting(key).unwrap_or_else(|| panic!("{key} is not registered"));
            let got = s.parse(raw);
            match want {
                None => assert!(got.is_err(), "{key} {raw:?} was accepted"),
                Some(want) => assert_eq!(&got.unwrap(), want, "{key} {raw:?}"),
            }
        }
    }

    #[test]
    fn parse_precedence_stored_wins_then_env() {
        let cfg = Config {
            http_addr: "127.0.0.1:8080".into(),
            data_dir: "data".into(),
            db_driver: "sqlite".into(),
            db_dsn: "data/moss.db".into(),
            log_level: "info".into(),
            transcode_max_streams: 2,
            ..Config::default()
        };
        let env: HashMap<String, String> =
            [("MOSS_TRANSCODE_MAX_STREAMS".to_string(), "4".to_string())]
                .into_iter()
                .collect();
        let stored: HashMap<String, String> = [
            ("MOSS_TRANSCODE_MAX_STREAMS".to_string(), "3".to_string()),
            ("MOSS_LOG_LEVEL".to_string(), "debug".to_string()),
        ]
        .into_iter()
        .collect();
        let resolved = resolve(&cfg, &stored, |key| env.get(key).cloned()).unwrap();
        let by_key: HashMap<String, Resolved> = resolved
            .into_iter()
            .map(|r| (r.setting.key.clone(), r))
            .collect();

        let got = &by_key["MOSS_TRANSCODE_MAX_STREAMS"];
        assert_eq!(got.source, Source::Stored);
        assert_eq!(got.value, SettingValue::Integer(3));
        let got = &by_key["MOSS_LOG_LEVEL"];
        assert_eq!(got.source, Source::Stored);
        assert_eq!(got.value, SettingValue::Text("debug".into()));
        let got = &by_key["MOSS_PLAYBACK_LINK_TTL"];
        assert_eq!(got.source, Source::Default);
        assert_eq!(got.value, SettingValue::Text("6h0m0s".into()));
        assert!(by_key["MOSS_FFMPEG_PATH"].setting.has_default);
        assert!(!by_key["MOSS_DB_DSN"].setting.has_default);
    }

    #[test]
    fn resolve_reports_env_source() {
        let cfg = Config {
            data_dir: "data".into(),
            db_driver: "sqlite".into(),
            db_dsn: "data/moss.db".into(),
            log_level: "warn".into(),
            transcode_max_streams: 4,
            ..Config::default()
        };
        let resolved = resolve(&cfg, &HashMap::new(), |key| match key {
            "MOSS_TRANSCODE_MAX_STREAMS" => Some("4".to_string()),
            "MOSS_LOG_LEVEL" => Some("warn".to_string()),
            _ => None,
        })
        .unwrap();
        for r in resolved {
            if r.key() == "MOSS_TRANSCODE_MAX_STREAMS" {
                assert_eq!(r.source, Source::Env);
                assert_eq!(r.value, SettingValue::Integer(4));
            }
        }
    }

    #[test]
    fn applies_stored_values() {
        let cfg = Config {
            log_level: "info".into(),
            playback_link_ttl: 6 * HOUR,
            ..Config::default()
        };
        let stored: HashMap<String, String> = [
            ("MOSS_LOG_LEVEL".to_string(), "error".to_string()),
            ("MOSS_TRANSCODE_MAX_STREAMS".to_string(), "7".to_string()),
            ("MOSS_TRANSCODE_MAX_CONCURRENT".to_string(), "9".to_string()),
            ("MOSS_PLAYBACK_LINK_TTL".to_string(), "30m".to_string()),
            (
                "MOSS_TRANSCODE_WORK_DIR".to_string(),
                "/srv/moss/transcode".to_string(),
            ),
            ("MOSS_HTTP_ADDR".to_string(), "ignored:1234".to_string()),
        ]
        .into_iter()
        .collect();
        let got = apply_stored(&cfg, &stored).unwrap();
        assert_eq!(got.log_level, "error");
        assert_eq!(got.transcode_max_streams, 7);
        assert_eq!(got.transcode_max_concurrent, 9);
        assert_eq!(got.playback_link_ttl, 30 * MINUTE);
        assert_eq!(got.transcode_work_dir, "/srv/moss/transcode");
        assert_eq!(got.http_addr, cfg.http_addr);
    }

    #[test]
    fn rejects_a_bad_stored_value() {
        let stored: HashMap<String, String> =
            [("MOSS_TRANSCODE_MAX_STREAMS".to_string(), "-1".to_string())]
                .into_iter()
                .collect();
        assert!(apply_stored(&Config::default(), &stored).is_err());
    }

    #[test]
    fn advanced_flags_match_go() {
        let advanced: std::collections::HashSet<&str> = [
            "MOSS_HTTP_ADDR",
            "MOSS_DATA_DIR",
            "MOSS_WEB_DIR",
            "MOSS_DB_DRIVER",
            "MOSS_DB_DSN",
            "MOSS_LOG_LEVEL",
            "MOSS_SEGMENT_DURATION_MS",
            "MOSS_PLAYBACK_LINK_TTL",
            "MOSS_FFMPEG_PATH",
            "MOSS_TRANSCODE_CACHE_BYTES",
            "MOSS_TRANSCODE_MAX_CONCURRENT",
            "MOSS_HWACCEL_DEVICE",
            "MOSS_HWACCEL_DECODE",
            "MOSS_HWACCEL_MAX_SESSIONS",
            "MOSS_HWACCEL_PREFER",
            "MOSS_SESSION_TTL",
            "MOSS_SESSION_MAX_AGE",
            "MOSS_COOKIE_SECURE",
            "MOSS_SIGNING_KEY",
            "MOSS_SETUP_CODE",
            "MOSS_TASK_CPU_SLOTS",
            "MOSS_TASK_TMDB_SLOTS",
            "MOSS_TASK_AGE_AFTER",
            "MOSS_JOB_KEEP",
            "MOSS_JOB_MAX_AGE",
            "MOSS_JOB_LOG_MAX_AGE",
            "MOSS_TMDB_RATE",
            "MOSS_TMDB_BURST",
            "MOSS_TMDB_TASK_SHARE",
        ]
        .into_iter()
        .collect();
        for s in settings() {
            assert_eq!(
                s.advanced,
                advanced.contains(s.key.as_str()),
                "{}: advanced",
                s.key
            );
        }
    }

    #[test]
    fn parses_job_retention_and_tmdb_limits() {
        let tests: &[(&str, &str, Option<SettingValue>)] = &[
            ("MOSS_JOB_KEEP", "50", Some(SettingValue::Integer(50))),
            ("MOSS_JOB_KEEP", "0", None),
            (
                "MOSS_JOB_MAX_AGE",
                "48h",
                Some(SettingValue::Text("48h0m0s".into())),
            ),
            ("MOSS_JOB_MAX_AGE", "-1h", None),
            (
                "MOSS_JOB_LOG_MAX_AGE",
                "12h",
                Some(SettingValue::Text("12h0m0s".into())),
            ),
            ("MOSS_TMDB_RATE", "20", Some(SettingValue::Integer(20))),
            ("MOSS_TMDB_RATE", "0", None),
            ("MOSS_TMDB_BURST", "5", Some(SettingValue::Integer(5))),
            (
                "MOSS_TMDB_TASK_SHARE",
                "100",
                Some(SettingValue::Integer(100)),
            ),
            ("MOSS_TMDB_TASK_SHARE", "101", None),
            ("MOSS_TMDB_TASK_SHARE", "0", None),
        ];
        for (key, raw, want) in tests {
            let s = lookup_setting(key).unwrap_or_else(|| panic!("{key} is not registered"));
            let got = s.parse(raw);
            match want {
                None => assert!(got.is_err(), "{key} {raw:?} was accepted"),
                Some(want) => assert_eq!(&got.unwrap(), want, "{key} {raw:?}"),
            }
        }
    }

    #[test]
    fn applies_job_retention_and_tmdb_limits() {
        let stored: HashMap<String, String> = [
            ("MOSS_JOB_KEEP".to_string(), "10".to_string()),
            ("MOSS_JOB_MAX_AGE".to_string(), "24h".to_string()),
            ("MOSS_JOB_LOG_MAX_AGE".to_string(), "48h".to_string()),
            ("MOSS_TMDB_RATE".to_string(), "20".to_string()),
            ("MOSS_TMDB_BURST".to_string(), "30".to_string()),
            ("MOSS_TMDB_TASK_SHARE".to_string(), "50".to_string()),
        ]
        .into_iter()
        .collect();
        let got = apply_stored(&Config::default(), &stored).unwrap();
        let (keep, max_age, log_age) = got.job_retention();
        assert_eq!(keep, 10);
        assert_eq!(max_age, 24 * HOUR);
        assert_eq!(log_age, 24 * HOUR, "the log age is capped by the job age");
        let (rate, burst, share) = got.tmdb_limits();
        assert_eq!(rate, 20.0);
        assert_eq!(burst, 30);
        assert_eq!(share, 0.5);
    }

    #[test]
    fn zero_config_uses_retention_and_limit_defaults() {
        let cfg = Config::default();
        let (keep, max_age, log_age) = cfg.job_retention();
        assert_eq!(keep, super::super::DEFAULT_JOB_KEEP);
        assert_eq!(max_age, super::super::DEFAULT_JOB_MAX_AGE);
        assert_eq!(log_age, super::super::DEFAULT_JOB_LOG_MAX_AGE);
        let (rate, burst, share) = cfg.tmdb_limits();
        assert_eq!(rate, super::super::DEFAULT_TMDB_RATE as f64);
        assert_eq!(burst, super::super::DEFAULT_TMDB_BURST);
        assert_eq!(share, 0.8);
    }

    #[test]
    fn hardware_decode_and_prefer_default_to_a_real_choice() {
        for (key, want) in [
            ("MOSS_HWACCEL_DECODE", "off"),
            ("MOSS_HWACCEL_PREFER", "efficiency"),
        ] {
            let s = lookup_setting(key).unwrap_or_else(|| panic!("{key}: no such setting"));
            assert_eq!(s.default, want);
            assert!(s.options.iter().any(|o| o == want));
            assert!(!s.options.iter().any(|o| o.is_empty()));
            // A value stored when the blank choice still existed keeps loading,
            // as the default.
            assert_eq!(s.parse("").unwrap(), SettingValue::Text(want.to_string()));
        }
    }
}
