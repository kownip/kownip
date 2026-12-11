//! The bodies of the acquisition routes and their checks.
//!
//! A request body carries the settings plus a write-only secret (`api_key`
//! for an indexer, `secret` for a client). On a replace, a secret left out
//! keeps the stored one; an empty one clears it.

use serde::{Deserialize, Serialize};

use moss_download::fast_start;
use moss_download::indexer::{check_base_url, Feed, IndexerKind};
use moss_download::{
    ClientKind, Connection, OnImportFailure, OnUnhealthy, Repair, Verify, DEFAULT_CATEGORY,
};
use moss_platform::api::{self, ErrorCode, Expected, Got, Invalid};
use moss_platform::secrets::Secret;

/// The longest name.
pub const MAX_NAME: usize = 100;
/// The longest URL, path, host or folder.
pub const MAX_TEXT: usize = 1000;
/// The longest secret.
pub const MAX_SECRET: usize = 500;
/// The most categories an indexer searches.
pub const MAX_CATEGORIES: usize = 100;
/// Priorities run from 1 (first) to this.
pub const MAX_PRIORITY: i64 = 50;
/// The highest request or grab limit.
pub const MAX_LIMIT: i64 = 1_000_000;
/// The most result pages read per search.
pub const MAX_PAGES: i64 = 10;
/// The longest a search result is kept, in minutes (a day).
pub const MAX_CACHE_MINUTES: i64 = 1440;
/// Result pages read per search when none is set.
pub const DEFAULT_PAGES: u8 = 3;
/// How long a search result is kept when no time is set, in minutes.
pub const DEFAULT_CACHE_MINUTES: u32 = 60;

/// The window an indexer's request and grab limits count over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LimitPeriod {
    /// The last 24 hours.
    #[default]
    Day,
    /// The last hour.
    Hour,
}

impl LimitPeriod {
    /// The keys, as the API takes them.
    pub const KEYS: [&'static str; 2] = ["day", "hour"];

    /// The length of the window.
    pub fn duration(self) -> moss_platform::timestamp::Duration {
        match self {
            LimitPeriod::Day => moss_platform::timestamp::DAY,
            LimitPeriod::Hour => moss_platform::timestamp::HOUR,
        }
    }

    fn from_key(key: &str) -> Option<LimitPeriod> {
        match key {
            "day" => Some(LimitPeriod::Day),
            "hour" => Some(LimitPeriod::Hour),
            _ => None,
        }
    }
}

fn default_pages() -> u8 {
    DEFAULT_PAGES
}

fn default_cache_minutes() -> u32 {
    DEFAULT_CACHE_MINUTES
}

fn default_true() -> bool {
    true
}

/// An indexer's stored settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexerSettings {
    /// The name shown in the admin portal; unique, ignoring case.
    pub name: String,
    /// `newznab` or `torznab`.
    pub kind: String,
    /// The feed's base URL.
    pub base_url: String,
    /// The API path, `/api` by default.
    pub api_path: String,
    /// The categories searched; empty searches all.
    pub categories: Vec<u32>,
    /// Extra query text added to every request.
    pub extra_query: String,
    /// 1 is first; equal releases from a lower number win.
    pub priority: u8,
    /// Used by automatic searches.
    pub enable_automatic_search: bool,
    /// Used by searches an administrator starts.
    pub enable_interactive_search: bool,
    /// Torznab: releases with fewer seeders are refused.
    pub minimum_seeders: u32,
    /// At most this many requests to the indexer per `limit_period` (each
    /// result page and caps call is one); `None` is no limit.
    #[serde(default)]
    pub query_limit: Option<u32>,
    /// At most this many `.nzb` or `.torrent` files fetched from the
    /// indexer per `limit_period`; `None` is no limit.
    #[serde(default)]
    pub grab_limit: Option<u32>,
    /// The window both limits count over.
    #[serde(default)]
    pub limit_period: LimitPeriod,
    /// How many result pages one search reads.
    #[serde(default = "default_pages")]
    pub search_pages: u8,
    /// How long a search's results are reused before the indexer is asked
    /// again, in minutes; 0 turns the cache off.
    #[serde(default = "default_cache_minutes")]
    pub cache_minutes: u32,
    /// Grabs from this indexer go to this client instead of the first one
    /// of the protocol.
    #[serde(default)]
    pub download_client_id: Option<String>,
    /// Tags: a title uses the indexer only when it has none or shares one
    /// with the title (`acquisition::tags`).
    #[serde(default)]
    pub tags: Vec<String>,
    /// The RSS sync job reads the indexer's newest releases
    /// (`acquisition::wanted`).
    #[serde(default = "default_true")]
    pub rss: bool,
}

impl IndexerSettings {
    /// The kind; settings are checked before they are stored.
    pub fn indexer_kind(&self) -> IndexerKind {
        IndexerKind::from_key(&self.kind).unwrap_or(IndexerKind::Newznab)
    }

    /// The feed to fetch with `secret` as the API key; `base_local` is
    /// whether the base URL is on the local network (decided on save or
    /// test, see `Outbound::base_is_local`).
    pub fn feed(&self, secret: &Secret, base_local: bool) -> Feed {
        Feed {
            base_url: self.base_url.clone(),
            api_path: self.api_path.clone(),
            api_key: secret.clone(),
            categories: self.categories.clone(),
            extra_query: (!self.extra_query.is_empty()).then(|| self.extra_query.clone()),
            base_local,
        }
    }
}

/// A download client's stored settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientSettings {
    /// The name shown in the admin portal; unique, ignoring case.
    pub name: String,
    /// `sabnzbd`, `nzbget`, `qbittorrent`, `transmission`, `deluge`,
    /// `usenet_blackhole` or `torrent_blackhole`.
    pub kind: String,
    /// Host name or address.
    pub host: String,
    /// TCP port.
    pub port: u16,
    /// Whether to use `https`.
    pub use_tls: bool,
    /// A path prefix behind a reverse proxy.
    pub url_base: String,
    /// The user name (qBittorrent).
    pub username: String,
    /// The category moss files its downloads under.
    pub category: String,
    /// 1 is first among clients of one protocol.
    pub priority: u8,
    /// Whether grabs go to it.
    pub enabled: bool,
    /// Remove a download from the client after it is imported.
    pub remove_completed: bool,
    /// Remove a failed download from the client.
    pub remove_failed: bool,
    /// Blackholes: where moss writes the `.nzb` or `.torrent` (absolute).
    #[serde(default)]
    pub watch_folder: String,
    /// Blackholes: where finished downloads appear (absolute).
    #[serde(default)]
    pub completed_folder: String,
    /// The built-in engine: stream on demand instead of downloading.
    #[serde(default)]
    pub on_demand: bool,
    /// The built-in torrent engine: stop seeding at this ratio.
    #[serde(default)]
    pub seed_ratio: Option<f64>,
    /// The built-in torrent engine: stop seeding after this many minutes.
    #[serde(default)]
    pub seed_minutes: Option<u32>,
    /// The built-in Usenet engine: connections to open to the provider.
    #[serde(default)]
    pub connections: Option<u32>,
    /// The built-in Usenet engine: how many articles a grab checks. `None`
    /// for other kinds, and for a client saved before the setting (it
    /// works as `full`).
    #[serde(default)]
    pub verify: Option<Verify>,
    /// The built-in Usenet engine: what a failed health check does. `None`
    /// for other kinds, and for a client saved before the setting (it
    /// works as `research`).
    #[serde(default)]
    pub on_unhealthy: Option<OnUnhealthy>,
    /// What a finished download that cannot be imported does. `None` for a
    /// client saved before the setting (it works as `wait`).
    #[serde(default)]
    pub on_import_failure: Option<OnImportFailure>,
    /// Search again after a failed download. `None` for a client saved
    /// before the setting (it works as `true`).
    #[serde(default)]
    pub redownload_failed: Option<bool>,
    /// The built-in Usenet engine: whether a failed health check repairs
    /// from PAR2 first. `None` for other kinds, and for a client saved
    /// before the setting (it works as `on`).
    #[serde(default)]
    pub repair: Option<Repair>,
    /// Tags: a title's grabs go to the client only when it has none or
    /// shares one with the title (`acquisition::tags`).
    #[serde(default)]
    pub tags: Vec<String>,
    /// The built-in Usenet engine: fast start and download ahead. All
    /// `None` for other kinds; a field missing from a stored client takes
    /// its default.
    #[serde(flatten)]
    pub fast_start: FastStartFields,
}

/// The fast start settings of a built-in Usenet client as stored and sent
/// (flat in the client's JSON). See [`fast_start::Settings`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FastStartFields {
    #[serde(default)]
    pub fast_start: Option<bool>,
    #[serde(default)]
    pub fast_start_bytes: Option<u64>,
    #[serde(default)]
    pub fast_start_head_bytes: Option<u64>,
    #[serde(default)]
    pub fast_start_tail_bytes: Option<u64>,
    #[serde(default)]
    pub fast_start_max_age_days: Option<u32>,
    #[serde(default)]
    pub prefetch_continue: Option<bool>,
    #[serde(default)]
    pub prefetch_next_episode: Option<bool>,
    #[serde(default)]
    pub prefetch_hover: Option<bool>,
    #[serde(default)]
    pub prefetch_title_open: Option<bool>,
    #[serde(default)]
    pub prefetch_connections: Option<u32>,
    #[serde(default)]
    pub prefetch_hover_dwell_ms: Option<u32>,
    #[serde(default)]
    pub prefetch_per_minute: Option<u32>,
    #[serde(default)]
    pub idle_connections: Option<u32>,
}

impl FastStartFields {
    /// The settings, with defaults for missing fields, for a client with
    /// `connections` in all.
    pub fn resolve(&self, connections: u32) -> fast_start::Settings {
        let d = fast_start::Settings::default();
        fast_start::Settings {
            fast_start: self.fast_start.unwrap_or(d.fast_start),
            fast_start_bytes: self.fast_start_bytes.unwrap_or(d.fast_start_bytes),
            fast_start_head_bytes: self
                .fast_start_head_bytes
                .unwrap_or(d.fast_start_head_bytes),
            fast_start_tail_bytes: self
                .fast_start_tail_bytes
                .unwrap_or(d.fast_start_tail_bytes),
            fast_start_max_age_days: self
                .fast_start_max_age_days
                .unwrap_or(d.fast_start_max_age_days),
            prefetch_continue: self.prefetch_continue.unwrap_or(d.prefetch_continue),
            prefetch_next_episode: self
                .prefetch_next_episode
                .unwrap_or(d.prefetch_next_episode),
            prefetch_hover: self.prefetch_hover.unwrap_or(d.prefetch_hover),
            prefetch_title_open: self.prefetch_title_open.unwrap_or(d.prefetch_title_open),
            prefetch_connections: self.prefetch_connections.unwrap_or(
                d.prefetch_connections
                    .min(fast_start::max_prefetch_connections(connections)),
            ),
            prefetch_hover_dwell_ms: self
                .prefetch_hover_dwell_ms
                .unwrap_or(d.prefetch_hover_dwell_ms),
            prefetch_per_minute: self.prefetch_per_minute.unwrap_or(d.prefetch_per_minute),
            idle_connections: self.idle_connections.unwrap_or(
                d.idle_connections
                    .min(fast_start::max_idle_connections(connections)),
            ),
        }
    }

    /// Every field set from `settings`.
    pub fn of(settings: &fast_start::Settings) -> FastStartFields {
        FastStartFields {
            fast_start: Some(settings.fast_start),
            fast_start_bytes: Some(settings.fast_start_bytes),
            fast_start_head_bytes: Some(settings.fast_start_head_bytes),
            fast_start_tail_bytes: Some(settings.fast_start_tail_bytes),
            fast_start_max_age_days: Some(settings.fast_start_max_age_days),
            prefetch_continue: Some(settings.prefetch_continue),
            prefetch_next_episode: Some(settings.prefetch_next_episode),
            prefetch_hover: Some(settings.prefetch_hover),
            prefetch_title_open: Some(settings.prefetch_title_open),
            prefetch_connections: Some(settings.prefetch_connections),
            prefetch_hover_dwell_ms: Some(settings.prefetch_hover_dwell_ms),
            prefetch_per_minute: Some(settings.prefetch_per_minute),
            idle_connections: Some(settings.idle_connections),
        }
    }
}

impl ClientSettings {
    /// The connections the built-in Usenet engine opens for this client.
    pub fn effective_connections(&self) -> u32 {
        self.connections
            .unwrap_or(moss_download::engine_usenet::DEFAULT_CONNECTIONS as u32)
    }

    /// The fast start settings, with defaults for missing fields.
    pub fn fast_start_settings(&self) -> fast_start::Settings {
        self.fast_start.resolve(self.effective_connections())
    }

    /// The kind; settings are checked before they are stored.
    pub fn client_kind(&self) -> ClientKind {
        ClientKind::from_key(&self.kind).unwrap_or(ClientKind::Sabnzbd)
    }

    /// How to reach the client with `secret`.
    pub fn connection(&self, secret: &Secret) -> Connection {
        Connection {
            host: self.host.clone(),
            port: self.port,
            tls: self.use_tls,
            url_base: self.url_base.clone(),
            username: self.username.clone(),
            secret: secret.clone(),
            category: self.category.clone(),
            watch_folder: self.watch_folder.clone(),
            completed_folder: self.completed_folder.clone(),
            on_demand: self.on_demand,
            seed_ratio: self.seed_ratio,
            seed_minutes: self.seed_minutes,
            connections: self.connections,
            verify: self.verify.unwrap_or_default(),
            fast_start: self.fast_start_settings(),
        }
    }
}

/// A remote path mapping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MappingSettings {
    /// The client's host, as set on the client.
    pub host: String,
    /// The folder as the client reports it.
    pub remote_path: String,
    /// The same folder as moss sees it (absolute).
    pub local_path: String,
}

/// The body of an indexer create, replace or test.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexerInput {
    /// Test only: a saved indexer whose key is used when `api_key` is left
    /// out, and whose caps are stored when the test passes.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    api_path: Option<String>,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    categories: Vec<i64>,
    #[serde(default)]
    extra_query: Option<String>,
    #[serde(default)]
    priority: Option<i64>,
    #[serde(default)]
    enable_automatic_search: Option<bool>,
    #[serde(default)]
    enable_interactive_search: Option<bool>,
    #[serde(default)]
    minimum_seeders: Option<i64>,
    #[serde(default)]
    query_limit: Option<i64>,
    #[serde(default)]
    grab_limit: Option<i64>,
    #[serde(default)]
    limit_period: Option<String>,
    #[serde(default)]
    search_pages: Option<i64>,
    #[serde(default)]
    cache_minutes: Option<i64>,
    #[serde(default)]
    download_client_id: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    rss: Option<bool>,
}

/// The body of a client create, replace or test.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientInput {
    /// Test only: a saved client whose secret is used when `secret` is left
    /// out.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    host: String,
    #[serde(default)]
    port: Option<i64>,
    #[serde(default)]
    use_tls: bool,
    #[serde(default)]
    url_base: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    secret: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    priority: Option<i64>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    remove_completed: Option<bool>,
    #[serde(default)]
    remove_failed: Option<bool>,
    #[serde(default)]
    watch_folder: String,
    #[serde(default)]
    completed_folder: String,
    #[serde(default)]
    on_demand: bool,
    #[serde(default)]
    seed_ratio: Option<f64>,
    #[serde(default)]
    seed_minutes: Option<i64>,
    #[serde(default)]
    connections: Option<i64>,
    #[serde(default)]
    verify: Option<String>,
    #[serde(default)]
    on_unhealthy: Option<String>,
    #[serde(default)]
    on_import_failure: Option<String>,
    #[serde(default)]
    redownload_failed: Option<bool>,
    #[serde(default)]
    repair: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    fast_start: Option<bool>,
    #[serde(default)]
    fast_start_bytes: Option<i64>,
    #[serde(default)]
    fast_start_head_bytes: Option<i64>,
    #[serde(default)]
    fast_start_tail_bytes: Option<i64>,
    #[serde(default)]
    fast_start_max_age_days: Option<i64>,
    #[serde(default)]
    prefetch_continue: Option<bool>,
    #[serde(default)]
    prefetch_next_episode: Option<bool>,
    #[serde(default)]
    prefetch_hover: Option<bool>,
    #[serde(default)]
    prefetch_title_open: Option<bool>,
    #[serde(default)]
    prefetch_connections: Option<i64>,
    #[serde(default)]
    prefetch_hover_dwell_ms: Option<i64>,
    #[serde(default)]
    prefetch_per_minute: Option<i64>,
    #[serde(default)]
    idle_connections: Option<i64>,
}

/// The fast start fields of a client body, as sent.
#[derive(Debug, Clone, Copy, Default)]
pub struct FastStartInput {
    pub fast_start: Option<bool>,
    pub fast_start_bytes: Option<i64>,
    pub fast_start_head_bytes: Option<i64>,
    pub fast_start_tail_bytes: Option<i64>,
    pub fast_start_max_age_days: Option<i64>,
    pub prefetch_continue: Option<bool>,
    pub prefetch_next_episode: Option<bool>,
    pub prefetch_hover: Option<bool>,
    pub prefetch_title_open: Option<bool>,
    pub prefetch_connections: Option<i64>,
    pub prefetch_hover_dwell_ms: Option<i64>,
    pub prefetch_per_minute: Option<i64>,
    pub idle_connections: Option<i64>,
}

impl FastStartInput {
    /// The name of the first field sent.
    fn first_sent(&self) -> Option<&'static str> {
        let flags = [
            ("fast_start", self.fast_start.is_some()),
            ("fast_start_bytes", self.fast_start_bytes.is_some()),
            (
                "fast_start_head_bytes",
                self.fast_start_head_bytes.is_some(),
            ),
            (
                "fast_start_tail_bytes",
                self.fast_start_tail_bytes.is_some(),
            ),
            (
                "fast_start_max_age_days",
                self.fast_start_max_age_days.is_some(),
            ),
            ("prefetch_continue", self.prefetch_continue.is_some()),
            (
                "prefetch_next_episode",
                self.prefetch_next_episode.is_some(),
            ),
            ("prefetch_hover", self.prefetch_hover.is_some()),
            ("prefetch_title_open", self.prefetch_title_open.is_some()),
            ("prefetch_connections", self.prefetch_connections.is_some()),
            (
                "prefetch_hover_dwell_ms",
                self.prefetch_hover_dwell_ms.is_some(),
            ),
            ("prefetch_per_minute", self.prefetch_per_minute.is_some()),
            ("idle_connections", self.idle_connections.is_some()),
        ];
        flags
            .into_iter()
            .find(|(_, sent)| *sent)
            .map(|(name, _)| name)
    }
}

/// `value` when it runs from `min` to `max`; `None` when not sent.
fn bounded(
    code: ErrorCode,
    field: &'static str,
    value: Option<i64>,
    min: u64,
    max: u64,
    message: impl FnOnce() -> String,
) -> Result<Option<u64>, api::Error> {
    let Some(v) = value else {
        return Ok(None);
    };
    u64::try_from(v)
        .ok()
        .filter(|v| (min..=max).contains(v))
        .map(Some)
        .ok_or_else(|| {
            Invalid::new(field, Expected::Integer, Got::OutOfRange)
                .range(min, max)
                .error(code, message())
        })
}

/// Checks the fast start fields of a client. `usenet`: the client is the
/// built-in Usenet engine, with `connections` in all; others take none of
/// the fields. `ceiling` is the largest budget the data volume allows
/// ([`fast_start::ceiling`]; `None` when unknown), asked only when a budget
/// is sent. A field not sent takes its default.
pub fn check_fast_start(
    code: ErrorCode,
    usenet: bool,
    connections: u32,
    input: &FastStartInput,
    ceiling: impl FnOnce() -> Option<u64>,
) -> Result<FastStartFields, api::Error> {
    use fast_start::{GB, MIB};
    if !usenet {
        if let Some(field) = input.first_sent() {
            return Err(Invalid::new(field, Expected::Integer, Got::Malformed)
                .error(code, format!("{field} is only for the usenet kind")));
        }
        return Ok(FastStartFields::default());
    }
    let max_bytes = match input.fast_start_bytes {
        Some(_) => ceiling().unwrap_or(u64::MAX),
        None => u64::MAX,
    };
    let bytes = bounded(
        code,
        "fast_start_bytes",
        input.fast_start_bytes,
        fast_start::MIN_BYTES,
        max_bytes,
        || {
            if max_bytes < fast_start::MIN_BYTES {
                format!(
                    "fast_start_bytes cannot be set: the data volume has less than {} GB free",
                    (fast_start::MIN_BYTES + fast_start::KEEP_FREE_BYTES) / GB
                )
            } else {
                format!(
                    "fast_start_bytes runs from {} GB to {max_bytes} bytes (the free space of the data volume plus what the store holds, less {} GB)",
                    fast_start::MIN_BYTES / GB,
                    fast_start::KEEP_FREE_BYTES / GB
                )
            }
        },
    )?;
    let head = bounded(
        code,
        "fast_start_head_bytes",
        input.fast_start_head_bytes,
        fast_start::MIN_HEAD_BYTES,
        fast_start::MAX_HEAD_BYTES,
        || {
            format!(
                "fast_start_head_bytes runs from {} MiB to {} MiB",
                fast_start::MIN_HEAD_BYTES / MIB,
                fast_start::MAX_HEAD_BYTES / MIB
            )
        },
    )?;
    let tail = bounded(
        code,
        "fast_start_tail_bytes",
        input.fast_start_tail_bytes,
        0,
        fast_start::MAX_TAIL_BYTES,
        || {
            format!(
                "fast_start_tail_bytes runs from 0 to {} MiB",
                fast_start::MAX_TAIL_BYTES / MIB
            )
        },
    )?;
    let small = |field: &'static str, value: Option<i64>, min: u32, max: u32, message: String| {
        bounded(code, field, value, min.into(), max.into(), || message).map(|v| v.map(|v| v as u32))
    };
    let max_age = small(
        "fast_start_max_age_days",
        input.fast_start_max_age_days,
        0,
        fast_start::MAX_AGE_DAYS,
        format!(
            "fast_start_max_age_days runs from 0 (off) to {}",
            fast_start::MAX_AGE_DAYS
        ),
    )?;
    let max_prefetch = fast_start::max_prefetch_connections(connections);
    let prefetch_connections = small(
        "prefetch_connections",
        input.prefetch_connections,
        1,
        max_prefetch,
        format!(
            "prefetch_connections runs from 1 to {max_prefetch} (at most {}, and fewer than connections)",
            fast_start::MAX_PREFETCH_CONNECTIONS
        ),
    )?;
    let dwell = small(
        "prefetch_hover_dwell_ms",
        input.prefetch_hover_dwell_ms,
        0,
        fast_start::MAX_HOVER_DWELL_MS,
        format!(
            "prefetch_hover_dwell_ms runs from 0 to {}",
            fast_start::MAX_HOVER_DWELL_MS
        ),
    )?;
    let per_minute = small(
        "prefetch_per_minute",
        input.prefetch_per_minute,
        1,
        fast_start::MAX_PER_MINUTE,
        format!(
            "prefetch_per_minute runs from 1 to {}",
            fast_start::MAX_PER_MINUTE
        ),
    )?;
    let max_idle = fast_start::max_idle_connections(connections);
    let idle = small(
        "idle_connections",
        input.idle_connections,
        0,
        max_idle,
        format!(
            "idle_connections runs from 0 to {max_idle} (at most {}, and no more than connections)",
            fast_start::MAX_PREFETCH_CONNECTIONS
        ),
    )?;
    let sent = FastStartFields {
        fast_start: input.fast_start,
        fast_start_bytes: bytes,
        fast_start_head_bytes: head,
        fast_start_tail_bytes: tail,
        fast_start_max_age_days: max_age,
        prefetch_continue: input.prefetch_continue,
        prefetch_next_episode: input.prefetch_next_episode,
        prefetch_hover: input.prefetch_hover,
        prefetch_title_open: input.prefetch_title_open,
        prefetch_connections,
        prefetch_hover_dwell_ms: dwell,
        prefetch_per_minute: per_minute,
        idle_connections: idle,
    };
    Ok(FastStartFields::of(&sent.resolve(connections)))
}

fn text_error(code: ErrorCode, field: &'static str, got: Got, max: usize) -> api::Error {
    let message = match got {
        Got::Missing => format!("{field} is required"),
        Got::TooLong => format!("{field} has at most {max} characters"),
        _ => format!("{field} is not valid"),
    };
    Invalid::new(field, Expected::String, got)
        .max(max)
        .error(code, message)
}

/// A trimmed text field of at most `max` characters; `required` refuses an
/// empty one. Control characters are refused.
fn text(
    code: ErrorCode,
    field: &'static str,
    value: &str,
    max: usize,
    required: bool,
) -> Result<String, api::Error> {
    let value = value.trim();
    if required && value.is_empty() {
        return Err(text_error(code, field, Got::Missing, max));
    }
    if value.chars().count() > max {
        return Err(text_error(code, field, Got::TooLong, max));
    }
    if value.chars().any(char::is_control) {
        return Err(text_error(code, field, Got::Malformed, max));
    }
    Ok(value.to_string())
}

fn priority(code: ErrorCode, value: Option<i64>, default: u8) -> Result<u8, api::Error> {
    match value {
        None => Ok(default),
        Some(p) if (1..=MAX_PRIORITY).contains(&p) => Ok(p as u8),
        Some(_) => Err(Invalid::new("priority", Expected::Integer, Got::OutOfRange)
            .range(1, MAX_PRIORITY)
            .error(code, "priority runs from 1 to 50")),
    }
}

/// A secret: `None` keeps the stored one, `Some("")` clears it.
fn secret(
    code: ErrorCode,
    field: &'static str,
    value: Option<&str>,
) -> Result<Option<Secret>, api::Error> {
    match value {
        None => Ok(None),
        Some(s) if s.trim().chars().count() > MAX_SECRET => {
            Err(text_error(code, field, Got::TooLong, MAX_SECRET))
        }
        Some(s) => Ok(Some(Secret::new(s.trim()))),
    }
}

fn kind_error<const N: usize>(keys: [&'static str; N], got: &str) -> api::Error {
    let got_kind = if got.trim().is_empty() {
        Got::Missing
    } else {
        Got::Unknown
    };
    Invalid::new("kind", Expected::OneOf, got_kind)
        .allowed(keys)
        .error(
            api::codes::INVALID_KIND,
            format!("kind must be one of {}", keys.join(", ")),
        )
}

impl IndexerInput {
    /// The checked settings and the secret (`None`: keep the stored one).
    pub fn check(&self) -> Result<(IndexerSettings, Option<Secret>), api::Error> {
        const CODE: ErrorCode = crate::codes::INVALID_INDEXER;
        let name = text(CODE, "name", &self.name, MAX_NAME, true)?;
        let kind = IndexerKind::from_key(self.kind.trim())
            .ok_or_else(|| kind_error(IndexerKind::ALL.map(IndexerKind::key), &self.kind))?;
        let base_url = text(CODE, "base_url", &self.base_url, MAX_TEXT, true)?;
        if check_base_url(&base_url).is_err() {
            return Err(
                Invalid::new("base_url", Expected::String, Got::Malformed).error(
                    CODE,
                    "base_url must start with http:// or https:// and name a host, with no query",
                ),
            );
        }
        let api_path = text(
            CODE,
            "api_path",
            self.api_path.as_deref().unwrap_or("/api"),
            MAX_TEXT,
            false,
        )?;
        let api_path = match api_path.as_str() {
            "" => "/api".to_string(),
            p if p.starts_with('/') => p.to_string(),
            p => format!("/{p}"),
        };
        if api_path.contains(['?', '#', ' ']) {
            return Err(text_error(CODE, "api_path", Got::Malformed, MAX_TEXT));
        }
        if self.categories.len() > MAX_CATEGORIES {
            return Err(Invalid::new("categories", Expected::List, Got::TooLong)
                .max(MAX_CATEGORIES)
                .error(CODE, "at most 100 categories"));
        }
        let mut categories = Vec::new();
        for &c in &self.categories {
            let Ok(c) = u32::try_from(c) else {
                return Err(
                    Invalid::new("categories", Expected::Integer, Got::OutOfRange)
                        .min(0)
                        .error(CODE, "a category is a whole number of 0 or more"),
                );
            };
            if !categories.contains(&c) {
                categories.push(c);
            }
        }
        let extra_query = text(
            CODE,
            "extra_query",
            self.extra_query.as_deref().unwrap_or(""),
            MAX_TEXT,
            false,
        )?;
        let extra_query = extra_query.trim_start_matches(['&', '?']).to_string();
        if extra_query.contains(['#', ' ']) {
            return Err(text_error(CODE, "extra_query", Got::Malformed, MAX_TEXT));
        }
        let minimum_seeders = match self.minimum_seeders {
            None => 1,
            Some(n) => u32::try_from(n).map_err(|_| {
                Invalid::new("minimum_seeders", Expected::Integer, Got::OutOfRange)
                    .min(0)
                    .error(CODE, "minimum_seeders is 0 or more")
            })?,
        };
        let limit = |field: &'static str, value: Option<i64>| -> Result<Option<u32>, api::Error> {
            match value {
                None => Ok(None),
                Some(n) if (1..=MAX_LIMIT).contains(&n) => Ok(Some(n as u32)),
                Some(_) => Err(Invalid::new(field, Expected::Integer, Got::OutOfRange)
                    .range(1, MAX_LIMIT)
                    .error(
                        CODE,
                        format!("{field} runs from 1 to {MAX_LIMIT}; leave it out for no limit"),
                    )),
            }
        };
        let query_limit = limit("query_limit", self.query_limit)?;
        let grab_limit = limit("grab_limit", self.grab_limit)?;
        let limit_period = match self.limit_period.as_deref().map(str::trim) {
            None | Some("") => LimitPeriod::Day,
            Some(key) => LimitPeriod::from_key(key).ok_or_else(|| {
                Invalid::new("limit_period", Expected::OneOf, Got::Unknown)
                    .allowed(LimitPeriod::KEYS)
                    .error(CODE, "limit_period must be one of day, hour")
            })?,
        };
        let search_pages = match self.search_pages {
            None => DEFAULT_PAGES,
            Some(n) if (1..=MAX_PAGES).contains(&n) => n as u8,
            Some(_) => {
                return Err(
                    Invalid::new("search_pages", Expected::Integer, Got::OutOfRange)
                        .range(1, MAX_PAGES)
                        .error(CODE, "search_pages runs from 1 to 10"),
                )
            }
        };
        let cache_minutes = match self.cache_minutes {
            None => DEFAULT_CACHE_MINUTES,
            Some(n) if (0..=MAX_CACHE_MINUTES).contains(&n) => n as u32,
            Some(_) => {
                return Err(
                    Invalid::new("cache_minutes", Expected::Integer, Got::OutOfRange)
                        .range(0, MAX_CACHE_MINUTES)
                        .error(CODE, "cache_minutes runs from 0 to 1440"),
                )
            }
        };
        let download_client_id = text(
            CODE,
            "download_client_id",
            self.download_client_id.as_deref().unwrap_or(""),
            MAX_NAME,
            false,
        )?;
        let settings = IndexerSettings {
            name,
            kind: kind.key().to_string(),
            base_url: base_url.trim_end_matches('/').to_string(),
            api_path,
            categories,
            extra_query,
            priority: priority(CODE, self.priority, 25)?,
            enable_automatic_search: self.enable_automatic_search.unwrap_or(true),
            enable_interactive_search: self.enable_interactive_search.unwrap_or(true),
            minimum_seeders,
            query_limit,
            grab_limit,
            limit_period,
            search_pages,
            cache_minutes,
            download_client_id: (!download_client_id.is_empty()).then_some(download_client_id),
            tags: crate::tags::check(CODE, "tags", &self.tags)?,
            rss: self.rss.unwrap_or(true),
        };
        Ok((settings, secret(CODE, "api_key", self.api_key.as_deref())?))
    }
}

impl ClientInput {
    /// The checked settings and the secret (`None`: keep the stored one).
    pub fn check(&self) -> Result<(ClientSettings, Option<Secret>), api::Error> {
        self.check_in(None)
    }

    /// Like [`check`](Self::check), also checking the fast-start budget
    /// ceiling against `usenet_folder` when provided.
    pub fn check_in(
        &self,
        usenet_folder: Option<&std::path::Path>,
    ) -> Result<(ClientSettings, Option<Secret>), api::Error> {
        const CODE: ErrorCode = crate::codes::INVALID_DOWNLOAD_CLIENT;
        let name = text(CODE, "name", &self.name, MAX_NAME, true)?;
        let kind = ClientKind::from_key(self.kind.trim())
            .ok_or_else(|| kind_error(ClientKind::ALL.map(ClientKind::key), &self.kind))?;
        let blackhole = kind.is_blackhole();
        let host = text(CODE, "host", &self.host, 253, kind.needs_host())?;
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        let folder = |field: &'static str, value: &str| -> Result<String, api::Error> {
            let value = text(CODE, field, value, MAX_TEXT, blackhole)?;
            if blackhole && !std::path::Path::new(&value).is_absolute() {
                return Err(Invalid::new(field, Expected::AbsolutePath, Got::Malformed)
                    .error(CODE, format!("{field} must be an absolute path")));
            }
            Ok(value)
        };
        let seed_ratio = match self.seed_ratio {
            None => None,
            Some(r) if r.is_finite() && (0.0..=1000.0).contains(&r) => Some(r),
            Some(_) => {
                return Err(
                    Invalid::new("seed_ratio", Expected::Integer, Got::OutOfRange)
                        .range(0, 1000)
                        .error(CODE, "seed_ratio runs from 0 to 1000"),
                )
            }
        };
        let seed_minutes = match self.seed_minutes {
            None => None,
            Some(m) => Some(
                u32::try_from(m)
                    .ok()
                    .filter(|m| *m <= 5_256_000)
                    .ok_or_else(|| {
                        Invalid::new("seed_minutes", Expected::Integer, Got::OutOfRange)
                            .range(0, 5_256_000)
                            .error(CODE, "seed_minutes runs from 0 to 5256000 (ten years)")
                    })?,
            ),
        };
        let connections = match (kind == ClientKind::BuiltinUsenet, self.connections) {
            (true, None) => Some(moss_download::engine_usenet::DEFAULT_CONNECTIONS as u32),
            (true, Some(n)) => Some(
                u32::try_from(n)
                    .ok()
                    .filter(|n| (1..=100).contains(n))
                    .ok_or_else(|| {
                        Invalid::new("connections", Expected::Integer, Got::OutOfRange)
                            .range(1, 100)
                            .error(CODE, "connections runs from 1 to 100")
                    })?,
            ),
            (false, None) => None,
            (false, Some(_)) => {
                return Err(
                    Invalid::new("connections", Expected::Integer, Got::Malformed)
                        .error(CODE, "connections is only for the usenet kind"),
                )
            }
        };
        let verify = match (kind == ClientKind::BuiltinUsenet, self.verify.as_deref()) {
            (true, None) => Some(Verify::default()),
            (true, Some(v)) => Some(Verify::from_key(v.trim()).ok_or_else(|| {
                let keys = Verify::ALL.map(Verify::key);
                Invalid::new("verify", Expected::OneOf, Got::Unknown)
                    .allowed(keys)
                    .error(CODE, format!("verify must be one of {}", keys.join(", ")))
            })?),
            (false, None) => None,
            (false, Some(_)) => {
                return Err(Invalid::new("verify", Expected::OneOf, Got::Malformed)
                    .error(CODE, "verify is only for the usenet kind"))
            }
        };
        let on_unhealthy = match (
            kind == ClientKind::BuiltinUsenet,
            self.on_unhealthy.as_deref(),
        ) {
            (true, None) => Some(OnUnhealthy::default()),
            (true, Some(v)) => Some(OnUnhealthy::from_key(v.trim()).ok_or_else(|| {
                let keys = OnUnhealthy::ALL.map(OnUnhealthy::key);
                Invalid::new("on_unhealthy", Expected::OneOf, Got::Unknown)
                    .allowed(keys)
                    .error(
                        CODE,
                        format!("on_unhealthy must be one of {}", keys.join(", ")),
                    )
            })?),
            (false, None) => None,
            (false, Some(_)) => {
                return Err(
                    Invalid::new("on_unhealthy", Expected::OneOf, Got::Malformed)
                        .error(CODE, "on_unhealthy is only for the usenet kind"),
                )
            }
        };
        let on_import_failure = match self.on_import_failure.as_deref() {
            None => Some(OnImportFailure::default()),
            Some(v) => Some(OnImportFailure::from_key(v.trim()).ok_or_else(|| {
                let keys = OnImportFailure::ALL.map(OnImportFailure::key);
                Invalid::new("on_import_failure", Expected::OneOf, Got::Unknown)
                    .allowed(keys)
                    .error(
                        CODE,
                        format!("on_import_failure must be one of {}", keys.join(", ")),
                    )
            })?),
        };
        let repair = match (kind == ClientKind::BuiltinUsenet, self.repair.as_deref()) {
            (true, None) => Some(Repair::default()),
            (true, Some(v)) => Some(Repair::from_key(v.trim()).ok_or_else(|| {
                let keys = Repair::ALL.map(Repair::key);
                Invalid::new("repair", Expected::OneOf, Got::Unknown)
                    .allowed(keys)
                    .error(CODE, format!("repair must be one of {}", keys.join(", ")))
            })?),
            (false, None) => None,
            (false, Some(_)) => {
                return Err(Invalid::new("repair", Expected::OneOf, Got::Malformed)
                    .error(CODE, "repair is only for the usenet kind"))
            }
        };
        let watch_folder = folder("watch_folder", &self.watch_folder)?;
        let completed_folder = folder("completed_folder", &self.completed_folder)?;
        if host.contains(['/', ' ', '?', '#', '@']) || host.contains("://") {
            return Err(
                Invalid::new("host", Expected::String, Got::Malformed).error(
                    CODE,
                    "host is a host name or address, without a scheme or path",
                ),
            );
        }
        let port = match self.port {
            None => kind.default_port(),
            Some(p) => u16::try_from(p).ok().filter(|&p| p > 0).ok_or_else(|| {
                Invalid::new("port", Expected::Integer, Got::OutOfRange)
                    .range(1, 65535)
                    .error(CODE, "port runs from 1 to 65535")
            })?,
        };
        let url_base = text(CODE, "url_base", &self.url_base, MAX_TEXT, false)?;
        if url_base.contains(['?', '#', ' ']) {
            return Err(text_error(CODE, "url_base", Got::Malformed, MAX_TEXT));
        }
        let username = text(CODE, "username", &self.username, MAX_NAME * 2, false)?;
        let category = text(
            CODE,
            "category",
            self.category.as_deref().unwrap_or(DEFAULT_CATEGORY),
            MAX_NAME,
            false,
        )?;
        let category = if category.is_empty() {
            DEFAULT_CATEGORY.to_string()
        } else {
            category
        };
        let usenet = kind == ClientKind::BuiltinUsenet;
        let provider = moss_download::engine_usenet::provider_key(&host, port, &username);
        let fast_start = check_fast_start(
            CODE,
            usenet,
            connections.unwrap_or(moss_download::engine_usenet::DEFAULT_CONNECTIONS as u32),
            &self.fast_start_input(),
            || {
                let folder = usenet_folder?;
                fast_start::ceiling(&fast_start::store_dir(folder, &provider))
            },
        )?;
        let settings = ClientSettings {
            name,
            kind: kind.key().to_string(),
            host,
            port,
            use_tls: self.use_tls,
            url_base,
            username,
            category,
            priority: priority(CODE, self.priority, 1)?,
            enabled: self.enabled.unwrap_or(true),
            remove_completed: self.remove_completed.unwrap_or(true),
            remove_failed: self.remove_failed.unwrap_or(true),
            watch_folder,
            completed_folder,
            on_demand: self.on_demand && kind.is_builtin(),
            seed_ratio,
            seed_minutes,
            connections,
            verify,
            on_unhealthy,
            on_import_failure,
            redownload_failed: Some(self.redownload_failed.unwrap_or(true)),
            repair,
            tags: crate::tags::check(CODE, "tags", &self.tags)?,
            fast_start,
        };
        Ok((settings, secret(CODE, "secret", self.secret.as_deref())?))
    }

    fn fast_start_input(&self) -> FastStartInput {
        FastStartInput {
            fast_start: self.fast_start,
            fast_start_bytes: self.fast_start_bytes,
            fast_start_head_bytes: self.fast_start_head_bytes,
            fast_start_tail_bytes: self.fast_start_tail_bytes,
            fast_start_max_age_days: self.fast_start_max_age_days,
            prefetch_continue: self.prefetch_continue,
            prefetch_next_episode: self.prefetch_next_episode,
            prefetch_hover: self.prefetch_hover,
            prefetch_title_open: self.prefetch_title_open,
            prefetch_connections: self.prefetch_connections,
            prefetch_hover_dwell_ms: self.prefetch_hover_dwell_ms,
            prefetch_per_minute: self.prefetch_per_minute,
            idle_connections: self.idle_connections,
        }
    }
}

impl MappingSettings {
    /// The checked, trimmed mapping.
    pub fn check(&self) -> Result<MappingSettings, api::Error> {
        const CODE: ErrorCode = crate::codes::INVALID_PATH_MAPPING;
        let host = text(CODE, "host", &self.host, 253, true)?;
        let remote_path = text(CODE, "remote_path", &self.remote_path, MAX_TEXT, true)?;
        let local_path = text(CODE, "local_path", &self.local_path, MAX_TEXT, true)?;
        if !std::path::Path::new(&local_path).is_absolute() {
            return Err(
                Invalid::new("local_path", Expected::AbsolutePath, Got::Malformed)
                    .error(CODE, "local_path must be an absolute path"),
            );
        }
        Ok(MappingSettings {
            host,
            remote_path,
            local_path,
        })
    }
}
