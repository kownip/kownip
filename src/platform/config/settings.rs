//! The KOWNIP_* settings registry and the three-layer resolution (stored, then
//! environment, then default). Port of `internal/platform/config/settings.go`.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use crate::timestamp::Duration;

use super::{config_value, secret_configured, Config, Error};
use crate::platform::secrets::Secret;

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
    /// When something repeats: an interval such as `6h` or a cron schedule
    /// such as `0 3 * * *`.
    Schedule,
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
            SettingType::Schedule => "schedule",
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
    /// A secret set through the settings API and stored in the database.
    Stored,
    /// Set through the settings API and kept in the settings file.
    File,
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
            Source::File => "file",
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

/// One KOWNIP_* setting. The registry is the single list the settings API renders,
/// so adding a setting here adds it to the screen without a client release.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Setting {
    /// The environment variable name, derived from `name` by [`env_name`].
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
    /// Whether moss reads it once at start, so a change applies after a
    /// restart.
    pub startup: bool,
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
    /// Whether a schedule setting may be `manual`, meaning never on its own.
    pub allow_manual: bool,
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

/// The environment variable name of a setting: `KOWNIP_` plus the dotted
/// registry name without its `admin.settings.` prefix, upper-cased, dots as
/// underscores. `admin.settings.playback.link_ttl` gives
/// `KOWNIP_PLAYBACK_LINK_TTL`. A secret also reads `<name>_FILE`.
pub fn env_name(name: &str) -> String {
    let short = name.strip_prefix("admin.settings.").unwrap_or(name);
    format!("KOWNIP_{}", short.to_ascii_uppercase().replace('.', "_"))
}

fn setting(
    name: &str,
    label: &str,
    page: &str,
    setting_type: SettingType,
    description: &str,
) -> Setting {
    Setting {
        key: env_name(name),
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

    fn allow_manual(mut self) -> Setting {
        self.allow_manual = true;
        self
    }

    fn writable(mut self) -> Setting {
        self.writable = true;
        self
    }

    fn startup(mut self) -> Setting {
        self.startup = true;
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
            "admin.settings.server.http_addr",
            "Listen address",
            "server",
            SettingType::Str,
            "The address the server listens on.",
        )
        .default_value("127.0.0.1:8080")
        .advanced(),
        setting(
            "admin.settings.server.data_dir",
            "Data directory",
            "server",
            SettingType::Path,
            "The directory for the database, artwork and transcoded segments.",
        )
        .default_value("data")
        .advanced(),
        setting(
            "admin.settings.server.config",
            "Settings file",
            "server",
            SettingType::Path,
            "The file that holds the settings changed in the admin portal; defaults to <data dir>/settings.toml.",
        )
        .advanced(),
        setting(
            "admin.settings.server.web_dir",
            "Web app directory",
            "server",
            SettingType::Path,
            "The built web app to serve at /app/. Empty serves no web app. Set at start-up only.",
        )
        .startup()
        .writable()
        .default_value("")
        .advanced(),
        setting(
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
            "admin.settings.server.db_dsn",
            "Database connection",
            "server",
            SettingType::Str,
            "The database connection string; defaults to <data dir>/moss.db for SQLite.",
        )
        .advanced(),
        setting(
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
            "admin.settings.server.log_dir",
            "Log folder",
            "server",
            SettingType::Path,
            "The folder for the text log moss.log (10 MB per file, 5 files); defaults to <data dir>/logs. Set in the environment only.",
        )
        .advanced(),
        setting(
            "admin.settings.logs.stderr",
            "Log to stderr",
            "logs",
            SettingType::Enum,
            "Whether log lines also go to stderr, for docker logs and journald.",
        )
        .default_value("true")
        .options(&["true", "false"])
        .advanced()
        .writable(),
        setting(
            "admin.settings.logs.max_size_mb",
            "Stored log size",
            "logs",
            SettingType::Integer,
            "The largest size of the stored log (logs.db) in MB. Over it, the oldest rows are deleted, lowest priority first. Job logs have their own limits and do not count.",
        )
        .default_value("256")
        .min(1)
        .advanced()
        .writable(),
        setting(
            "admin.settings.logs.max_age_low",
            "Debug log age",
            "logs",
            SettingType::Duration,
            "Debug rows older than this are deleted from the stored log.",
        )
        .default_value("48h0m0s")
        .advanced()
        .writable(),
        setting(
            "admin.settings.logs.max_age_normal",
            "Normal log age",
            "logs",
            SettingType::Duration,
            "Normal-priority rows and request lines older than this are deleted from the stored log.",
        )
        .default_value("336h0m0s")
        .advanced()
        .writable(),
        setting(
            "admin.settings.logs.max_age_high",
            "Warning log age",
            "logs",
            SettingType::Duration,
            "Warnings, errors and panics older than this are deleted from the stored log.",
        )
        .default_value("2160h0m0s")
        .advanced()
        .writable(),
        setting(
            "admin.settings.logs.debug_until",
            "Debug logging until",
            "logs",
            SettingType::Str,
            "Debug lines go to the stored log and moss.log until this time (RFC 3339). A duration such as 1h means that long from now. Empty turns it off; it turns off by itself when the time passes.",
        )
        .default_value("")
        .writable(),
        setting(
            "admin.settings.transcode.segment_duration_ms",
            "Segment length",
            "transcode",
            SettingType::Integer,
            "The transcoded segment length in milliseconds; 0 uses vod's default.",
        )
        .startup()
        .writable()
        .default_value("0")
        .advanced(),
        setting(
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
            "admin.settings.playback.subtitle_default_language",
            "Default subtitle language",
            "playback",
            SettingType::Str,
            "ISO 639-1 language for subtitles when a playback request does not choose; none for no language. A request's own languages win.",
        )
        .default_value("none")
        .writable(),
        setting(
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
            "admin.settings.playback.audio_default_language",
            "Default audio language",
            "playback",
            SettingType::Str,
            "ISO 639-1 language for audio when a playback request names none; none for no language. A request's own languages win.",
        )
        .default_value("none")
        .writable(),
        setting(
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
            "admin.settings.playback.media_cache_bytes",
            "Media cache size",
            "playback",
            SettingType::Integer,
            "The memory, in bytes, that kownip may use to keep media files ready between requests. When it is full, the files used least recently go first. A file that alone needs more is still played, and is the only one kept. Default 1 GiB (1073741824). Applies after a restart.",
        )
        .startup()
        .writable()
        .default_value("1073741824")
        .min(1)
        .advanced(),
        setting(
            "admin.settings.server.name",
            "Server name",
            "server",
            SettingType::Str,
            "The name of this server, shown on the admin dashboard. Empty for no name.",
        )
        .default_value("")
        .writable(),
        setting(
            "admin.settings.server.public_url",
            "Public URL",
            "server",
            SettingType::Str,
            "The address people use to reach this server, such as https://media.example.com. Passkeys and signing in to other apps need an https address with a host name (or localhost); an IP address cannot have passkeys. Empty for none. A change applies at once.",
        )
        .writable()
        .default_value(""),
        setting(
            "admin.settings.server.trusted_proxies",
            "Trusted proxies",
            "server",
            SettingType::Str,
            "IP addresses or ranges (CIDR), one per line. The default trusts this computer (127.0.0.1 and ::1).",
        )
        .default_value(crate::platform::http::client_addr::DEFAULT_TRUSTED_PROXIES)
        .writable(),
        setting(
            "admin.settings.server.tls",
            "HTTPS",
            "server",
            SettingType::Enum,
            "Serve HTTPS and HTTP/2 on a port of its own, with your certificate. The HTTP port stays on. Browsers show a warning, and passkeys do not work, when the browser does not trust the certificate. Applies after a restart.",
        )
        .startup()
        .writable()
        .default_value("false")
        .options(&["true", "false"]),
        setting(
            "admin.settings.server.tls_port",
            "HTTPS port",
            "server",
            SettingType::Integer,
            "The port HTTPS uses. It must differ from the HTTP port. Applies after a restart.",
        )
        .startup()
        .writable()
        .default_value("8443")
        .min(1)
        .max(65535),
        setting(
            "admin.settings.server.tls_cert",
            "Certificate file",
            "server",
            SettingType::Path,
            "The full path of the certificate, a PEM file with the server's certificate first and the intermediate ones after it. kownip reads a renewed file within a minute. A new path applies after a restart.",
        )
        .startup()
        .writable()
        .default_value(""),
        setting(
            "admin.settings.server.tls_key",
            "Private key file",
            "server",
            SettingType::Path,
            "The full path of the certificate's private key, a PEM file without a password. kownip reads a renewed file within a minute. A new path applies after a restart.",
        )
        .startup()
        .writable()
        .default_value(""),
        setting(
            "admin.settings.server.tls_redirect",
            "Send HTTP to HTTPS",
            "server",
            SettingType::Enum,
            "Answer requests on the HTTP port with a redirect to HTTPS. This computer and trusted proxies still use HTTP. Other apps with an http:// link to this server need a certificate they trust, or a new https:// link. File links (/x/, as in .strm files) stay on HTTP. While HTTPS is on, WebDAV (/dav) on the HTTP port is refused (403) with or without this setting, but a client that sends its WebDAV credentials before it is asked (rclone, Finder with saved credentials) has already sent them over HTTP when it gets the 403: change its address to https. A trusted proxy on another computer reaches this server over plain HTTP. No effect on redirects while HTTPS is off. Applies after a restart.",
        )
        .startup()
        .writable()
        .default_value("false")
        .options(&["true", "false"]),
        setting(
            "admin.settings.metrics.token",
            "Metrics token",
            "server",
            SettingType::Secret,
            "A Prometheus server on another computer sends this token to read /metrics. Leave empty to allow only admins and this computer.",
        )
        .writable(),
        setting(
            "admin.settings.server.timezone",
            "Server time zone",
            "server",
            SettingType::Str,
            "The time zone cron schedules run in, as an IANA name such as Europe/London or America/New_York. Empty uses the host's zone.",
        )
        .default_value(crate::schedule::host_zone().name())
        .writable(),
        setting(
            "admin.settings.libraries.default_scan_schedule",
            "Default scan schedule for new libraries",
            "libraries",
            SettingType::Schedule,
            "When a new library is scanned automatically: every so often (30m, 6h) or on a cron schedule such as 0 3 * * *; manual means only when asked. Libraries that already exist keep their own schedule.",
        )
        .default_value("manual")
        .allow_manual()
        .writable(),
        setting(
            "admin.settings.media.dir",
            "Media folder",
            "libraries",
            SettingType::Path,
            "The folder the folder browser opens at when you add a library, such as /media in a container. Empty opens at /. Set it to an absolute path to a folder that exists.",
        )
        .default_value("")
        .writable(),
        setting(
            "admin.settings.metadata.language",
            "Metadata language",
            "metadata",
            SettingType::Str,
            "The language titles and overviews are fetched in, as a BCP 47 tag such as en-US. Both metadata servers use it; TVDB gets the matching three-letter code. Read at start; restart to change it.",
        )
        .startup()
        .writable()
        .default_value("en-US"),
        setting(
            "admin.settings.metadata.country",
            "Metadata country",
            "metadata",
            SettingType::Str,
            "The ISO 3166-1 country whose content rating titles are shown with, on either metadata server. Read at start; restart to change it.",
        )
        .startup()
        .writable()
        .default_value("US"),
        setting(
            "admin.settings.transcode.ffmpeg_path",
            "ffmpeg binary",
            "transcode",
            SettingType::Path,
            "The ffmpeg binary. Unset, kownip uses the ffmpeg on PATH; set it empty to disable transcoding.",
        )
        .startup()
        .writable()
        .default_value("")
        .advanced(),
        setting(
            "admin.settings.transcode.work_dir",
            "Transcode work directory",
            "transcode",
            SettingType::Path,
            "Where vod keeps transcoded segments; defaults to <data dir>/transcode. vod owns the contents. Applies at the next restart.",
        )
        .writable(),
        setting(
            "admin.settings.transcode.cache_bytes",
            "Segment cache size",
            "transcode",
            SettingType::Integer,
            "The finished-segment cache size in bytes; 0 uses vod's default.",
        )
        .startup()
        .writable()
        .default_value("0")
        .min(0)
        .advanced(),
        setting(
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
            "admin.settings.transcode.hwaccel",
            "Hardware encoding",
            "transcode",
            SettingType::Enum,
            "The GPU backend streams are encoded with; none turns hardware encoding off. The admin portal offers the backends vod's startup probe found usable (nvenc, amf, rkmpp and v4l2m2m are experimental). Applies to streams that start afterwards.",
        )
        .default_value("none")
        .options(&[
            "none",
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
            "admin.settings.metadata.changes_schedule",
            "Metadata change check schedule",
            "metadata",
            SettingType::Schedule,
            "When kownip asks the metadata provider which titles changed and refreshes them: every so often (6h) or on a cron schedule such as 0 3 * * *, in the server time zone. An interval also runs at start when it is overdue; a missed cron time is skipped.",
        )
        .default_value("24h0m0s")
        .writable(),
        setting(
            "admin.settings.metadata.sweep_schedule",
            "Stored title data sweep schedule",
            "metadata",
            SettingType::Schedule,
            "When kownip checks stored provider data for titles that are stale or gone: every so often (24h) or on a cron schedule such as 0 4 * * *, in the server time zone. An interval first runs a minute after start.",
        )
        .default_value("24h0m0s")
        .advanced()
        .writable(),
        setting("admin.settings.metadata.stills", "Episode stills", "metadata", SettingType::Enum, "Full-size episode stills, shown in episode details. off keeps only the small ones.")
            .default_value("all").options(&["all", "off"]).advanced().writable(),
        setting("admin.settings.metadata.stills_max_size", "Episode still size limit", "metadata", SettingType::Integer, "The most space full-size stills may use, in GB. The least recently viewed go first. 0 means no limit.")
            .default_value("0").advanced().writable(),
        setting("admin.settings.metadata.stills_max_age", "Episode still age limit", "metadata", SettingType::Duration, "Full-size stills not viewed for this long are deleted, and downloaded again when someone opens them. 0 means keep them.")
            .default_value("0s").advanced().writable(),
        setting("admin.settings.metadata.episodes_without_files", "Episodes without files", "metadata", SettingType::Enum, "keep lists every episode the provider knows, also the ones you do not have, and shows them as missing. off lists only the episodes that have a file, and switching to off deletes the details, stills and credits of the others.")
            .default_value("keep").options(&["keep", "off"]).writable(),
        setting(
            "admin.settings.jobs.prune_schedule",
            "Job history prune schedule",
            "jobs",
            SettingType::Schedule,
            "When kownip deletes finished jobs, tasks and log lines that are past the history limits: every so often (1h) or on a cron schedule such as 30 * * * *, in the server time zone.",
        )
        .default_value("1h0m0s")
        .advanced()
        .writable(),
        setting(
            "admin.settings.segments.detect",
            "Intro and credits detection",
            "jobs",
            SettingType::Enum,
            "Find intros and credits in episodes from their own audio and picture, so players can offer Skip intro and Skip credits. Files are read only in the quiet hours and never while someone is watching. Applies after a restart.",
        )
        .startup()
        .writable()
        .default_value("true")
        .options(&["true", "false"]),
        setting(
            "admin.settings.segments.quiet_hours",
            "Detection quiet hours",
            "jobs",
            SettingType::Str,
            "When intro and credits detection may read files, as HH:MM-HH:MM in the server time zone, for example 01:00-06:00 or 23:00-07:00. Empty means any time. Applies after a restart.",
        )
        .startup()
        .writable()
        .default_value(""),
        setting(
            "admin.settings.segments.schedule",
            "Detection schedule",
            "jobs",
            SettingType::Schedule,
            "How often kownip looks for episodes to detect intros and credits in: every so often (6h) or on a cron schedule such as 0 2 * * *, in the server time zone. Applies after a restart.",
        )
        .default_value("6h0m0s")
        .startup()
        .advanced()
        .writable(),
        setting(
            "admin.settings.segments.new_anytime",
            "Detect new episodes right away",
            "jobs",
            SettingType::Enum,
            "Read the season of a newly added episode right away, outside the quiet hours, so its Skip intro button is there soon. Never while someone is watching. Applies after a restart.",
        )
        .startup()
        .writable()
        .default_value("true")
        .options(&["true", "false"]),
        setting(
            "admin.settings.segments.introdb",
            "IntroDB intros and credits",
            "jobs",
            SettingType::Enum,
            "Import intro and credits times from the IntroDB daily export (introdb.app, ODbL). kownip downloads one file a day and sends nothing about your library. Detection and admin edits come first; IntroDB times are used only where they fit the file. Applies after a restart.",
        )
        .startup()
        .writable()
        .default_value("false")
        .options(&["true", "false"]),
        setting(
            "admin.settings.segments.theintrodb",
            "TheIntroDB intros and credits",
            "jobs",
            SettingType::Enum,
            "Ask TheIntroDB (theintrodb.org) for intro and credits times. kownip sends the TMDB id, season, episode and file duration of each episode and movie in scope, so the service sees which titles you have. At most 20 requests per 10 seconds; answers are kept for 7 days (no data) or 30 days. Applies after a restart.",
        )
        .startup()
        .writable()
        .default_value("false")
        .options(&["true", "false"]),
        setting(
            "admin.settings.segments.aniskip",
            "AniSkip openings and endings",
            "jobs",
            SettingType::Enum,
            "Ask AniSkip (aniskip.com) for anime opening and ending times. kownip sends the MyAnimeList id and episode number, so the service sees which titles you have. Only episodes with a MyAnimeList id are asked. Applies after a restart.",
        )
        .startup()
        .writable()
        .default_value("false")
        .options(&["true", "false"]),
        setting(
            "admin.settings.segments.trust_community",
            "Skip detection where community times fit",
            "jobs",
            SettingType::Enum,
            "Read only three episodes per season where a community source already has intro and credits times that fit the files, to check its intros; read the whole season if they do not match. A movie with community credits is not read. Saves reads on slow storage; detection checks every file when this is off. Detect now always reads. Applies after a restart.",
        )
        .startup()
        .writable()
        .default_value("false")
        .options(&["true", "false"]),
        setting(
            "admin.settings.segments.credits_model",
            "Credits model file",
            "jobs",
            SettingType::Path,
            "Path to a credits model file. With a model, kownip finds credits that have no shared music, and the credits of movies. Empty means no model. Applies after a restart.",
        )
        .startup()
        .advanced()
        .writable(),
        setting(
            "admin.settings.metadata.tmdb_rate",
            "TMDB requests per second",
            "metadata",
            SettingType::Integer,
            "Requests per second kownip sends to TMDB, for searches and background lookups together.",
        )
        .default_value("40")
        .min(1)
        .advanced()
        .writable(),
        setting(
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
            "admin.settings.accounts.session_ttl",
            "Session idle lifetime",
            "accounts",
            SettingType::Duration,
            "How long a sign-in session lasts without activity; activity renews it.",
        )
        .startup()
        .writable()
        .default_value("720h0m0s")
        .advanced(),
        setting(
            "admin.settings.accounts.session_max_age",
            "Session maximum age",
            "accounts",
            SettingType::Duration,
            "The longest a sign-in session lasts, counted from sign-in, however active.",
        )
        .startup()
        .writable()
        .default_value("2160h0m0s")
        .advanced(),
        setting(
            "admin.settings.accounts.cookie_secure",
            "Secure sign-in cookie",
            "accounts",
            SettingType::Enum,
            "Whether the sign-in cookie of the HTTP port is marked Secure. Set true when a proxy in front of kownip serves HTTPS. The cookie of kownip's own HTTPS port is always Secure.",
        )
        .startup()
        .writable()
        .default_value("false")
        .options(&["true", "false"])
        .advanced(),
        setting(
            "admin.settings.accounts.signin_methods",
            "Sign-in methods",
            "accounts",
            SettingType::Enum,
            "How people sign in: both (password or passkey), password (passkeys are off and none can be added; saved passkeys are kept), or passkey (password sign-in is refused). Passkeys need a public URL with a host name (https, or localhost). While they cannot work, passwords stay on. One-time sign-in codes work in every mode. You can choose passkey only after you add a passkey to your own account. A change applies at once.",
        )
        .writable()
        .default_value("both")
        .options(&["both", "password", "passkey"]),
        setting(
            "admin.settings.signin.artwork",
            "Sign-in artwork",
            "accounts",
            SettingType::Enum,
            "The picture beside the sign-in form: forest (a photo that ships with kownip) or posters (up to 5 posters from your libraries, picked again every hour). Posters are shown to people who are not signed in. A library with fewer than 3 posters shows the forest photo. A change applies at once.",
        )
        .writable()
        .default_value("forest")
        .options(&["forest", "posters"]),
        setting(
            "admin.settings.metadata.provider",
            "Metadata server",
            "metadata",
            SettingType::Enum,
            "Where titles are matched and described: tmdb for movies and series from TMDB; tvdb for both from TVDB; hybrid for movies from TMDB and series from TVDB. A server that has no key is skipped, never replaced by the other one. A change applies to the next refresh; titles already described keep their metadata until refreshed.",
        )
        .default_value("tmdb")
        .options(&["tmdb", "tvdb", "hybrid"])
        .writable(),
        setting(
            "admin.settings.metadata.tmdb_api_key",
            "TMDB API key",
            "metadata",
            SettingType::Secret,
            "Your own TMDB API key (v3 key or v4 read token). Without one, kownip uses its built-in key when it has one; with neither, TMDB lookups are skipped. The key is never shown again after it is saved.",
        )
        .writable(),
        setting(
            "admin.settings.metadata.tvdb_api_key",
            "TVDB API key",
            "metadata",
            SettingType::Secret,
            "Your TVDB v4 project API key. Needed when TVDB is the metadata server for series; without it TVDB lookups are skipped. The key is never shown again after it is saved.",
        )
        .writable(),
        setting(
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
            "admin.settings.search.metadata_max_age",
            "Provider data lifetime",
            "search",
            SettingType::Duration,
            "How long stored provider metadata is kept before it is fetched again, or deleted when no library holds it. TMDB allows at most 6 months (4320h); longer values are capped.",
        )
        .default_value("3600h0m0s")
        .writable(),
        setting(
            "admin.settings.search.metadata_max_size",
            "Provider data size limit",
            "search",
            SettingType::Integer,
            "The most space the images of stored provider data no library holds may use, in GB. The least recently used titles go first. 0 means no limit.",
        )
        .default_value("0")
        .min(0)
        .writable(),
        setting(
            "admin.settings.search.alias_languages",
            "Searchable title languages",
            "search",
            SettingType::Str,
            "Comma-separated ISO 639-1 languages whose translated titles are searchable, besides each title's original language. Reindex search to apply it to existing titles.",
        )
        .default_value("en")
        .writable(),
        setting(
            "admin.settings.search.alias_countries",
            "Searchable alternative-title countries",
            "search",
            SettingType::Str,
            "Comma-separated ISO 3166-1 countries whose alternative titles are searchable. Reindex search to apply it to existing titles.",
        )
        .default_value("US")
        .writable(),
        setting(
            "admin.settings.acquisition.require_approval",
            "Requests need approval",
            "acquisition",
            SettingType::Enum,
            "Whether a request from a user who is not an administrator waits for an administrator to approve it before kownip searches; an administrator's request never waits.",
        )
        .default_value("true")
        .options(&["true", "false"])
        .writable(),
        setting(
            "admin.settings.export.strm.enabled",
            "Write .strm files",
            "export",
            SettingType::Enum,
            "Whether kownip writes a .strm file for each library file into the export folder, so a media server such as Jellyfin, Emby or Kodi can play it through kownip. Turning it off leaves the folder as it is.",
        )
        .default_value("false")
        .options(&["true", "false"])
        .writable(),
        setting(
            "admin.settings.export.strm.dir",
            "Export folder",
            "export",
            SettingType::Path,
            "The absolute folder the .strm files go in. It must not be inside a library folder or the data folder, and no library folder may be inside it. kownip only writes into an empty folder or one it made; changing it leaves the old folder as it is.",
        )
        .writable(),
        setting(
            "admin.settings.export.strm.key",
            "Access key",
            "export",
            SettingType::Str,
            "The id of the access key whose URLs the .strm files hold. The files show what the key's user may see; revoking the key stops every file.",
        )
        .writable(),
        setting(
            "admin.settings.export.strm.base_url",
            "Export base URL",
            "export",
            SettingType::Str,
            "The URL the .strm files start with, as the media server reaches kownip. Empty uses the public URL.",
        )
        .writable(),
        setting(
            "admin.settings.export.strm.files",
            "Files to export",
            "export",
            SettingType::Enum,
            "on_demand writes a .strm only for files kownip streams on demand (Usenet, torrents); add the library folder and the export folder to one media server library. all writes one for every file, for a media server that cannot reach kownip's disks.",
        )
        .default_value("on_demand")
        .options(&["on_demand", "all"])
        .writable(),
        setting(
            "admin.settings.export.webdav.enabled",
            "WebDAV share",
            "export",
            SettingType::Enum,
            "Whether kownip serves the libraries as a read-only WebDAV share at <public URL>/dav/library/, for video players and file managers. Sign in with any user name and an access key's secret as the password; the share shows what the key's user may see. Use it over HTTPS only: over plain HTTP the secret crosses the network readable. Off, /dav/ does not exist.",
        )
        .default_value("false")
        .options(&["true", "false"])
        .writable(),
        setting(
            "admin.settings.export.nfs.enabled",
            "NFS export",
            "export",
            SettingType::Enum,
            "Whether kownip serves the libraries as a read-only NFSv3 export on 127.0.0.1, for a mount on this machine. It shows what the mount key's user may see. Turning it on needs a mount key; turning it off stops the listener and every connection at once.",
        )
        .default_value("false")
        .options(&["true", "false"])
        .writable(),
        setting(
            "admin.settings.export.nfs.port",
            "NFS port",
            "export",
            SettingType::Integer,
            "The port on 127.0.0.1 the NFS export listens on; the mount protocol uses the same port. A change moves the listener at once.",
        )
        .default_value("11111")
        .min(1)
        .max(65535)
        .writable(),
        setting(
            "admin.settings.export.mount.key",
            "Mount key",
            "export",
            SettingType::Str,
            "The id of the access key whose user's libraries the NFS export and the library mount show. Revoking the key empties both.",
        )
        .writable(),
        setting(
            "admin.settings.export.mount.path",
            "Mount the library at",
            "export",
            SettingType::Path,
            "An absolute folder on this machine where kownip mounts the libraries read-only, such as a kownip folder in your home folder (/Users/<you>/kownip), so other apps (Plex, Jellyfin, a file manager) read them as files. It needs a mount key; on macOS it also needs the NFS export on, and on Linux a build with FUSE support. The folder must belong to the user kownip runs as, or be creatable in a folder that user owns (so not under /Volumes); it must be empty, and not inside a library folder or the data folder. kownip keeps the mount healthy and unmounts it when it stops. Empty mounts nothing.",
        )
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
        if self.key == super::LOGS_DEBUG_UNTIL {
            return parse_debug_until(&self.key, raw);
        }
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
                // For a duration, `min` counts seconds.
                if self.min > 0 && d.nanos() / 1_000_000_000 < self.min {
                    return Err(Error::msg(format!(
                        "{} must be at least {} seconds",
                        self.key, self.min
                    )));
                }
                Ok(SettingValue::Text(d.to_string()))
            }
            SettingType::Schedule => {
                let schedule =
                    crate::schedule::Schedule::parse(raw, self.allow_manual).map_err(Error::msg)?;
                Ok(SettingValue::Text(schedule.text()))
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
            SettingType::Str if self.key == "KOWNIP_SERVER_TIMEZONE" => {
                // Empty means the host's zone.
                if !raw.trim().is_empty() {
                    crate::schedule::parse_zone(raw).map_err(Error::msg)?;
                }
                Ok(SettingValue::Text(raw.trim().to_string()))
            }
            SettingType::Str if self.key == "KOWNIP_SERVER_PUBLIC_URL" => {
                if raw.trim().is_empty() {
                    return Ok(SettingValue::Text(String::new()));
                }
                super::publicurl::PublicUrl::parse(raw)
                    .map(|u| SettingValue::Text(u.as_str()))
                    .map_err(|e| Error::msg(format!("KOWNIP_SERVER_PUBLIC_URL {e}")))
            }
            SettingType::Str if self.key == "KOWNIP_SERVER_TRUSTED_PROXIES" => {
                crate::platform::http::client_addr::parse_list(raw)
                    .map(|nets| {
                        SettingValue::Text(crate::platform::http::client_addr::format_list(&nets))
                    })
                    .map_err(|e| Error::msg(format!("KOWNIP_SERVER_TRUSTED_PROXIES: {e}")))
            }
            SettingType::Str if self.key == "KOWNIP_EXPORT_STRM_BASE_URL" => {
                if raw.trim().is_empty() {
                    return Ok(SettingValue::Text(String::new()));
                }
                super::publicurl::PublicUrl::parse(raw)
                    .map(|u| SettingValue::Text(u.as_str()))
                    .map_err(|e| Error::msg(format!("KOWNIP_EXPORT_STRM_BASE_URL {e}")))
            }
            SettingType::Str
                if self.key == "KOWNIP_EXPORT_STRM_KEY"
                    || self.key == "KOWNIP_EXPORT_MOUNT_KEY" =>
            {
                Ok(SettingValue::Text(raw.trim().to_string()))
            }
            SettingType::Path
                if self.key == "KOWNIP_EXPORT_STRM_DIR"
                    || self.key == "KOWNIP_EXPORT_MOUNT_PATH"
                    || self.key == crate::platform::tls::CERT
                    || self.key == crate::platform::tls::KEY =>
            {
                let dir = raw.trim();
                if !dir.is_empty() && !std::path::Path::new(dir).is_absolute() {
                    return Err(Error::msg(format!("{} must be an absolute path", self.key)));
                }
                Ok(SettingValue::Text(dir.to_string()))
            }
            SettingType::Str | SettingType::Path => Ok(SettingValue::Text(raw.to_string())),
            SettingType::Secret if self.writable => parse_secret(&self.key, raw),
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

/// Reads the debug logging window: empty for off, an RFC 3339 time in UTC, or
/// a duration from now. The canonical value is the RFC 3339 time, so a stored
/// duration does not restart the window at each boot.
fn parse_debug_until(key: &str, raw: &str) -> Result<SettingValue, Error> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(SettingValue::Text(String::new()));
    }
    if let Some(at) = crate::timestamp::Timestamp::parse_rfc3339(raw) {
        return Ok(SettingValue::Text(at.rfc3339()));
    }
    match Duration::parse(raw) {
        Ok(d) if d.nanos() > 0 => Ok(SettingValue::Text(
            crate::timestamp::Timestamp::now().add(d).rfc3339(),
        )),
        _ => Err(Error::msg(format!(
            "{key} must be empty, a UTC time such as 2026-01-02T15:04:05Z or a duration such as 1h"
        ))),
    }
}

/// The longest secret a writable secret setting accepts.
const MAX_SECRET_LEN: usize = 512;

/// Validates a secret written through the settings API and returns it trimmed.
/// Errors name the key and the rule, never the value.
fn parse_secret(key: &str, raw: &str) -> Result<SettingValue, Error> {
    let value = raw.trim();
    if value.is_empty() {
        return Err(Error::msg(format!(
            "{key} must not be empty; reset it with null instead"
        )));
    }
    if value.len() > MAX_SECRET_LEN {
        return Err(Error::msg(format!(
            "{key} must be at most {MAX_SECRET_LEN} characters"
        )));
    }
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(Error::msg(format!(
            "{key} must not contain spaces or control characters"
        )));
    }
    Ok(SettingValue::Text(value.to_string()))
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
            // A stored secret beats the environment and the built-in default.
            if s.writable && stored.get(&s.key).is_some_and(|raw| !raw.is_empty()) {
                resolved.set = true;
                resolved.source = Source::Stored;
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
                resolved.source = Source::File;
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

pub(super) fn apply_value(cfg: &mut Config, key: &str, v: &SettingValue) {
    let text = v.text();
    let int = v.integer();
    match key {
        "KOWNIP_SEARCH_ONLINE_FOR_USERS" => cfg.search_online_users_denied = text != "true",
        "KOWNIP_SEARCH_ONLINE_PER_MINUTE" => cfg.search_online_per_minute = int,
        "KOWNIP_SEARCH_ALIAS_LANGUAGES" => cfg.search_alias_languages = text.to_string(),
        "KOWNIP_SEARCH_METADATA_MAX_AGE" => {
            // parse already checked it
            cfg.title_metadata_max_age = Duration::parse(text).unwrap_or_default();
        }
        "KOWNIP_SEARCH_METADATA_MAX_SIZE" => cfg.title_metadata_max_size = int,
        "KOWNIP_SEARCH_ALIAS_COUNTRIES" => cfg.search_alias_countries = text.to_string(),
        "KOWNIP_ACQUISITION_REQUIRE_APPROVAL" => cfg.acquisition_approval_off = text != "true",
        "KOWNIP_SERVER_LOG_LEVEL" => cfg.log_level = text.to_string(),
        "KOWNIP_LOGS_STDERR" => cfg.logs_stderr = text == "true",
        "KOWNIP_LOGS_MAX_SIZE_MB" => cfg.logs_max_size_mb = int,
        "KOWNIP_LOGS_MAX_AGE_LOW" => {
            cfg.logs_max_age_low = Duration::parse(text).unwrap_or_default();
        }
        "KOWNIP_LOGS_MAX_AGE_NORMAL" => {
            cfg.logs_max_age_normal = Duration::parse(text).unwrap_or_default();
        }
        "KOWNIP_LOGS_MAX_AGE_HIGH" => {
            cfg.logs_max_age_high = Duration::parse(text).unwrap_or_default();
        }
        super::LOGS_DEBUG_UNTIL => cfg.logs_debug_until = text.to_string(),
        "KOWNIP_METADATA_PROVIDER" => cfg.metadata_provider = text.to_string(),
        "KOWNIP_METADATA_TMDB_API_KEY" => cfg.tmdb_api_key = Secret::new(text),
        "KOWNIP_METADATA_TVDB_API_KEY" => cfg.tvdb_api_key = Secret::new(text),
        "KOWNIP_METRICS_TOKEN" => cfg.metrics_token = Secret::new(text),
        "KOWNIP_TRANSCODE_MAX_STREAMS" => cfg.transcode_max_streams = int,
        "KOWNIP_JOBS_KEEP" => cfg.job_keep = int,
        "KOWNIP_JOBS_MAX_AGE" => {
            cfg.job_max_age = Duration::parse(text).unwrap_or_default();
        }
        "KOWNIP_JOBS_LOG_MAX_AGE" => {
            cfg.job_log_max_age = Duration::parse(text).unwrap_or_default();
        }
        "KOWNIP_METADATA_TMDB_RATE" => cfg.tmdb_rate = int,
        "KOWNIP_METADATA_TMDB_BURST" => cfg.tmdb_burst = int,
        "KOWNIP_METADATA_TMDB_TASK_SHARE" => cfg.tmdb_task_share = int,
        "KOWNIP_JOBS_WORKERS" => cfg.task_workers = int,
        "KOWNIP_JOBS_DISK_SLOTS" => cfg.task_disk_slots = int,
        "KOWNIP_JOBS_CPU_SLOTS" => cfg.task_cpu_slots = int,
        "KOWNIP_JOBS_TMDB_SLOTS" => cfg.task_tmdb_slots = int,
        "KOWNIP_JOBS_AGE_AFTER" => {
            let mut d = Duration::parse(text).unwrap_or_default();
            if d.nanos() == 0 {
                d = super::DEFAULT_TASK_AGE_AFTER;
            }
            cfg.task_age_after = d;
        }
        "KOWNIP_TRANSCODE_MAX_CONCURRENT" => cfg.transcode_max_concurrent = int,
        "KOWNIP_TRANSCODE_WORK_DIR" => cfg.transcode_work_dir = text.to_string(),
        "KOWNIP_TRANSCODE_HWACCEL" => cfg.hw_accel = text.to_string(),
        "KOWNIP_TRANSCODE_HWACCEL_DEVICE" => cfg.hw_accel_device = text.to_string(),
        "KOWNIP_TRANSCODE_HWACCEL_DECODE" => cfg.hw_accel_decode = text.to_string(),
        "KOWNIP_TRANSCODE_HWACCEL_MAX_SESSIONS" => cfg.hw_accel_max_sessions = int,
        "KOWNIP_TRANSCODE_HWACCEL_PREFER" => cfg.hw_accel_prefer = text.to_string(),
        "KOWNIP_PLAYBACK_LINK_TTL" => {
            let mut d = Duration::parse(text).unwrap_or_default();
            if d.nanos() == 0 {
                d = super::DEFAULT_PLAYBACK_LINK_TTL;
            }
            cfg.playback_link_ttl = d;
        }
        "KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_LANGUAGE" => {
            cfg.subtitle_default_language = text.to_string()
        }
        "KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_MODE" => cfg.subtitle_default_mode = text.to_string(),
        "KOWNIP_PLAYBACK_AUDIO_DEFAULT_LANGUAGE" => cfg.audio_default_language = text.to_string(),
        "KOWNIP_PLAYBACK_AUDIO_USE_DEFAULT_TRACK" => cfg.audio_use_default_track = text == "true",
        "KOWNIP_PLAYBACK_RESUME_MIN_PERCENT" => cfg.resume_min_percent = int,
        "KOWNIP_PLAYBACK_RESUME_MAX_PERCENT" => cfg.resume_max_percent = int,
        "KOWNIP_SERVER_WEB_DIR" => cfg.web_dir = text.to_string(),
        "KOWNIP_TRANSCODE_SEGMENT_DURATION_MS" => cfg.segment_duration_ms = int.max(0) as u64,
        "KOWNIP_METADATA_LANGUAGE" => cfg.metadata_language = text.to_string(),
        "KOWNIP_METADATA_COUNTRY" => cfg.metadata_country = text.to_string(),
        "KOWNIP_TRANSCODE_FFMPEG_PATH" => {
            cfg.ffmpeg_path = text.to_string();
            cfg.ffmpeg_explicit = !text.is_empty();
        }
        "KOWNIP_TRANSCODE_CACHE_BYTES" => cfg.transcode_cache_bytes = int,
        "KOWNIP_PLAYBACK_MEDIA_CACHE_BYTES" => cfg.media_cache_bytes = int,
        "KOWNIP_ACCOUNTS_SESSION_TTL" => {
            let mut d = Duration::parse(text).unwrap_or_default();
            if d.nanos() == 0 {
                d = super::DEFAULT_AUTH_SESSION_TTL;
            }
            cfg.auth_session_ttl = d;
        }
        "KOWNIP_ACCOUNTS_SESSION_MAX_AGE" => {
            let mut d = Duration::parse(text).unwrap_or_default();
            if d.nanos() == 0 {
                d = super::DEFAULT_AUTH_SESSION_MAX_AGE;
            }
            cfg.auth_session_max_age = d;
        }
        "KOWNIP_ACCOUNTS_COOKIE_SECURE" => cfg.cookie_secure = text == "true",
        "KOWNIP_ACCOUNTS_SIGNIN_METHODS" => {
            cfg.signin_methods = super::SigninMethods::parse(text).unwrap_or_default()
        }
        "KOWNIP_SIGNIN_ARTWORK" => {
            cfg.signin_artwork = super::SigninArtwork::parse(text).unwrap_or_default()
        }
        "KOWNIP_SERVER_NAME" => cfg.server_name = text.to_string(),
        "KOWNIP_SERVER_PUBLIC_URL" => cfg.public_url = text.to_string(),
        "KOWNIP_SERVER_TRUSTED_PROXIES" => cfg.trusted_proxies = text.to_string(),
        "KOWNIP_SERVER_TLS" => cfg.tls = text == "true",
        "KOWNIP_SERVER_TLS_PORT" => {
            cfg.tls_port = u16::try_from(int).unwrap_or(crate::platform::tls::DEFAULT_PORT)
        }
        "KOWNIP_SERVER_TLS_CERT" => cfg.tls_cert = text.to_string(),
        "KOWNIP_SERVER_TLS_KEY" => cfg.tls_key = text.to_string(),
        "KOWNIP_SERVER_TLS_REDIRECT" => cfg.tls_redirect = text == "true",
        "KOWNIP_LIBRARIES_DEFAULT_SCAN_SCHEDULE" => cfg.library_scan_schedule = text.to_string(),
        "KOWNIP_MEDIA_DIR" => cfg.media_dir = text.to_string(),
        "KOWNIP_EXPORT_STRM_ENABLED" => cfg.export_strm_enabled = text == "true",
        "KOWNIP_EXPORT_STRM_DIR" => cfg.export_strm_dir = text.to_string(),
        "KOWNIP_EXPORT_STRM_KEY" => cfg.export_strm_key = text.to_string(),
        "KOWNIP_EXPORT_STRM_BASE_URL" => cfg.export_strm_base_url = text.to_string(),
        "KOWNIP_EXPORT_STRM_FILES" => cfg.export_strm_files = text.to_string(),
        "KOWNIP_EXPORT_WEBDAV_ENABLED" => cfg.export_webdav_enabled = text == "true",
        "KOWNIP_EXPORT_NFS_ENABLED" => cfg.export_nfs_enabled = text == "true",
        "KOWNIP_EXPORT_NFS_PORT" => {
            cfg.export_nfs_port = u16::try_from(int).unwrap_or(crate::export::nfs::DEFAULT_PORT)
        }
        "KOWNIP_EXPORT_MOUNT_KEY" => cfg.export_mount_key = text.to_string(),
        "KOWNIP_EXPORT_MOUNT_PATH" => cfg.export_mount_path = text.to_string(),
        "KOWNIP_METADATA_CHANGES_SCHEDULE" => cfg.metadata_changes_schedule = text.to_string(),
        "KOWNIP_METADATA_SWEEP_SCHEDULE" => cfg.metadata_sweep_schedule = text.to_string(),
        "KOWNIP_METADATA_STILLS" => cfg.metadata_stills = text.to_string(),
        "KOWNIP_METADATA_STILLS_MAX_SIZE" => cfg.metadata_stills_max_size = int,
        "KOWNIP_METADATA_STILLS_MAX_AGE" => {
            cfg.metadata_stills_max_age = Duration::parse(text).unwrap_or_default()
        }
        "KOWNIP_METADATA_EPISODES_WITHOUT_FILES" => {
            cfg.metadata_episodes_without_files = text.to_string()
        }
        "KOWNIP_JOBS_PRUNE_SCHEDULE" => cfg.jobs_prune_schedule = text.to_string(),
        "KOWNIP_SEGMENTS_DETECT" => cfg.segments_detect_off = text == "false",
        "KOWNIP_SEGMENTS_QUIET_HOURS" => cfg.segments_quiet_hours = text.to_string(),
        "KOWNIP_SEGMENTS_SCHEDULE" => cfg.segments_schedule = text.to_string(),
        "KOWNIP_SEGMENTS_NEW_ANYTIME" => cfg.segments_new_off = text == "false",
        "KOWNIP_SEGMENTS_INTRODB" => cfg.segments_introdb = text == "true",
        "KOWNIP_SEGMENTS_THEINTRODB" => cfg.segments_theintrodb = text == "true",
        "KOWNIP_SEGMENTS_ANISKIP" => cfg.segments_aniskip = text == "true",
        "KOWNIP_SEGMENTS_TRUST_COMMUNITY" => cfg.segments_trust_community = text == "true",
        "KOWNIP_SEGMENTS_CREDITS_MODEL" => cfg.segments_credits_model = text.to_string(),
        "KOWNIP_SERVER_TIMEZONE" => cfg.timezone = text.to_string(),
        _ => {}
    }
}

/// Maps the zero duration to its effective value. [`Config`] treats a zero link
/// TTL as "use the default", so the settings screen reports the value the
/// process really uses.
fn normalize_value(r: &mut Resolved) {
    if r.key() == "KOWNIP_PLAYBACK_LINK_TTL" && r.value.text() == "0s" {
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
    fn env_names_derive_from_the_dotted_name_and_never_collide() {
        assert_eq!(
            env_name("admin.settings.playback.link_ttl"),
            "KOWNIP_PLAYBACK_LINK_TTL"
        );
        assert_eq!(env_name("server.http_addr"), "KOWNIP_SERVER_HTTP_ADDR");
        let all = settings();
        let mut keys = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        for s in &all {
            assert_eq!(s.key, env_name(&s.name), "{} is not derived", s.name);
            assert!(s.name.starts_with("admin.settings."), "{}", s.name);
            assert!(s.key.starts_with("KOWNIP_"), "{}", s.key);
            assert!(names.insert(s.name.clone()), "duplicate name {}", s.name);
            // `a.b_c` and `a_b.c` would both give `A_B_C`.
            assert!(keys.insert(s.key.clone()), "{} collides", s.key);
        }
        // A secret's `_FILE` form must not be another setting's name.
        for s in all.iter().filter(|s| s.setting_type == SettingType::Secret) {
            assert!(!keys.contains(&format!("{}_FILE", s.key)));
        }
    }

    /// Every `KOWNIP_*` name written in the source is a registry name (or its
    /// `_FILE` form) or one of the few variables that are not settings, so a
    /// hand-written name cannot drift from the registry, and none is left under
    /// the old prefix.
    #[test]
    fn source_names_match_the_registry() {
        const OTHER: &[&str] = &[
            "KOWNIP",
            "KOWNIP_ACCOUNTS_SESSION_DROP",
            "KOWNIP_ACCOUNTS_SESSION_IDLE",
            "KOWNIP_BENCH_ROUNDS",
            "KOWNIP_BOGUS",
            "KOWNIP_BUILD_VERSION",
            "KOWNIP_BUNDLED_TMDB_KEY",
            // The prefix the .strm export settings share.
            "KOWNIP_EXPORT_STRM",
            // The prefix the NFS export settings share.
            "KOWNIP_EXPORT_NFS",
            "KOWNIP_METADATA_TMDB_BASE_URL",
            "KOWNIP_METADATA_TVDB_BASE_URL",
            "KOWNIP_SEARCH",
            "KOWNIP_SEARCH_LATENCY",
            "KOWNIP_LOGS",
            "KOWNIP_TEST_CORPUS",
            "KOWNIP_TEST_GO_MIGRATED_DB",
            "KOWNIP_TEST_GO_OPENAPI_JSON",
            "KOWNIP_TEST_MOUNT_CHILD",
            "KOWNIP_TEST_NFS_BIG",
            "KOWNIP_TEST_NFS_PROBE",
            "KOWNIP_TEST_POSTGRES_DSN",
            "KOWNIP_TEST_TMDB_KEY",
        ];
        let known: std::collections::HashSet<String> =
            settings().into_iter().map(|s| s.key).collect();
        let old_prefix = ["MOSS", "_"].concat();
        let mut stack = vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut bad = Vec::new();
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).expect("read src").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).expect("read source");
                // The one-time import of the old table names the old keys.
                let legacy = path.ends_with("admin/settings/file.rs")
                    || path.ends_with("admin/settings/file/tests.rs");
                if !legacy && text.contains(&old_prefix) {
                    bad.push(format!("{}: old prefix", path.display()));
                }
                let mut rest = text.as_str();
                while let Some(at) = rest.find("KOWNIP_") {
                    let tail = &rest[at..];
                    let len = tail
                        .find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
                        .unwrap_or(tail.len());
                    let name = tail[..len].trim_end_matches('_');
                    let base = name.strip_suffix("_FILE").unwrap_or(name);
                    if !known.contains(name) && !known.contains(base) && !OTHER.contains(&name) {
                        bad.push(format!("{}: {name}", path.display()));
                    }
                    rest = &tail[len.max(1)..];
                }
            }
        }
        assert!(bad.is_empty(), "names not in the registry: {bad:#?}");
    }

    #[test]
    fn registry_covers_config() {
        let want = [
            "KOWNIP_SERVER_HTTP_ADDR",
            "KOWNIP_SERVER_DATA_DIR",
            "KOWNIP_SERVER_CONFIG",
            "KOWNIP_SERVER_WEB_DIR",
            "KOWNIP_SERVER_DB_DRIVER",
            "KOWNIP_SERVER_DB_DSN",
            "KOWNIP_SERVER_LOG_LEVEL",
            "KOWNIP_SERVER_LOG_DIR",
            "KOWNIP_LOGS_STDERR",
            "KOWNIP_LOGS_MAX_SIZE_MB",
            "KOWNIP_LOGS_MAX_AGE_LOW",
            "KOWNIP_LOGS_MAX_AGE_NORMAL",
            "KOWNIP_LOGS_MAX_AGE_HIGH",
            "KOWNIP_LOGS_DEBUG_UNTIL",
            "KOWNIP_TRANSCODE_SEGMENT_DURATION_MS",
            "KOWNIP_PLAYBACK_LINK_TTL",
            "KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_LANGUAGE",
            "KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_MODE",
            "KOWNIP_PLAYBACK_AUDIO_DEFAULT_LANGUAGE",
            "KOWNIP_PLAYBACK_AUDIO_USE_DEFAULT_TRACK",
            "KOWNIP_PLAYBACK_RESUME_MIN_PERCENT",
            "KOWNIP_PLAYBACK_RESUME_MAX_PERCENT",
            "KOWNIP_PLAYBACK_MEDIA_CACHE_BYTES",
            "KOWNIP_SERVER_NAME",
            "KOWNIP_SERVER_PUBLIC_URL",
            "KOWNIP_SERVER_TRUSTED_PROXIES",
            "KOWNIP_SERVER_TLS",
            "KOWNIP_SERVER_TLS_PORT",
            "KOWNIP_SERVER_TLS_CERT",
            "KOWNIP_SERVER_TLS_KEY",
            "KOWNIP_SERVER_TLS_REDIRECT",
            "KOWNIP_METRICS_TOKEN",
            "KOWNIP_SERVER_TIMEZONE",
            "KOWNIP_LIBRARIES_DEFAULT_SCAN_SCHEDULE",
            "KOWNIP_MEDIA_DIR",
            "KOWNIP_METADATA_LANGUAGE",
            "KOWNIP_METADATA_COUNTRY",
            "KOWNIP_TRANSCODE_FFMPEG_PATH",
            "KOWNIP_TRANSCODE_WORK_DIR",
            "KOWNIP_TRANSCODE_CACHE_BYTES",
            "KOWNIP_TRANSCODE_MAX_CONCURRENT",
            "KOWNIP_TRANSCODE_HWACCEL",
            "KOWNIP_TRANSCODE_HWACCEL_DEVICE",
            "KOWNIP_TRANSCODE_HWACCEL_DECODE",
            "KOWNIP_TRANSCODE_HWACCEL_MAX_SESSIONS",
            "KOWNIP_TRANSCODE_HWACCEL_PREFER",
            "KOWNIP_TRANSCODE_MAX_STREAMS",
            "KOWNIP_JOBS_WORKERS",
            "KOWNIP_JOBS_DISK_SLOTS",
            "KOWNIP_JOBS_CPU_SLOTS",
            "KOWNIP_JOBS_TMDB_SLOTS",
            "KOWNIP_JOBS_AGE_AFTER",
            "KOWNIP_JOBS_KEEP",
            "KOWNIP_JOBS_MAX_AGE",
            "KOWNIP_JOBS_LOG_MAX_AGE",
            "KOWNIP_METADATA_CHANGES_SCHEDULE",
            "KOWNIP_METADATA_SWEEP_SCHEDULE",
            "KOWNIP_METADATA_STILLS",
            "KOWNIP_METADATA_STILLS_MAX_SIZE",
            "KOWNIP_METADATA_STILLS_MAX_AGE",
            "KOWNIP_METADATA_EPISODES_WITHOUT_FILES",
            "KOWNIP_JOBS_PRUNE_SCHEDULE",
            "KOWNIP_SEGMENTS_DETECT",
            "KOWNIP_SEGMENTS_QUIET_HOURS",
            "KOWNIP_SEGMENTS_SCHEDULE",
            "KOWNIP_SEGMENTS_NEW_ANYTIME",
            "KOWNIP_SEGMENTS_INTRODB",
            "KOWNIP_SEGMENTS_THEINTRODB",
            "KOWNIP_SEGMENTS_ANISKIP",
            "KOWNIP_SEGMENTS_TRUST_COMMUNITY",
            "KOWNIP_SEGMENTS_CREDITS_MODEL",
            "KOWNIP_METADATA_TMDB_RATE",
            "KOWNIP_METADATA_TMDB_BURST",
            "KOWNIP_METADATA_TMDB_TASK_SHARE",
            "KOWNIP_ACCOUNTS_SESSION_TTL",
            "KOWNIP_ACCOUNTS_SESSION_MAX_AGE",
            "KOWNIP_ACCOUNTS_COOKIE_SECURE",
            "KOWNIP_ACCOUNTS_SIGNIN_METHODS",
            "KOWNIP_SIGNIN_ARTWORK",
            "KOWNIP_METADATA_PROVIDER",
            "KOWNIP_METADATA_TMDB_API_KEY",
            "KOWNIP_METADATA_TVDB_API_KEY",
            "KOWNIP_SEARCH_ONLINE_FOR_USERS",
            "KOWNIP_SEARCH_ONLINE_PER_MINUTE",
            "KOWNIP_SEARCH_METADATA_MAX_AGE",
            "KOWNIP_SEARCH_METADATA_MAX_SIZE",
            "KOWNIP_SEARCH_ALIAS_LANGUAGES",
            "KOWNIP_SEARCH_ALIAS_COUNTRIES",
            "KOWNIP_ACQUISITION_REQUIRE_APPROVAL",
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
            "KOWNIP_SERVER_LOG_LEVEL",
            "KOWNIP_TRANSCODE_MAX_STREAMS",
            "KOWNIP_TRANSCODE_MAX_CONCURRENT",
            "KOWNIP_PLAYBACK_LINK_TTL",
            "KOWNIP_JOBS_WORKERS",
            "KOWNIP_JOBS_DISK_SLOTS",
            "KOWNIP_JOBS_CPU_SLOTS",
            "KOWNIP_JOBS_TMDB_SLOTS",
            "KOWNIP_JOBS_AGE_AFTER",
            "KOWNIP_JOBS_KEEP",
            "KOWNIP_JOBS_MAX_AGE",
            "KOWNIP_JOBS_LOG_MAX_AGE",
            "KOWNIP_METADATA_CHANGES_SCHEDULE",
            "KOWNIP_METADATA_SWEEP_SCHEDULE",
            "KOWNIP_METADATA_STILLS",
            "KOWNIP_METADATA_STILLS_MAX_SIZE",
            "KOWNIP_METADATA_STILLS_MAX_AGE",
            "KOWNIP_METADATA_EPISODES_WITHOUT_FILES",
            "KOWNIP_JOBS_PRUNE_SCHEDULE",
            "KOWNIP_METADATA_TMDB_RATE",
            "KOWNIP_METADATA_TMDB_BURST",
            "KOWNIP_METADATA_TMDB_TASK_SHARE",
            "KOWNIP_METADATA_TMDB_API_KEY",
            "KOWNIP_METADATA_TVDB_API_KEY",
            "KOWNIP_SERVER_TRUSTED_PROXIES",
            "KOWNIP_SERVER_TLS",
            "KOWNIP_SERVER_TLS_PORT",
            "KOWNIP_SERVER_TLS_CERT",
            "KOWNIP_SERVER_TLS_KEY",
            "KOWNIP_SERVER_TLS_REDIRECT",
            "KOWNIP_PLAYBACK_MEDIA_CACHE_BYTES",
            "KOWNIP_METRICS_TOKEN",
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
        ] {
            assert!(writable.contains(key), "{key} should be writable");
        }
    }

    #[test]
    fn parses_settings_values() {
        let tests: &[(&str, &str, Option<SettingValue>)] = &[
            ("KOWNIP_JOBS_WORKERS", "0", Some(SettingValue::Integer(0))),
            (
                "KOWNIP_SERVER_PUBLIC_URL",
                "https://Media.Example.com/",
                Some(SettingValue::Text("https://media.example.com".into())),
            ),
            (
                "KOWNIP_SERVER_PUBLIC_URL",
                "",
                Some(SettingValue::Text(String::new())),
            ),
            ("KOWNIP_SERVER_PUBLIC_URL", "ftp://x", None),
            (
                "KOWNIP_SERVER_TRUSTED_PROXIES",
                "10.0.3.100\n127.0.0.0/8,::1",
                Some(SettingValue::Text("10.0.3.100, 127.0.0.0/8, ::1".into())),
            ),
            (
                "KOWNIP_SERVER_TRUSTED_PROXIES",
                "",
                Some(SettingValue::Text(String::new())),
            ),
            ("KOWNIP_SERVER_TRUSTED_PROXIES", "proxy.local", None),
            (
                "KOWNIP_JOBS_DISK_SLOTS",
                "8",
                Some(SettingValue::Integer(8)),
            ),
            ("KOWNIP_JOBS_TMDB_SLOTS", "-1", None),
            (
                "KOWNIP_JOBS_AGE_AFTER",
                "12h",
                Some(SettingValue::Text("12h0m0s".into())),
            ),
            ("KOWNIP_JOBS_AGE_AFTER", "-1h", None),
            (
                "KOWNIP_METADATA_CHANGES_SCHEDULE",
                "6h",
                Some(SettingValue::Text("6h0m0s".into())),
            ),
            ("KOWNIP_METADATA_CHANGES_SCHEDULE", "30s", None),
            (
                "KOWNIP_METADATA_SWEEP_SCHEDULE",
                "0 4 * * *",
                Some(SettingValue::Text("0 4 * * *".into())),
            ),
            ("KOWNIP_JOBS_PRUNE_SCHEDULE", "nonsense", None),
            (
                "KOWNIP_TRANSCODE_MAX_STREAMS",
                "0",
                Some(SettingValue::Integer(0)),
            ),
            ("KOWNIP_TRANSCODE_MAX_STREAMS", "-1", None),
            (
                "KOWNIP_SERVER_LOG_LEVEL",
                "debug",
                Some(SettingValue::Text("debug".into())),
            ),
            ("KOWNIP_SERVER_LOG_LEVEL", "verbose", None),
            (
                "KOWNIP_PLAYBACK_LINK_TTL",
                "90m",
                Some(SettingValue::Text("1h30m0s".into())),
            ),
            ("KOWNIP_PLAYBACK_LINK_TTL", "long", None),
            ("KOWNIP_PLAYBACK_LINK_TTL", "-1h", None),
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
            [("KOWNIP_TRANSCODE_MAX_STREAMS".to_string(), "4".to_string())]
                .into_iter()
                .collect();
        let stored: HashMap<String, String> = [
            ("KOWNIP_TRANSCODE_MAX_STREAMS".to_string(), "3".to_string()),
            ("KOWNIP_SERVER_LOG_LEVEL".to_string(), "debug".to_string()),
        ]
        .into_iter()
        .collect();
        let resolved = resolve(&cfg, &stored, |key| env.get(key).cloned()).unwrap();
        let by_key: HashMap<String, Resolved> = resolved
            .into_iter()
            .map(|r| (r.setting.key.clone(), r))
            .collect();

        let got = &by_key["KOWNIP_TRANSCODE_MAX_STREAMS"];
        assert_eq!(got.source, Source::File);
        assert_eq!(got.value, SettingValue::Integer(3));
        let got = &by_key["KOWNIP_SERVER_LOG_LEVEL"];
        assert_eq!(got.source, Source::File);
        assert_eq!(got.value, SettingValue::Text("debug".into()));
        let got = &by_key["KOWNIP_PLAYBACK_LINK_TTL"];
        assert_eq!(got.source, Source::Default);
        assert_eq!(got.value, SettingValue::Text("6h0m0s".into()));
        assert!(by_key["KOWNIP_TRANSCODE_FFMPEG_PATH"].setting.has_default);
        assert!(!by_key["KOWNIP_SERVER_DB_DSN"].setting.has_default);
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
            "KOWNIP_TRANSCODE_MAX_STREAMS" => Some("4".to_string()),
            "KOWNIP_SERVER_LOG_LEVEL" => Some("warn".to_string()),
            _ => None,
        })
        .unwrap();
        for r in resolved {
            if r.key() == "KOWNIP_TRANSCODE_MAX_STREAMS" {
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
            ("KOWNIP_SERVER_LOG_LEVEL".to_string(), "error".to_string()),
            ("KOWNIP_TRANSCODE_MAX_STREAMS".to_string(), "7".to_string()),
            (
                "KOWNIP_TRANSCODE_MAX_CONCURRENT".to_string(),
                "9".to_string(),
            ),
            ("KOWNIP_PLAYBACK_LINK_TTL".to_string(), "30m".to_string()),
            (
                "KOWNIP_TRANSCODE_WORK_DIR".to_string(),
                "/srv/moss/transcode".to_string(),
            ),
            (
                "KOWNIP_SERVER_HTTP_ADDR".to_string(),
                "ignored:1234".to_string(),
            ),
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
            [("KOWNIP_TRANSCODE_MAX_STREAMS".to_string(), "-1".to_string())]
                .into_iter()
                .collect();
        assert!(apply_stored(&Config::default(), &stored).is_err());
    }

    /// Only the keys moss needs before it can read the file or the database
    /// stay out of the settings file.
    #[test]
    fn only_the_bootstrap_keys_are_read_only() {
        let mut read_only: Vec<String> = settings()
            .into_iter()
            .filter(|s| s.setting_type != SettingType::Secret && !s.writable)
            .map(|s| s.key)
            .collect();
        read_only.sort();
        assert_eq!(
            read_only,
            [
                "KOWNIP_SERVER_CONFIG",
                "KOWNIP_SERVER_DATA_DIR",
                "KOWNIP_SERVER_DB_DRIVER",
                "KOWNIP_SERVER_DB_DSN",
                "KOWNIP_SERVER_HTTP_ADDR",
                "KOWNIP_SERVER_LOG_DIR",
            ]
        );
        for s in settings().iter().filter(|s| s.startup) {
            assert!(s.writable, "{}: a start-up setting is editable", s.key);
        }
        // The public URL applies live, so it is not a start-up setting. The
        // intro and credits settings (detection, new episodes and the three community
        // sources) are read at start, and so is the media cache size.
        assert_eq!(settings().iter().filter(|s| s.startup).count(), 24);
    }

    #[test]
    fn stored_start_up_values_reach_the_config() {
        let stored: HashMap<String, String> = [
            ("KOWNIP_SERVER_WEB_DIR", "/srv/web"),
            ("KOWNIP_TRANSCODE_SEGMENT_DURATION_MS", "2000"),
            ("KOWNIP_METADATA_LANGUAGE", "de-DE"),
            ("KOWNIP_METADATA_COUNTRY", "DE"),
            ("KOWNIP_TRANSCODE_FFMPEG_PATH", "/opt/ffmpeg"),
            ("KOWNIP_TRANSCODE_CACHE_BYTES", "1048576"),
            ("KOWNIP_ACCOUNTS_SESSION_TTL", "1h"),
            ("KOWNIP_ACCOUNTS_SESSION_MAX_AGE", "48h"),
            ("KOWNIP_ACCOUNTS_COOKIE_SECURE", "true"),
            ("KOWNIP_SERVER_PUBLIC_URL", "https://media.example.com"),
            ("KOWNIP_SERVER_TLS", "true"),
            ("KOWNIP_SERVER_TLS_PORT", "9443"),
            ("KOWNIP_SERVER_TLS_CERT", "/etc/ssl/cert.pem"),
            ("KOWNIP_SERVER_TLS_KEY", "/etc/ssl/key.pem"),
            ("KOWNIP_SERVER_TLS_REDIRECT", "true"),
            ("KOWNIP_PLAYBACK_MEDIA_CACHE_BYTES", "536870912"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let got = apply_stored(&Config::default(), &stored).unwrap();
        assert_eq!(got.web_dir, "/srv/web");
        assert_eq!(got.segment_duration_ms, 2000);
        assert_eq!(got.metadata_language, "de-DE");
        assert_eq!(got.metadata_country, "DE");
        assert_eq!(got.ffmpeg_path, "/opt/ffmpeg");
        assert!(got.ffmpeg_explicit);
        assert_eq!(got.transcode_cache_bytes, 1_048_576);
        assert_eq!(got.auth_session_ttl, HOUR);
        assert_eq!(got.auth_session_max_age, 48 * HOUR);
        assert!(got.cookie_secure);
        assert_eq!(got.public_url, "https://media.example.com");
        assert!(got.tls && got.tls_redirect);
        assert_eq!(got.tls_port, 9443);
        assert_eq!(got.tls_cert, "/etc/ssl/cert.pem");
        assert_eq!(got.tls_key, "/etc/ssl/key.pem");
        assert_eq!(got.media_cache_bytes, 512 << 20);
    }

    #[test]
    fn advanced_flags_match_go() {
        let advanced: std::collections::HashSet<&str> = [
            "KOWNIP_SERVER_HTTP_ADDR",
            "KOWNIP_SERVER_DATA_DIR",
            "KOWNIP_SERVER_WEB_DIR",
            "KOWNIP_SERVER_DB_DRIVER",
            "KOWNIP_SERVER_DB_DSN",
            "KOWNIP_SERVER_LOG_LEVEL",
            "KOWNIP_SERVER_LOG_DIR",
            "KOWNIP_LOGS_STDERR",
            "KOWNIP_LOGS_MAX_SIZE_MB",
            "KOWNIP_LOGS_MAX_AGE_LOW",
            "KOWNIP_LOGS_MAX_AGE_NORMAL",
            "KOWNIP_LOGS_MAX_AGE_HIGH",
            "KOWNIP_TRANSCODE_SEGMENT_DURATION_MS",
            "KOWNIP_PLAYBACK_LINK_TTL",
            "KOWNIP_TRANSCODE_FFMPEG_PATH",
            "KOWNIP_TRANSCODE_CACHE_BYTES",
            "KOWNIP_PLAYBACK_MEDIA_CACHE_BYTES",
            "KOWNIP_SERVER_CONFIG",
            "KOWNIP_TRANSCODE_MAX_CONCURRENT",
            "KOWNIP_TRANSCODE_HWACCEL_DEVICE",
            "KOWNIP_TRANSCODE_HWACCEL_DECODE",
            "KOWNIP_TRANSCODE_HWACCEL_MAX_SESSIONS",
            "KOWNIP_TRANSCODE_HWACCEL_PREFER",
            "KOWNIP_ACCOUNTS_SESSION_TTL",
            "KOWNIP_ACCOUNTS_SESSION_MAX_AGE",
            "KOWNIP_ACCOUNTS_COOKIE_SECURE",
            "KOWNIP_JOBS_CPU_SLOTS",
            "KOWNIP_JOBS_TMDB_SLOTS",
            "KOWNIP_JOBS_AGE_AFTER",
            "KOWNIP_JOBS_KEEP",
            "KOWNIP_JOBS_MAX_AGE",
            "KOWNIP_JOBS_LOG_MAX_AGE",
            "KOWNIP_METADATA_SWEEP_SCHEDULE",
            "KOWNIP_METADATA_STILLS",
            "KOWNIP_METADATA_STILLS_MAX_SIZE",
            "KOWNIP_METADATA_STILLS_MAX_AGE",
            "KOWNIP_JOBS_PRUNE_SCHEDULE",
            "KOWNIP_SEGMENTS_SCHEDULE",
            "KOWNIP_SEGMENTS_CREDITS_MODEL",
            "KOWNIP_METADATA_TMDB_RATE",
            "KOWNIP_METADATA_TMDB_BURST",
            "KOWNIP_METADATA_TMDB_TASK_SHARE",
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
            ("KOWNIP_JOBS_KEEP", "50", Some(SettingValue::Integer(50))),
            ("KOWNIP_JOBS_KEEP", "0", None),
            (
                "KOWNIP_JOBS_MAX_AGE",
                "48h",
                Some(SettingValue::Text("48h0m0s".into())),
            ),
            ("KOWNIP_JOBS_MAX_AGE", "-1h", None),
            (
                "KOWNIP_JOBS_LOG_MAX_AGE",
                "12h",
                Some(SettingValue::Text("12h0m0s".into())),
            ),
            (
                "KOWNIP_METADATA_TMDB_RATE",
                "20",
                Some(SettingValue::Integer(20)),
            ),
            ("KOWNIP_METADATA_TMDB_RATE", "0", None),
            (
                "KOWNIP_METADATA_TMDB_BURST",
                "5",
                Some(SettingValue::Integer(5)),
            ),
            (
                "KOWNIP_METADATA_TMDB_TASK_SHARE",
                "100",
                Some(SettingValue::Integer(100)),
            ),
            ("KOWNIP_METADATA_TMDB_TASK_SHARE", "101", None),
            ("KOWNIP_METADATA_TMDB_TASK_SHARE", "0", None),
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
            ("KOWNIP_JOBS_KEEP".to_string(), "10".to_string()),
            ("KOWNIP_JOBS_MAX_AGE".to_string(), "24h".to_string()),
            ("KOWNIP_JOBS_LOG_MAX_AGE".to_string(), "48h".to_string()),
            ("KOWNIP_METADATA_TMDB_RATE".to_string(), "20".to_string()),
            ("KOWNIP_METADATA_TMDB_BURST".to_string(), "30".to_string()),
            (
                "KOWNIP_METADATA_TMDB_TASK_SHARE".to_string(),
                "50".to_string(),
            ),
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
            ("KOWNIP_TRANSCODE_HWACCEL_DECODE", "off"),
            ("KOWNIP_TRANSCODE_HWACCEL_PREFER", "efficiency"),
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

    #[test]
    fn debug_until_takes_a_time_or_a_duration_from_now() {
        let s = lookup_setting("KOWNIP_LOGS_DEBUG_UNTIL").expect("registered");
        assert_eq!(s.parse("").unwrap(), SettingValue::Text(String::new()));
        assert_eq!(
            s.parse("2026-01-02T15:04:05.250Z").unwrap(),
            SettingValue::Text("2026-01-02T15:04:05Z".to_string())
        );
        let before = crate::timestamp::Timestamp::now();
        let value = s.parse("1h").unwrap();
        let at = crate::timestamp::Timestamp::parse_rfc3339(value.text()).expect("a time");
        assert!(at.0 >= before.0 + 3_599_000 && at.0 <= before.0 + 3_601_000);
        for bad in ["soon", "-1h", "2026-01-02T15:04:05+02:00"] {
            assert!(s.parse(bad).is_err(), "{bad}");
        }
    }
}
