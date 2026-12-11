//! The KOWNIP_* settings registry and the three-layer resolution (stored, then
//! environment, then default). Port of `internal/platform/config/settings.go`.

use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use crate::load::{Config, DEFAULT_PLAYBACK_LINK_TTL, DEFAULT_TASK_AGE_AFTER};
use moss_platform::config::{
    env_name, nfs, tls, Error, Resolved, Rule, Setting, SettingType, SettingValue, Settings,
    SigninArtwork, SigninMethods, Source, DEFAULT_AUTH_SESSION_MAX_AGE, DEFAULT_AUTH_SESSION_TTL,
};
use moss_platform::secrets::Secret;
use moss_platform::timestamp::Duration;

/// A type a [`Config`] field is shown and set as.
trait FieldValue: Sized + 'static {
    /// The value as the settings API has it.
    fn show(self) -> SettingValue;
    /// The field value of a checked setting value.
    fn read(value: &SettingValue) -> Self;
}

impl FieldValue for i64 {
    fn show(self) -> SettingValue {
        SettingValue::Integer(self)
    }
    fn read(value: &SettingValue) -> i64 {
        value.integer()
    }
}

impl FieldValue for String {
    fn show(self) -> SettingValue {
        SettingValue::Text(self)
    }
    fn read(value: &SettingValue) -> String {
        value.text().to_string()
    }
}

impl FieldValue for bool {
    fn show(self) -> SettingValue {
        SettingValue::Text(self.to_string())
    }
    fn read(value: &SettingValue) -> bool {
        value.text() == "true"
    }
}

impl FieldValue for Duration {
    fn show(self) -> SettingValue {
        SettingValue::Text(self.to_string())
    }
    fn read(value: &SettingValue) -> Duration {
        // Setting::parse already checked it.
        Duration::parse(value.text()).unwrap_or_default()
    }
}

/// Where a setting's value is in [`Config`].
struct Field<V: 'static> {
    get: fn(&Config) -> V,
    /// Only a writable setting has one.
    set: Option<fn(&mut Config, V)>,
}

/// A registry entry's field, whatever its type.
trait Access: Send + Sync {
    /// The value in `cfg`; empty text for a secret.
    fn show(&self, cfg: &Config) -> SettingValue;
    /// Sets the field of a writable setting to a checked value.
    fn apply(&self, cfg: &mut Config, value: &SettingValue);
    /// The secret in `cfg`; an empty one when the setting is not a secret.
    fn secret(&self, cfg: &Config) -> Secret;
}

impl<V: FieldValue> Access for Field<V> {
    fn show(&self, cfg: &Config) -> SettingValue {
        (self.get)(cfg).show()
    }
    fn apply(&self, cfg: &mut Config, value: &SettingValue) {
        if let Some(set) = self.set {
            set(cfg, V::read(value));
        }
    }
    fn secret(&self, _cfg: &Config) -> Secret {
        Secret::default()
    }
}

impl Access for Field<Secret> {
    fn show(&self, _cfg: &Config) -> SettingValue {
        SettingValue::Text(String::new())
    }
    fn apply(&self, cfg: &mut Config, value: &SettingValue) {
        if let Some(set) = self.set {
            set(cfg, Secret::new(value.text()));
        }
    }
    fn secret(&self, cfg: &Config) -> Secret {
        (self.get)(cfg)
    }
}

/// A setting and where its value is in [`Config`].
struct Entry {
    setting: Setting,
    field: Box<dyn Access>,
}

/// An [`Entry`] being described. The getter is an argument and the setter
/// comes with [`Draft::writable`], so a setting that is not wired to [`Config`]
/// does not compile.
struct Draft<V: 'static> {
    setting: Setting,
    field: Field<V>,
}

impl<V> From<Draft<V>> for Entry
where
    Field<V>: Access,
{
    fn from(draft: Draft<V>) -> Entry {
        Entry {
            setting: draft.setting,
            field: Box::new(draft.field),
        }
    }
}

fn draft<V>(
    name: &str,
    label: &str,
    page: &str,
    setting_type: SettingType,
    description: &str,
    get: fn(&Config) -> V,
) -> Draft<V> {
    Draft {
        setting: Setting {
            key: env_name(name),
            name: name.to_string(),
            label: label.to_string(),
            page: page.to_string(),
            setting_type,
            description: description.to_string(),
            ..Setting::default()
        },
        field: Field { get, set: None },
    }
}

/// A text, path, schedule or enum setting.
fn text(
    name: &str,
    label: &str,
    page: &str,
    setting_type: SettingType,
    description: &str,
    get: fn(&Config) -> String,
) -> Draft<String> {
    draft(name, label, page, setting_type, description, get)
}

/// A whole number.
fn int(
    name: &str,
    label: &str,
    page: &str,
    description: &str,
    get: fn(&Config) -> i64,
) -> Draft<i64> {
    draft(name, label, page, SettingType::Integer, description, get)
}

/// An enum of `true` and `false`.
fn flag(
    name: &str,
    label: &str,
    page: &str,
    description: &str,
    get: fn(&Config) -> bool,
) -> Draft<bool> {
    draft(name, label, page, SettingType::Enum, description, get).options(&["true", "false"])
}

/// A duration.
fn duration(
    name: &str,
    label: &str,
    page: &str,
    description: &str,
    get: fn(&Config) -> Duration,
) -> Draft<Duration> {
    draft(name, label, page, SettingType::Duration, description, get)
}

/// A secret.
fn secret(
    name: &str,
    label: &str,
    page: &str,
    description: &str,
    get: fn(&Config) -> Secret,
) -> Draft<Secret> {
    draft(name, label, page, SettingType::Secret, description, get)
}

impl<V> Draft<V> {
    fn default_value(mut self, value: &str) -> Draft<V> {
        self.setting.default = value.to_string();
        self.setting.has_default = true;
        self
    }

    fn allow_manual(mut self) -> Draft<V> {
        self.setting.allow_manual = true;
        self
    }

    fn writable(mut self, set: fn(&mut Config, V)) -> Draft<V> {
        self.setting.writable = true;
        self.field.set = Some(set);
        self
    }

    fn startup(mut self) -> Draft<V> {
        self.setting.startup = true;
        self
    }

    fn advanced(mut self) -> Draft<V> {
        self.setting.advanced = true;
        self
    }

    fn min(mut self, value: i64) -> Draft<V> {
        self.setting.min = value;
        self
    }

    fn max(mut self, value: i64) -> Draft<V> {
        self.setting.max = value;
        self
    }

    fn options(mut self, values: &[&str]) -> Draft<V> {
        self.setting.options = values.iter().map(|v| (*v).to_string()).collect();
        self
    }

    fn empty_means_default(mut self) -> Draft<V> {
        self.setting.empty_means_default = true;
        self
    }

    /// Marks a setting that opens a way into accounts or hands out access, so a
    /// stolen session must not change it.
    fn recent_sign_in(mut self) -> Draft<V> {
        self.setting.recent_sign_in = true;
        self
    }

    fn canonical_dir(mut self) -> Draft<V> {
        self.setting.canonical_dir = true;
        self
    }

    fn rule(mut self, rule: Rule) -> Draft<V> {
        self.setting.rule = rule;
        self
    }
}

/// `d`, or `default` when it is zero.
fn or_default(d: Duration, default: Duration) -> Duration {
    if d.nanos() == 0 {
        default
    } else {
        d
    }
}

macro_rules! entries {
    ($($draft:expr),* $(,)?) => { vec![$(Entry::from($draft)),*] };
}

/// The registry, in display order.
static REGISTRY: LazyLock<Vec<Entry>> = LazyLock::new(|| {
    entries![
        text(
            "admin.settings.server.http_addr",
            "Listen address",
            "server",
            SettingType::Str,
            "The address the server listens on.",
            |c| c.http_addr.clone(),
        )
        .default_value("127.0.0.1:8080")
        .advanced(),
        text(
            "admin.settings.server.data_dir",
            "Data directory",
            "server",
            SettingType::Path,
            "The directory for the database, artwork and transcoded segments.",
            |c| c.data_dir.clone(),
        )
        .default_value("data")
        .advanced(),
        text(
            "admin.settings.server.config",
            "Settings file",
            "server",
            SettingType::Path,
            "The file that holds the settings changed in the admin portal; defaults to <data dir>/settings.toml.",
            |c| c.settings_file.clone(),
        )
        .advanced(),
        text(
            "admin.settings.server.web_dir",
            "Web app directory",
            "server",
            SettingType::Path,
            "The built web app to serve at /app/. Empty serves no web app. Set at start-up only.",
            |c| c.web_dir.clone(),
        )
        .startup()
        // kownip serves the files in it.
        .recent_sign_in()
        .writable(|c, v| c.web_dir = v)
        .default_value("")
        .advanced(),
        text(
            "admin.settings.server.db_driver",
            "Database driver",
            "server",
            SettingType::Enum,
            "The database driver.",
            |c| c.db_driver.clone(),
        )
        .default_value("sqlite")
        .options(&["sqlite", "postgres"])
        .advanced(),
        text(
            "admin.settings.server.db_dsn",
            "Database connection",
            "server",
            SettingType::Str,
            "The database connection string; defaults to <data dir>/moss.db for SQLite.",
            |c| c.db_dsn.clone(),
        )
        .advanced(),
        text(
            "admin.settings.server.log_level",
            "Log level",
            "server",
            SettingType::Enum,
            "The process log level.",
            |c| c.log_level.clone(),
        )
        .default_value("info")
        .options(&["debug", "info", "warn", "error"])
        .advanced()
        .writable(|c, v| c.log_level = v),
        text(
            "admin.settings.server.log_dir",
            "Log folder",
            "server",
            SettingType::Path,
            "The folder for the text log moss.log (10 MB per file, 5 files); defaults to <data dir>/logs. Set in the environment only.",
            |c| c.log_dir.clone(),
        )
        .advanced(),
        flag(
            "admin.settings.logs.stderr",
            "Log to stderr",
            "logs",
            "Whether log lines also go to stderr, for docker logs and journald.",
            |c| c.logs_stderr,
        )
        .default_value("true")
        .advanced()
        .writable(|c, v| c.logs_stderr = v),
        int(
            "admin.settings.logs.max_size_mb",
            "Stored log size",
            "logs",
            "The largest size of the stored log (logs.db) in MB. Over it, the oldest rows are deleted, lowest priority first. Job logs have their own limits and do not count.",
            |c| c.logs_max_size_mb,
        )
        .default_value("256")
        .min(1)
        .advanced()
        .writable(|c, v| c.logs_max_size_mb = v),
        duration(
            "admin.settings.logs.max_age_low",
            "Debug log age",
            "logs",
            "Debug rows older than this are deleted from the stored log.",
            |c| c.logs_max_age_low,
        )
        .default_value("48h0m0s")
        .advanced()
        .writable(|c, v| c.logs_max_age_low = v),
        duration(
            "admin.settings.logs.max_age_normal",
            "Normal log age",
            "logs",
            "Normal-priority rows and request lines older than this are deleted from the stored log.",
            |c| c.logs_max_age_normal,
        )
        .default_value("336h0m0s")
        .advanced()
        .writable(|c, v| c.logs_max_age_normal = v),
        duration(
            "admin.settings.logs.max_age_high",
            "Warning log age",
            "logs",
            "Warnings, errors and panics older than this are deleted from the stored log.",
            |c| c.logs_max_age_high,
        )
        .default_value("2160h0m0s")
        .advanced()
        .writable(|c, v| c.logs_max_age_high = v),
        text(
            "admin.settings.logs.debug_until",
            "Debug logging until",
            "logs",
            SettingType::Str,
            "Debug lines go to the stored log and moss.log until this time (RFC 3339). A duration such as 1h means that long from now. Empty turns it off; it turns off by itself when the time passes.",
            |c| c.logs_debug_until.clone(),
        )
        .rule(Rule::DebugUntil)
        .default_value("")
        .writable(|c, v| c.logs_debug_until = v),
        int(
            "admin.settings.transcode.segment_duration_ms",
            "Segment length",
            "transcode",
            "The transcoded segment length in milliseconds; 0 uses vod's default.",
            |c| c.segment_duration_ms as i64,
        )
        .startup()
        .writable(|c, v| c.segment_duration_ms = v.max(0) as u64)
        .default_value("0")
        .advanced(),
        duration(
            "admin.settings.playback.link_ttl",
            "Playback link lifetime",
            "playback",
            "How long a signed playback link stays valid, as a duration such as 6h.",
            |c| or_default(c.playback_link_ttl, DEFAULT_PLAYBACK_LINK_TTL),
        )
        .default_value("6h")
        .advanced()
        .writable(|c, v| c.playback_link_ttl = or_default(v, DEFAULT_PLAYBACK_LINK_TTL)),
        text(
            "admin.settings.playback.subtitle_default_language",
            "Default subtitle language",
            "playback",
            SettingType::Str,
            "ISO 639-1 language for subtitles when a playback request does not choose; none for no language. A request's own languages win.",
            |c| c.subtitle_default_language.clone(),
        )
        .default_value("none")
        .writable(|c, v| c.subtitle_default_language = v),
        text(
            "admin.settings.playback.subtitle_default_mode",
            "Default subtitle mode",
            "playback",
            SettingType::Enum,
            "When subtitles show by default: off; forced_only for forced subtitles in the audio language; foreign_only when the audio is not in the subtitle language; always. A request's own subtitle_mode wins.",
            |c| c.subtitle_default_mode.clone(),
        )
        .default_value("off")
        .options(&["off", "forced_only", "foreign_only", "always"])
        .writable(|c, v| c.subtitle_default_mode = v),
        text(
            "admin.settings.playback.audio_default_language",
            "Default audio language",
            "playback",
            SettingType::Str,
            "ISO 639-1 language for audio when a playback request names none; none for no language. A request's own languages win.",
            |c| c.audio_default_language.clone(),
        )
        .default_value("none")
        .writable(|c, v| c.audio_default_language = v),
        flag(
            "admin.settings.playback.audio_use_default_track",
            "Use the file's default audio track",
            "playback",
            "When no preferred language matches, take the track the file marks as default (true) or the first audio track (false).",
            |c| c.audio_use_default_track,
        )
        .default_value("true")
        .writable(|c, v| c.audio_use_default_track = v),
        int(
            "admin.settings.playback.resume_min_percent",
            "Resume minimum",
            "playback",
            "A title resumes only when its saved position is at least this percent of its length; 0 resumes any position.",
            |c| c.resume_min_percent,
        )
        .default_value("0")
        .min(0)
        .max(100)
        .writable(|c, v| c.resume_min_percent = v),
        int(
            "admin.settings.playback.resume_max_percent",
            "Watched threshold",
            "playback",
            "A position at or above this percent of the length counts as watched.",
            |c| c.resume_max_percent,
        )
        .default_value("90")
        .min(1)
        .max(100)
        .writable(|c, v| c.resume_max_percent = v),
        int(
            "admin.settings.playback.media_cache_bytes",
            "Media cache size",
            "playback",
            "The memory, in bytes, that kownip may use to keep media files ready between requests. When it is full, the files used least recently go first. A file that alone needs more is still played, and is the only one kept. Default 1 GiB (1073741824). Applies after a restart.",
            |c| c.media_cache_bytes,
        )
        .startup()
        .writable(|c, v| c.media_cache_bytes = v)
        .default_value("1073741824")
        .min(1)
        .advanced(),
        text(
            "admin.settings.server.name",
            "Server name",
            "server",
            SettingType::Str,
            "The name of this server, shown on the admin dashboard. Empty for no name.",
            |c| c.server_name.clone(),
        )
        .default_value("")
        .writable(|c, v| c.server_name = v),
        text(
            "admin.settings.server.public_url",
            "Public URL",
            "server",
            SettingType::Str,
            "The address people use to reach this server, such as https://media.example.com. Passkeys and signing in to other apps need an https address with a host name (or localhost); an IP address cannot have passkeys. Empty for none. A change applies at once.",
            |c| c.public_url.clone(),
        )
        .rule(Rule::PublicUrl)
        // Login code links, the passkey site and the OIDC issuer point at it.
        .recent_sign_in()
        .writable(|c, v| c.public_url = v)
        .default_value(""),
        text(
            "admin.settings.server.trusted_proxies",
            "Trusted proxies",
            "server",
            SettingType::Str,
            "IP addresses or ranges (CIDR), one per line. The default trusts this computer (127.0.0.1 and ::1).",
            |c| c.trusted_proxies.clone(),
        )
        .rule(Rule::ProxyList)
        .default_value(moss_platform::http::client_addr::DEFAULT_TRUSTED_PROXIES)
        // Trusting every address lets a client make up its address and start
        // fresh sign-in limiter counts.
        .recent_sign_in()
        .writable(|c, v| c.trusted_proxies = v),
        flag(
            "admin.settings.server.tls",
            "HTTPS",
            "server",
            "Serve HTTPS and HTTP/2 on a port of its own, with your certificate. The HTTP port stays on. Browsers show a warning, and passkeys do not work, when the browser does not trust the certificate. Applies after a restart.",
            |c| c.tls,
        )
        .startup()
        .writable(|c, v| c.tls = v)
        .default_value("false"),
        int(
            "admin.settings.server.tls_port",
            "HTTPS port",
            "server",
            "The port HTTPS uses. It must differ from the HTTP port. Applies after a restart.",
            |c| i64::from(c.tls_port),
        )
        .startup()
        .writable(|c, v| c.tls_port = u16::try_from(v).unwrap_or(tls::DEFAULT_PORT))
        .default_value("8443")
        .min(1)
        .max(65535),
        text(
            "admin.settings.server.tls_cert",
            "Certificate file",
            "server",
            SettingType::Path,
            "The full path of the certificate, a PEM file with the server's certificate first and the intermediate ones after it. kownip reads a renewed file within a minute. A new path applies after a restart.",
            |c| c.tls_cert.clone(),
        )
        .rule(Rule::AbsolutePath)
        .startup()
        .writable(|c, v| c.tls_cert = v)
        .default_value(""),
        text(
            "admin.settings.server.tls_key",
            "Private key file",
            "server",
            SettingType::Path,
            "The full path of the certificate's private key, a PEM file without a password. kownip reads a renewed file within a minute. A new path applies after a restart.",
            |c| c.tls_key.clone(),
        )
        .rule(Rule::AbsolutePath)
        .startup()
        .writable(|c, v| c.tls_key = v)
        .default_value(""),
        flag(
            "admin.settings.server.tls_redirect",
            "Send HTTP to HTTPS",
            "server",
            "Answer requests on the HTTP port with a redirect to HTTPS. This computer and trusted proxies still use HTTP. Other apps with an http:// link to this server need a certificate they trust, or a new https:// link. File links (/x/, as in .strm files) stay on HTTP. While HTTPS is on, WebDAV (/dav) on the HTTP port is refused (403) with or without this setting, but a client that sends its WebDAV credentials before it is asked (rclone, Finder with saved credentials) has already sent them over HTTP when it gets the 403: change its address to https. A trusted proxy on another computer reaches this server over plain HTTP. No effect on redirects while HTTPS is off. Applies after a restart.",
            |c| c.tls_redirect,
        )
        .startup()
        // It decides whether the session cookie can cross plain HTTP.
        .recent_sign_in()
        .writable(|c, v| c.tls_redirect = v)
        .default_value("false"),
        secret(
            "admin.settings.metrics.token",
            "Metrics token",
            "server",
            "A Prometheus server on another computer sends this token to read /metrics. Leave empty to allow only admins and this computer.",
            |c| c.metrics_token.clone(),
        )
        .writable(|c, v| c.metrics_token = v),
        text(
            "admin.settings.server.timezone",
            "Server time zone",
            "server",
            SettingType::Str,
            "The time zone cron schedules run in, as an IANA name such as Europe/London or America/New_York. Empty uses the host's zone.",
            |c| c.timezone.clone(),
        )
        .rule(Rule::TimeZone)
        .default_value(moss_platform::schedule::host_zone().name())
        .writable(|c, v| c.timezone = v),
        text(
            "admin.settings.libraries.default_scan_schedule",
            "Default scan schedule for new libraries",
            "libraries",
            SettingType::Schedule,
            "When a new library is scanned automatically: every so often (30m, 6h) or on a cron schedule such as 0 3 * * *; manual means only when asked. Libraries that already exist keep their own schedule.",
            |c| c.library_scan_schedule.clone(),
        )
        .default_value("manual")
        .allow_manual()
        .writable(|c, v| c.library_scan_schedule = v),
        text(
            "admin.settings.media.dir",
            "Media folder",
            "libraries",
            SettingType::Path,
            "The folder the folder browser opens at when you add a library, such as /media in a container. Empty opens at /. Set it to an absolute path to a folder that exists.",
            |c| c.media_dir.clone(),
        )
        .default_value("")
        .writable(|c, v| c.media_dir = v),
        text(
            "admin.settings.metadata.language",
            "Metadata language",
            "metadata",
            SettingType::Str,
            "The language titles and overviews are fetched in, as a BCP 47 tag such as en-US. Both metadata servers use it; TVDB gets the matching three-letter code. Read at start; restart to change it.",
            |c| c.metadata_language.clone(),
        )
        .startup()
        .writable(|c, v| c.metadata_language = v)
        .default_value("en-US"),
        text(
            "admin.settings.metadata.country",
            "Metadata country",
            "metadata",
            SettingType::Str,
            "The ISO 3166-1 country whose content rating titles are shown with, on either metadata server. Read at start; restart to change it.",
            |c| c.metadata_country.clone(),
        )
        .startup()
        .writable(|c, v| c.metadata_country = v)
        .default_value("US"),
        text(
            "admin.settings.transcode.ffmpeg_path",
            "ffmpeg binary",
            "transcode",
            SettingType::Path,
            "The ffmpeg binary. Unset, kownip uses the ffmpeg on PATH; set it empty to disable transcoding.",
            |c| c.ffmpeg_path.clone(),
        )
        .startup()
        // kownip runs it.
        .recent_sign_in()
        .writable(|c, v| { c.ffmpeg_explicit = !v.is_empty(); c.ffmpeg_path = v; })
        .default_value("")
        .advanced(),
        text(
            "admin.settings.transcode.work_dir",
            "Transcode work directory",
            "transcode",
            SettingType::Path,
            "Where vod keeps transcoded segments; defaults to <data dir>/transcode. vod owns the contents. Applies at the next restart.",
            |c| c.transcode_work_dir.clone(),
        )
        .writable(|c, v| c.transcode_work_dir = v),
        int(
            "admin.settings.transcode.cache_bytes",
            "Segment cache size",
            "transcode",
            "The finished-segment cache size in bytes; 0 uses vod's default.",
            |c| c.transcode_cache_bytes,
        )
        .startup()
        .writable(|c, v| c.transcode_cache_bytes = v)
        .default_value("0")
        .min(0)
        .advanced(),
        int(
            "admin.settings.transcode.max_concurrent",
            "Concurrent transcodes",
            "transcode",
            "Running ffmpeg processes; 0 means unlimited.",
            |c| c.transcode_max_concurrent,
        )
        .default_value("0")
        .min(0)
        .advanced()
        .writable(|c, v| c.transcode_max_concurrent = v),
        text(
            "admin.settings.transcode.hwaccel",
            "Hardware encoding",
            "transcode",
            SettingType::Enum,
            "The GPU backend streams are encoded with; none turns hardware encoding off. The admin portal offers the backends vod's startup probe found usable (nvenc, amf, rkmpp and v4l2m2m are experimental). Applies to streams that start afterwards.",
            |c| if c.hw_accel.is_empty() { "none".to_string() } else { c.hw_accel.clone() },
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
        .writable(|c, v| c.hw_accel = v),
        text(
            "admin.settings.transcode.hwaccel_device",
            "Hardware device",
            "transcode",
            SettingType::Str,
            "The render node or GPU index, for example /dev/dri/renderD128; empty picks one. A new device is probed again in the background, and applies to streams that start afterwards.",
            |c| c.hw_accel_device.clone(),
        )
        .default_value("")
        .advanced()
        .writable(|c, v| c.hw_accel_device = v),
        text(
            "admin.settings.transcode.hwaccel_decode",
            "Hardware decode",
            "transcode",
            SettingType::Enum,
            "Decode and scale on the GPU as well as encode. Only VideoToolbox does this today. Applies to streams that start afterwards.",
            |c| c.hw_accel_decode.clone(),
        )
        .default_value("off")
        .options(&["on", "off"])
        .advanced()
        .writable(|c, v| c.hw_accel_decode = v)
        .empty_means_default(),
        int(
            "admin.settings.transcode.hwaccel_max_sessions",
            "Hardware sessions",
            "transcode",
            "Concurrent hardware encodes before vod falls back to software; 0 means no limit. Applies to streams that start afterwards.",
            |c| c.hw_accel_max_sessions,
        )
        .default_value("0")
        .min(0)
        .advanced()
        .writable(|c, v| c.hw_accel_max_sessions = v),
        text(
            "admin.settings.transcode.hwaccel_prefer",
            "Prefer hardware",
            "transcode",
            SettingType::Enum,
            "efficiency prefers hardware to save CPU; speed prefers whichever encodes fastest. Applies to streams that start afterwards.",
            |c| c.hw_accel_prefer.clone(),
        )
        .default_value("efficiency")
        .options(&["efficiency", "speed"])
        .advanced()
        .writable(|c, v| c.hw_accel_prefer = v)
        .empty_means_default(),
        int(
            "admin.settings.transcode.max_streams",
            "Transcoded viewers",
            "transcode",
            "Playback viewers admitted to transcoding; 0 means unlimited.",
            |c| c.transcode_max_streams,
        )
        .default_value("0")
        .min(0)
        .writable(|c, v| c.transcode_max_streams = v),
        int(
            "admin.settings.jobs.workers",
            "Task workers",
            "jobs",
            "Background tasks (scan, probe, metadata) that run at once in total; 0 picks max(4, CPU cores).",
            |c| c.task_workers,
        )
        .default_value("0")
        .min(0)
        .writable(|c, v| c.task_workers = v),
        int(
            "admin.settings.jobs.disk_slots",
            "Disk tasks at once",
            "jobs",
            "Background tasks that read files (walk, probe) at once; 0 means 4.",
            |c| c.task_disk_slots,
        )
        .default_value("0")
        .min(0)
        .writable(|c, v| c.task_disk_slots = v),
        int(
            "admin.settings.jobs.cpu_slots",
            "CPU tasks at once",
            "jobs",
            "CPU-heavy background tasks at once; 0 picks max(1, CPU cores / 2).",
            |c| c.task_cpu_slots,
        )
        .default_value("0")
        .min(0)
        .advanced()
        .writable(|c, v| c.task_cpu_slots = v),
        int(
            "admin.settings.jobs.tmdb_slots",
            "Metadata lookups at once",
            "jobs",
            "Background tasks that call the metadata provider at once; 0 means 1.",
            |c| c.task_tmdb_slots,
        )
        .default_value("0")
        .min(0)
        .advanced()
        .writable(|c, v| c.task_tmdb_slots = v),
        duration(
            "admin.settings.jobs.age_after",
            "Background task aging",
            "jobs",
            "How long a background task may wait before it is ordered like normal work, so maintenance cannot starve. 0 means 6h.",
            |c| or_default(c.task_age_after, DEFAULT_TASK_AGE_AFTER),
        )
        .default_value("6h0m0s")
        .advanced()
        .writable(|c, v| c.task_age_after = or_default(v, DEFAULT_TASK_AGE_AFTER)),
        int(
            "admin.settings.jobs.keep",
            "Finished jobs kept",
            "jobs",
            "Newest finished jobs kept in the job history; older ones are deleted with their log.",
            |c| c.job_retention().0,
        )
        .default_value("200")
        .min(1)
        .advanced()
        .writable(|c, v| c.job_keep = v),
        duration(
            "admin.settings.jobs.max_age",
            "Job history age",
            "jobs",
            "A finished job older than this is deleted with its log. 0 means 720h.",
            |c| c.job_retention().1,
        )
        .default_value("720h0m0s")
        .advanced()
        .writable(|c, v| c.job_max_age = v),
        duration(
            "admin.settings.jobs.log_max_age",
            "Job log age",
            "jobs",
            "Job log lines older than this are deleted, and never outlive the job history age. 0 means 168h.",
            // What was set; job_retention applies the cap.
            |c| if c.job_log_max_age.nanos() > 0 { c.job_log_max_age } else { c.job_retention().2 },
        )
        .default_value("168h0m0s")
        .advanced()
        .writable(|c, v| c.job_log_max_age = v),
        text(
            "admin.settings.metadata.changes_schedule",
            "Metadata change check schedule",
            "metadata",
            SettingType::Schedule,
            "When kownip asks the metadata provider which titles changed and refreshes them: every so often (6h) or on a cron schedule such as 0 3 * * *, in the server time zone. An interval also runs at start when it is overdue; a missed cron time is skipped.",
            |c| c.changes_schedule().text(),
        )
        .default_value("24h0m0s")
        .writable(|c, v| c.metadata_changes_schedule = v),
        text(
            "admin.settings.metadata.sweep_schedule",
            "Stored title data sweep schedule",
            "metadata",
            SettingType::Schedule,
            "When kownip checks stored provider data for titles that are stale or gone: every so often (24h) or on a cron schedule such as 0 4 * * *, in the server time zone. An interval first runs a minute after start.",
            |c| c.sweep_schedule().text(),
        )
        .default_value("24h0m0s")
        .advanced()
        .writable(|c, v| c.metadata_sweep_schedule = v),
        text("admin.settings.metadata.stills", "Episode stills", "metadata", SettingType::Enum, "Full-size episode stills, shown in episode details. off keeps only the small ones.",
            |c| c.metadata_stills.clone(),
        )
        .default_value("all").options(&["all", "off"]).advanced().writable(|c, v| c.metadata_stills = v),
        int("admin.settings.metadata.stills_max_size", "Episode still size limit", "metadata", "The most space full-size stills may use, in GB. The least recently viewed go first. 0 means no limit.",
            |c| c.metadata_stills_max_size,
        )
        .default_value("0").advanced().writable(|c, v| c.metadata_stills_max_size = v),
        duration("admin.settings.metadata.stills_max_age", "Episode still age limit", "metadata", "Full-size stills not viewed for this long are deleted, and downloaded again when someone opens them. 0 means keep them.",
            |c| c.metadata_stills_max_age,
        )
        .default_value("0s").advanced().writable(|c, v| c.metadata_stills_max_age = v),
        text("admin.settings.metadata.episodes_without_files", "Episodes without files", "metadata", SettingType::Enum, "keep lists every episode the provider knows, also the ones you do not have, and shows them as missing. off lists only the episodes that have a file, and switching to off deletes the details, stills and credits of the others.",
            |c| c.metadata_episodes_without_files.clone(),
        )
        .default_value("keep").options(&["keep", "off"]).writable(|c, v| c.metadata_episodes_without_files = v),
        text(
            "admin.settings.jobs.prune_schedule",
            "Job history prune schedule",
            "jobs",
            SettingType::Schedule,
            "When kownip deletes finished jobs, tasks and log lines that are past the history limits: every so often (1h) or on a cron schedule such as 30 * * * *, in the server time zone.",
            |c| c.prune_schedule().text(),
        )
        .default_value("1h0m0s")
        .advanced()
        .writable(|c, v| c.jobs_prune_schedule = v),
        flag(
            "admin.settings.segments.detect",
            "Intro and credits detection",
            "jobs",
            "Find intros and credits in episodes from their own audio and picture, so players can offer Skip intro and Skip credits. Files are read only in the quiet hours and never while someone is watching. Applies after a restart.",
            |c| !c.segments_detect_off,
        )
        .startup()
        .writable(|c, v| c.segments_detect_off = !v)
        .default_value("true"),
        text(
            "admin.settings.segments.quiet_hours",
            "Detection quiet hours",
            "jobs",
            SettingType::Str,
            "When intro and credits detection may read files, as HH:MM-HH:MM in the server time zone, for example 01:00-06:00 or 23:00-07:00. Empty means any time. Applies after a restart.",
            |c| c.segments_quiet_hours.clone(),
        )
        .startup()
        .writable(|c, v| c.segments_quiet_hours = v)
        .default_value(""),
        text(
            "admin.settings.segments.schedule",
            "Detection schedule",
            "jobs",
            SettingType::Schedule,
            "How often kownip looks for episodes to detect intros and credits in: every so often (6h) or on a cron schedule such as 0 2 * * *, in the server time zone. Applies after a restart.",
            |c| c.segments_schedule().text(),
        )
        .default_value("6h0m0s")
        .startup()
        .advanced()
        .writable(|c, v| c.segments_schedule = v),
        flag(
            "admin.settings.segments.new_anytime",
            "Detect new episodes right away",
            "jobs",
            "Read the season of a newly added episode right away, outside the quiet hours, so its Skip intro button is there soon. Never while someone is watching. Applies after a restart.",
            |c| !c.segments_new_off,
        )
        .startup()
        .writable(|c, v| c.segments_new_off = !v)
        .default_value("true"),
        flag(
            "admin.settings.segments.introdb",
            "IntroDB intros and credits",
            "jobs",
            "Import intro and credits times from the IntroDB daily export (introdb.app, ODbL). kownip downloads one file a day and sends nothing about your library. Detection and admin edits come first; IntroDB times are used only where they fit the file. Applies after a restart.",
            |c| c.segments_introdb,
        )
        .startup()
        .writable(|c, v| c.segments_introdb = v)
        .default_value("false"),
        flag(
            "admin.settings.segments.theintrodb",
            "TheIntroDB intros and credits",
            "jobs",
            "Ask TheIntroDB (theintrodb.org) for intro and credits times. kownip sends the TMDB id, season, episode and file duration of each episode and movie in scope, so the service sees which titles you have. At most 20 requests per 10 seconds; answers are kept for 7 days (no data) or 30 days. Applies after a restart.",
            |c| c.segments_theintrodb,
        )
        .startup()
        .writable(|c, v| c.segments_theintrodb = v)
        .default_value("false"),
        flag(
            "admin.settings.segments.aniskip",
            "AniSkip openings and endings",
            "jobs",
            "Ask AniSkip (aniskip.com) for anime opening and ending times. kownip sends the MyAnimeList id and episode number, so the service sees which titles you have. Only episodes with a MyAnimeList id are asked. Applies after a restart.",
            |c| c.segments_aniskip,
        )
        .startup()
        .writable(|c, v| c.segments_aniskip = v)
        .default_value("false"),
        flag(
            "admin.settings.segments.trust_community",
            "Skip detection where community times fit",
            "jobs",
            "Read only three episodes per season where a community source already has intro and credits times that fit the files, to check its intros; read the whole season if they do not match. A movie with community credits is not read. Saves reads on slow storage; detection checks every file when this is off. Detect now always reads. Applies after a restart.",
            |c| c.segments_trust_community,
        )
        .startup()
        .writable(|c, v| c.segments_trust_community = v)
        .default_value("false"),
        text(
            "admin.settings.segments.credits_model",
            "Credits model file",
            "jobs",
            SettingType::Path,
            "Path to a credits model file. With a model, kownip finds credits that have no shared music, and the credits of movies. Empty means no model. Applies after a restart.",
            |c| c.segments_credits_model.clone(),
        )
        .startup()
        .advanced()
        .writable(|c, v| c.segments_credits_model = v),
        int(
            "admin.settings.metadata.tmdb_rate",
            "TMDB requests per second",
            "metadata",
            "Requests per second kownip sends to TMDB, for searches and background lookups together.",
            |c| c.tmdb_limits().0 as i64,
        )
        .default_value("40")
        .min(1)
        .advanced()
        .writable(|c, v| c.tmdb_rate = v),
        int(
            "admin.settings.metadata.tmdb_burst",
            "TMDB request burst",
            "metadata",
            "Requests that may go to TMDB at once before the rate limit holds them back.",
            |c| c.tmdb_limits().1,
        )
        .default_value("40")
        .min(1)
        .advanced()
        .writable(|c, v| c.tmdb_burst = v),
        int(
            "admin.settings.metadata.tmdb_task_share",
            "TMDB share for background work",
            "metadata",
            "Percent of the TMDB rate background lookups may use; the rest stays free for searches.",
            |c| (c.tmdb_limits().2 * 100.0 + 0.5) as i64,
        )
        .default_value("80")
        .min(1)
        .max(100)
        .advanced()
        .writable(|c, v| c.tmdb_task_share = v),
        duration(
            "admin.settings.accounts.session_ttl",
            "Session idle lifetime",
            "accounts",
            "How long a sign-in session lasts without activity; activity renews it.",
            |c| or_default(c.auth_session_ttl, DEFAULT_AUTH_SESSION_TTL),
        )
        .startup()
        // It can keep a stolen session alive for years.
        .recent_sign_in()
        .writable(|c, v| c.auth_session_ttl = or_default(v, DEFAULT_AUTH_SESSION_TTL))
        .default_value("720h0m0s")
        .advanced(),
        duration(
            "admin.settings.accounts.session_max_age",
            "Session maximum age",
            "accounts",
            "The longest a sign-in session lasts, counted from sign-in, however active.",
            |c| or_default(c.auth_session_max_age, DEFAULT_AUTH_SESSION_MAX_AGE),
        )
        .startup()
        // It can keep a stolen session alive for years.
        .recent_sign_in()
        .writable(|c, v| c.auth_session_max_age = or_default(v, DEFAULT_AUTH_SESSION_MAX_AGE))
        .default_value("2160h0m0s")
        .advanced(),
        flag(
            "admin.settings.accounts.cookie_secure",
            "Secure sign-in cookie",
            "accounts",
            "Whether the sign-in cookie of the HTTP port is marked Secure. Set true when a proxy in front of kownip serves HTTPS. The cookie of kownip's own HTTPS port is always Secure.",
            |c| c.cookie_secure,
        )
        .startup()
        // It decides whether the session cookie can cross plain HTTP.
        .recent_sign_in()
        .writable(|c, v| c.cookie_secure = v)
        .default_value("false")
        .advanced(),
        text(
            "admin.settings.accounts.signin_methods",
            "Sign-in methods",
            "accounts",
            SettingType::Enum,
            "How people sign in: both (password or passkey), password (passkeys are off and none can be added; saved passkeys are kept), or passkey (password sign-in is refused). Passkeys need a public URL with a host name (https, or localhost). While they cannot work, passwords stay on. One-time sign-in codes work in every mode. You can choose passkey only after you add a passkey to your own account. A change applies at once.",
            |c| c.signin_methods.as_str().to_string(),
        )
        // It can turn password sign-in back on.
        .recent_sign_in()
        .writable(|c, v| c.signin_methods = SigninMethods::parse(&v).unwrap_or_default())
        .default_value("both")
        .options(&["both", "password", "passkey"]),
        text(
            "admin.settings.signin.artwork",
            "Sign-in artwork",
            "accounts",
            SettingType::Enum,
            "The picture beside the sign-in form: forest (a photo that ships with kownip) or posters (up to 5 posters from your libraries, picked again every hour). Posters are shown to people who are not signed in. A library with fewer than 3 posters shows the forest photo. A change applies at once.",
            |c| c.signin_artwork.as_str().to_string(),
        )
        .writable(|c, v| c.signin_artwork = SigninArtwork::parse(&v).unwrap_or_default())
        .default_value("forest")
        .options(&["forest", "posters"]),
        text(
            "admin.settings.metadata.provider",
            "Metadata server",
            "metadata",
            SettingType::Enum,
            "Where titles are matched and described: tmdb for movies and series from TMDB; tvdb for both from TVDB; hybrid for movies from TMDB and series from TVDB. A server that has no key is skipped, never replaced by the other one. A change applies to the next refresh; titles already described keep their metadata until refreshed.",
            |c| c.metadata_provider.clone(),
        )
        .default_value("tmdb")
        .options(&["tmdb", "tvdb", "hybrid"])
        .writable(|c, v| c.metadata_provider = v),
        secret(
            "admin.settings.metadata.tmdb_api_key",
            "TMDB API key",
            "metadata",
            "Your own TMDB API key (v3 key or v4 read token). Without one, kownip uses its built-in key when it has one; with neither, TMDB lookups are skipped. The key is never shown again after it is saved.",
            |c| c.tmdb_api_key.clone(),
        )
        .writable(|c, v| c.tmdb_api_key = v),
        secret(
            "admin.settings.metadata.tvdb_api_key",
            "TVDB API key",
            "metadata",
            "Your TVDB v4 project API key. Needed when TVDB is the metadata server for series; without it TVDB lookups are skipped. The key is never shown again after it is saved.",
            |c| c.tvdb_api_key.clone(),
        )
        .writable(|c, v| c.tvdb_api_key = v),
        flag(
            "admin.settings.search.online_for_users",
            "Online search for users",
            "search",
            "Whether users who are not administrators may search the metadata providers online; administrators always may.",
            |c| !c.search_online_users_denied,
        )
        .default_value("true")
        .writable(|c, v| c.search_online_users_denied = !v),
        int(
            "admin.settings.search.online_per_minute",
            "Online searches per minute",
            "search",
            "Online searches one user may send to the providers per minute; cached answers do not count. 0 means no limit.",
            |c| c.search_online_per_minute,
        )
        .default_value("10")
        .min(0)
        .writable(|c, v| c.search_online_per_minute = v),
        duration(
            "admin.settings.search.metadata_max_age",
            "Provider data lifetime",
            "search",
            "How long stored provider metadata is kept before it is fetched again, or deleted when no library holds it. TMDB allows at most 6 months (4320h); longer values are capped.",
            |c| c.title_metadata_max_age,
        )
        .default_value("3600h0m0s")
        .writable(|c, v| c.title_metadata_max_age = v),
        int(
            "admin.settings.search.metadata_max_size",
            "Provider data size limit",
            "search",
            "The most space the images of stored provider data no library holds may use, in GB. The least recently used titles go first. 0 means no limit.",
            |c| c.title_metadata_max_size,
        )
        .default_value("0")
        .min(0)
        .writable(|c, v| c.title_metadata_max_size = v),
        text(
            "admin.settings.search.alias_languages",
            "Searchable title languages",
            "search",
            SettingType::Str,
            "Comma-separated ISO 639-1 languages whose translated titles are searchable, besides each title's original language. Reindex search to apply it to existing titles.",
            |c| c.search_alias_languages.clone(),
        )
        .default_value("en")
        .writable(|c, v| c.search_alias_languages = v),
        text(
            "admin.settings.search.alias_countries",
            "Searchable alternative-title countries",
            "search",
            SettingType::Str,
            "Comma-separated ISO 3166-1 countries whose alternative titles are searchable. Reindex search to apply it to existing titles.",
            |c| c.search_alias_countries.clone(),
        )
        .default_value("US")
        .writable(|c, v| c.search_alias_countries = v),
        flag(
            "admin.settings.acquisition.enabled",
            "Find and download media",
            "acquisition",
            "Whether kownip finds and downloads new media, or only serves the libraries it has. Applies after a restart.",
            |c| c.acquisition_enabled.unwrap_or(false),
        )
        .default_value("false")
        .startup()
        .writable(|c, v| c.acquisition_enabled = Some(v)),
        flag(
            "admin.settings.acquisition.require_approval",
            "Requests need approval",
            "acquisition",
            "Whether a request from a user who is not an administrator waits for an administrator to approve it before kownip searches; an administrator's request never waits.",
            |c| !c.acquisition_approval_off,
        )
        .default_value("true")
        .writable(|c, v| c.acquisition_approval_off = !v),
        flag(
            "admin.settings.export.strm.enabled",
            "Write .strm files",
            "export",
            "Whether kownip writes a .strm file for each library file into the export folder, so a media server such as Jellyfin, Emby or Kodi can play it through kownip. Turning it off leaves the folder as it is.",
            |c| c.export_strm_enabled,
        )
        .default_value("false")
        .writable(|c, v| c.export_strm_enabled = v),
        text(
            "admin.settings.export.strm.dir",
            "Export folder",
            "export",
            SettingType::Path,
            "The absolute folder the .strm files go in. It must not be inside a library folder or the data folder, and no library folder may be inside it. kownip only writes into an empty folder or one it made; changing it leaves the old folder as it is.",
            |c| c.export_strm_dir.clone(),
        )
        .rule(Rule::AbsolutePath)
        .canonical_dir()
        .writable(|c, v| c.export_strm_dir = v),
        text(
            "admin.settings.export.strm.key",
            "Access key",
            "export",
            SettingType::Str,
            "The id of the access key whose URLs the .strm files hold. The files show what the key's user may see; revoking the key stops every file.",
            |c| c.export_strm_key.clone(),
        )
        .rule(Rule::Trimmed)
        // The files' links carry its access.
        .recent_sign_in()
        .writable(|c, v| c.export_strm_key = v),
        text(
            "admin.settings.export.strm.base_url",
            "Export base URL",
            "export",
            SettingType::Str,
            "The URL the .strm files start with, as the media server reaches kownip. Empty uses the public URL.",
            |c| c.export_strm_base_url.clone(),
        )
        .rule(Rule::PublicUrl)
        // The files' signed links point at it.
        .recent_sign_in()
        .writable(|c, v| c.export_strm_base_url = v),
        text(
            "admin.settings.export.strm.files",
            "Files to export",
            "export",
            SettingType::Enum,
            "on_demand writes a .strm only for files kownip streams on demand (Usenet, torrents); add the library folder and the export folder to one media server library. all writes one for every file, for a media server that cannot reach kownip's disks.",
            |c| c.export_strm_files.clone(),
        )
        .default_value("on_demand")
        .options(&["on_demand", "all"])
        .writable(|c, v| c.export_strm_files = v),
        flag(
            "admin.settings.export.webdav.enabled",
            "WebDAV share",
            "export",
            "Whether kownip serves the libraries as a read-only WebDAV share at <public URL>/dav/library/, for video players and file managers. Sign in with any user name and an access key's secret as the password; the share shows what the key's user may see. Use it over HTTPS only: over plain HTTP the secret crosses the network readable. Off, /dav/ does not exist.",
            |c| c.export_webdav_enabled,
        )
        .default_value("false")
        .writable(|c, v| c.export_webdav_enabled = v),
        flag(
            "admin.settings.export.nfs.enabled",
            "NFS export",
            "export",
            "Whether kownip serves the libraries as a read-only NFSv3 export on 127.0.0.1, for a mount on this machine. It shows what the mount key's user may see. Turning it on needs a mount key; turning it off stops the listener and every connection at once.",
            |c| c.export_nfs_enabled,
        )
        .default_value("false")
        .writable(|c, v| c.export_nfs_enabled = v),
        int(
            "admin.settings.export.nfs.port",
            "NFS port",
            "export",
            "The port on 127.0.0.1 the NFS export listens on; the mount protocol uses the same port. A change moves the listener at once.",
            |c| i64::from(c.export_nfs_port),
        )
        .default_value("11111")
        .min(1)
        .max(65535)
        .writable(|c, v| c.export_nfs_port = u16::try_from(v).unwrap_or(nfs::DEFAULT_PORT)),
        text(
            "admin.settings.export.mount.key",
            "Mount key",
            "export",
            SettingType::Str,
            "The id of the access key whose user's libraries the NFS export and the library mount show. Revoking the key empties both.",
            |c| c.export_mount_key.clone(),
        )
        .rule(Rule::Trimmed)
        .writable(|c, v| c.export_mount_key = v),
        text(
            "admin.settings.export.mount.path",
            "Mount the library at",
            "export",
            SettingType::Path,
            "An absolute folder on this machine where kownip mounts the libraries read-only, such as a kownip folder in your home folder (/Users/<you>/kownip), so other apps (Plex, Jellyfin, a file manager) read them as files. It needs a mount key; on macOS it also needs the NFS export on, and on Linux a build with FUSE support. The folder must belong to the user kownip runs as, or be creatable in a folder that user owns (so not under /Volumes); it must be empty, and not inside a library folder or the data folder. kownip keeps the mount healthy and unmounts it when it stops. Empty mounts nothing.",
            |c| c.export_mount_path.clone(),
        )
        .rule(Rule::AbsolutePath)
        .canonical_dir()
        .writable(|c, v| c.export_mount_path = v),
    ]
});

/// The entry of the environment variable `key`.
fn entry(key: &str) -> Option<&'static Entry> {
    REGISTRY.iter().find(|e| e.setting.key == key)
}

/// The effective text value for a non-secret key.
pub fn config_value(cfg: &Config, key: &str) -> SettingValue {
    entry(key).map_or_else(|| SettingValue::Text(String::new()), |e| e.field.show(cfg))
}

/// The secret `cfg` holds for `key` (the environment, key file or built-in
/// layer), or an empty one for a key that is not a configurable secret.
pub fn secret_value(cfg: &Config, key: &str) -> Secret {
    entry(key).map_or_else(Secret::default, |e| e.field.secret(cfg))
}

/// Sets the field of the writable setting `key` to the checked value `v`.
pub(super) fn apply_value(cfg: &mut Config, key: &str, v: &SettingValue) {
    if let Some(e) = entry(key) {
        e.field.apply(cfg, v);
    }
}

/// Every setting in display order. The caller may modify the returned list
/// without affecting the registry.
pub fn settings() -> Vec<Setting> {
    SETTINGS.clone()
}

/// The list as plain settings.
static SETTINGS: LazyLock<Vec<Setting>> =
    LazyLock::new(|| REGISTRY.iter().map(|e| e.setting.clone()).collect());

/// The registry over the configuration [`crate::load`] built from the
/// environment and defaults.
pub struct Registry {
    cfg: Config,
}

impl Registry {
    /// The registry over `cfg`, which must hold no stored values.
    pub fn new(cfg: Config) -> Registry {
        Registry { cfg }
    }
}

impl Settings for Registry {
    fn all(&self) -> &[Setting] {
        &SETTINGS
    }

    fn resolve(
        &self,
        stored: &HashMap<String, String>,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Vec<Resolved>, Error> {
        resolve(&self.cfg, stored, env)
    }

    fn secret(&self, key: &str) -> Secret {
        secret_value(&self.cfg, key)
    }
}

/// The setting with `key`, which may be its environment variable or its dotted
/// registry name.
pub fn lookup_setting(key: &str) -> Option<Setting> {
    SETTINGS
        .iter()
        .find(|s| s.key == key || s.name == key)
        .cloned()
}

/// Merges the three layers for every setting: a stored value beats the
/// environment and the environment beats the default. `cfg` is the
/// configuration [`crate::load`] built from the environment and defaults;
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
    let mut out = Vec::with_capacity(REGISTRY.len());
    for e in REGISTRY.iter() {
        let s = &e.setting;
        let mut resolved = Resolved {
            setting: s.clone(),
            value: SettingValue::Text(String::new()),
            source: Source::Default,
            set: false,
            restart_required: false,
        };
        if s.setting_type == SettingType::Secret {
            resolved.set = e.field.secret(cfg).is_set();
            resolved.source = Source::Default;
            if env_set(s, &lookup_env) {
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

        resolved.value = e.field.show(cfg);
        resolved.source = Source::Default;
        if env_set(s, &lookup_env) {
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

/// Maps the zero duration to its effective value. [`Config`] treats a zero link
/// TTL as "use the default", so the settings screen reports the value the
/// process really uses.
fn normalize_value(r: &mut Resolved) {
    if r.key() == "KOWNIP_PLAYBACK_LINK_TTL" && r.value.text() == "0s" {
        r.value = SettingValue::Text(DEFAULT_PLAYBACK_LINK_TTL.to_string());
    }
}

/// Whether the environment supplies this setting. An empty variable counts as
/// unset, matching [`crate::load`].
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
    use moss_platform::timestamp::{HOUR, MINUTE};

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
            "KOWNIP_ACQUISITION_ENABLED",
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
            "KOWNIP_ACQUISITION_ENABLED",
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
        // sources) are read at start, and so are the media cache size and acquisition.
        assert_eq!(settings().iter().filter(|s| s.startup).count(), 25);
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
        assert_eq!(keep, crate::load::DEFAULT_JOB_KEEP);
        assert_eq!(max_age, crate::load::DEFAULT_JOB_MAX_AGE);
        assert_eq!(log_age, crate::load::DEFAULT_JOB_LOG_MAX_AGE);
        let (rate, burst, share) = cfg.tmdb_limits();
        assert_eq!(rate, crate::load::DEFAULT_TMDB_RATE as f64);
        assert_eq!(burst, crate::load::DEFAULT_TMDB_BURST);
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
        let before = moss_platform::timestamp::Timestamp::now();
        let value = s.parse("1h").unwrap();
        let at = moss_platform::timestamp::Timestamp::parse_rfc3339(value.text()).expect("a time");
        assert!(at.0 >= before.0 + 3_599_000 && at.0 <= before.0 + 3_601_000);
        for bad in ["soon", "-1h", "2026-01-02T15:04:05+02:00"] {
            assert!(s.parse(bad).is_err(), "{bad}");
        }
    }

    /// A value of the setting that is neither its default nor what an empty
    /// [`Config`] shows.
    fn sample(s: &Setting) -> String {
        match (s.key.as_str(), s.setting_type) {
            (moss_platform::config::LOGS_DEBUG_UNTIL, _) => "2026-01-02T15:04:05Z".to_string(),
            ("KOWNIP_SERVER_TIMEZONE", _) => "Europe/London".to_string(),
            ("KOWNIP_SERVER_PUBLIC_URL" | "KOWNIP_EXPORT_STRM_BASE_URL", _) => {
                "https://media.example.com".to_string()
            }
            ("KOWNIP_SERVER_TRUSTED_PROXIES", _) => "10.0.0.1".to_string(),
            ("KOWNIP_SEGMENTS_QUIET_HOURS", _) => "01:00-06:00".to_string(),
            (_, SettingType::Integer) => "7".to_string(),
            // Longer than every default, so no cap changes another setting.
            (_, SettingType::Duration) => "9000h0m0s".to_string(),
            (_, SettingType::Schedule) => "25h0m0s".to_string(),
            (_, SettingType::Enum) => {
                let shown = config_value(&Config::default(), &s.key);
                s.options
                    .iter()
                    .find(|o| **o != s.default && **o != shown.text())
                    .or_else(|| s.options.iter().find(|o| **o != shown.text()))
                    .expect("an enum has two options")
                    .clone()
            }
            (_, SettingType::Path) => "/sample".to_string(),
            (_, SettingType::Str | SettingType::Secret) => "sample".to_string(),
        }
    }

    /// What every setting shows in `cfg`, secrets included.
    fn shown(cfg: &Config) -> HashMap<String, (SettingValue, String)> {
        settings()
            .into_iter()
            .map(|s| {
                let secret = secret_value(cfg, &s.key).reveal().to_string();
                (s.key.clone(), (config_value(cfg, &s.key), secret))
            })
            .collect()
    }

    /// What `s` shows once it is set to [`sample`].
    fn sample_shown(s: &Setting) -> (SettingValue, String) {
        if s.setting_type == SettingType::Secret {
            (SettingValue::Text(String::new()), sample(s))
        } else {
            let value = s.parse(&sample(s));
            (
                value.unwrap_or_else(|e| panic!("{}: {e}", s.key)),
                String::new(),
            )
        }
    }

    /// An environment that sets one variable.
    struct OneVar(String, String);

    impl crate::Env for OneVar {
        fn var(&self, key: &str) -> Option<String> {
            (key == self.0).then(|| self.1.clone())
        }
        fn home_dir(&self) -> Option<std::path::PathBuf> {
            None
        }
        fn lookup_path(&self, _name: &str) -> Option<std::path::PathBuf> {
            None
        }
    }

    /// A setting the loader forgets, or whose getter reads another field,
    /// fails here.
    #[test]
    fn every_setting_is_read_from_its_environment_variable() {
        for s in settings() {
            let mut value = sample(&s);
            let load = |value: &str| {
                let env = OneVar(s.key.clone(), value.to_string());
                let cfg = crate::load_with(&env).unwrap_or_else(|e| panic!("{e}"));
                shown(&cfg)[&s.key].clone()
            };
            let without = load("");
            if s.setting_type == SettingType::Enum && without.0.text() == value {
                let other = s.options.iter().find(|o| **o != value);
                value = other.expect("an enum has two options").clone();
            }
            let with = load(&value);
            assert_ne!(with, without, "{}", s.key);
            if s.setting_type == SettingType::Secret {
                assert_eq!(with.1, value, "{}", s.key);
            } else {
                assert_eq!(with.0, s.parse(&value).unwrap(), "{}", s.key);
            }
        }
    }

    /// A setter that writes another field than the getter reads fails here.
    #[test]
    fn every_writable_setting_round_trips_and_changes_no_other() {
        for s in settings().into_iter().filter(|s| s.writable) {
            let stored = HashMap::from([(s.key.clone(), sample(&s))]);
            let before = Config::default();
            let after = apply_stored(&before, &stored).unwrap();
            let mut want = shown(&before);
            let old = want.insert(s.key.clone(), sample_shown(&s)).unwrap();
            assert_ne!(want[&s.key], old, "{}: the sample changes nothing", s.key);
            for (key, got) in shown(&after) {
                assert_eq!(got, want[&key], "{key}, after setting {}", s.key);
            }
        }
    }

    #[test]
    fn a_time_zone_from_the_environment_is_shown() {
        let key = "KOWNIP_SERVER_TIMEZONE";
        let env = OneVar(key.to_string(), "Europe/London".to_string());
        let cfg = crate::load_with(&env).unwrap();
        let lookup = |k: &str| crate::Env::var(&env, k);
        let resolved = resolve(&cfg, &HashMap::new(), lookup).unwrap();
        let zone = resolved.iter().find(|r| r.key() == key).unwrap();
        assert_eq!(zone.source, Source::Env);
        assert_eq!(zone.value, SettingValue::Text("Europe/London".into()));
    }

    /// Security: exactly these settings need a recent sign-in.
    #[test]
    fn the_settings_that_need_a_recent_sign_in() {
        let mut got: Vec<String> = settings()
            .into_iter()
            .filter(|s| s.recent_sign_in)
            .map(|s| s.key)
            .collect();
        got.sort();
        assert_eq!(
            got,
            [
                "KOWNIP_ACCOUNTS_COOKIE_SECURE",
                "KOWNIP_ACCOUNTS_SESSION_MAX_AGE",
                "KOWNIP_ACCOUNTS_SESSION_TTL",
                "KOWNIP_ACCOUNTS_SIGNIN_METHODS",
                "KOWNIP_EXPORT_STRM_BASE_URL",
                "KOWNIP_EXPORT_STRM_KEY",
                "KOWNIP_SERVER_PUBLIC_URL",
                "KOWNIP_SERVER_TLS_REDIRECT",
                "KOWNIP_SERVER_TRUSTED_PROXIES",
                "KOWNIP_SERVER_WEB_DIR",
                "KOWNIP_TRANSCODE_FFMPEG_PATH",
            ]
        );
    }

    #[test]
    fn the_folders_that_are_stored_canonical() {
        let got: Vec<String> = settings()
            .into_iter()
            .filter(|s| s.canonical_dir)
            .map(|s| s.key)
            .collect();
        assert_eq!(got, ["KOWNIP_EXPORT_STRM_DIR", "KOWNIP_EXPORT_MOUNT_PATH"]);
    }
}
