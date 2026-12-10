//! The settings service: merges stored values, the environment and defaults,
//! and applies changes live. Port of `internal/admin/settings/service.go`.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;

use serde_json::value::RawValue;

use crate::platform::api::{self, Failure};
use crate::platform::config::{
    self, resolve, Config, Resolved, Setting, SettingType, SettingValue, Source,
};
use crate::platform::logging::Level;
use crate::platform::secrets::Secret;
use crate::timestamp::Duration;

use super::mediadir::{check_media_dir, MEDIA_DIR_KEY};
use super::workdir::{canonical_dir, prepare_work_dir, same_path, LibraryRoots, WORK_DIR_KEY};
use super::Error;

/// The applier's async return type, spelled once.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Reads an environment variable, as `os.LookupEnv` does.
pub type LookupEnv = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The persistence the service needs. [`super::store::Store`] implements it.
pub trait Stored: Send + Sync {
    /// Every stored setting, keyed by environment variable name.
    fn all(&self) -> BoxFuture<'_, Result<BTreeMap<String, String>, Error>>;
    /// Stores `set` and removes `remove` in one transaction.
    fn apply(
        &self,
        set: BTreeMap<String, String>,
        remove: Vec<String>,
    ) -> BoxFuture<'_, Result<(), Error>>;
}

impl Stored for super::store::Store {
    fn all(&self) -> BoxFuture<'_, Result<BTreeMap<String, String>, Error>> {
        Box::pin(super::store::Store::all(self))
    }

    fn apply(
        &self,
        set: BTreeMap<String, String>,
        remove: Vec<String>,
    ) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move { super::store::Store::apply(self, &set, &remove).await })
    }
}

/// Receives a change that has already been validated and stored. Each method
/// applies the new value without interrupting work started under the old one.
///
/// Go had one minimal interface plus optional ones a component satisfied to
/// receive more; here every method has a default that ignores the change.
pub trait Applier: Send + Sync {
    /// The process log level.
    fn set_log_level(&self, level: Level) {
        let _ = level;
    }
    /// A `KOWNIP_LOGS_*` setting: retention, stderr, the debug window.
    fn set_logs_setting(&self, key: &str, value: &SettingValue) {
        let _ = (key, value);
    }
    /// `KOWNIP_TRANSCODE_MAX_STREAMS`.
    fn set_transcode_max_streams(&self, n: i64) {
        let _ = n;
    }
    /// `KOWNIP_TRANSCODE_MAX_CONCURRENT`.
    fn set_transcode_max_concurrent(&self, n: i64) {
        let _ = n;
    }
    /// `KOWNIP_PLAYBACK_LINK_TTL`.
    fn set_playback_link_ttl(&self, ttl: Duration) {
        let _ = ttl;
    }
    /// A playback default: the track and resume settings.
    fn set_playback_setting(&self, key: &str, value: &SettingValue) {
        let _ = (key, value);
    }
    /// A server or library default.
    fn set_server_setting(&self, key: &str, value: &SettingValue) {
        let _ = (key, value);
    }
    /// `KOWNIP_ACQUISITION_REQUIRE_APPROVAL`.
    fn set_requests_need_approval(&self, on: bool) {
        let _ = on;
    }
    /// A sign-in setting: `KOWNIP_SERVER_PUBLIC_URL`, `KOWNIP_ACCOUNTS_SIGNIN_METHODS`
    /// or `KOWNIP_SIGNIN_ARTWORK`.
    fn set_signin_setting(&self, key: &str, value: &SettingValue) {
        let _ = (key, value);
    }
    /// A task scheduler setting: lane sizes, aging, retention, the TMDB
    /// limiter.
    fn set_task_setting(&self, key: &str, value: &SettingValue) {
        let _ = (key, value);
    }
    /// `KOWNIP_METADATA_PROVIDER`: tmdb, tvdb or hybrid.
    fn set_metadata_provider(&self, choice: &str) {
        let _ = choice;
    }
    /// A secret setting after a change (a metadata provider's API key, the
    /// metrics token): the stored value, or the environment, key file or
    /// built-in one after a reset. Empty means none.
    fn set_secret(&self, key: &str, secret: &Secret) {
        let _ = (key, secret);
    }
    /// A `KOWNIP_SEARCH_*` setting.
    fn set_search_setting(&self, key: &str, value: &SettingValue) {
        let _ = (key, value);
    }
    /// The five hardware acceleration settings in effect, after one patch
    /// changed any of them. Streams that start afterwards use them.
    fn set_hardware(&self, settings: HardwareSettings) {
        let _ = settings;
    }
    /// A `KOWNIP_EXPORT_STRM_*` setting, as text.
    fn set_export_setting(&self, key: &str, value: &SettingValue) {
        let _ = (key, value);
    }
    /// `KOWNIP_EXPORT_WEBDAV_ENABLED`.
    fn set_webdav_enabled(&self, on: bool) {
        let _ = on;
    }
    /// A NFS export setting: `KOWNIP_EXPORT_NFS_ENABLED`,
    /// `KOWNIP_EXPORT_NFS_PORT`, `KOWNIP_EXPORT_MOUNT_KEY` or
    /// `KOWNIP_EXPORT_MOUNT_PATH`.
    fn set_nfs_setting(&self, key: &str, value: &SettingValue) {
        let _ = (key, value);
    }
}

/// The five hardware acceleration settings in effect.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HardwareSettings {
    /// `KOWNIP_TRANSCODE_HWACCEL`.
    pub mode: String,
    /// `KOWNIP_TRANSCODE_HWACCEL_DEVICE`.
    pub device: String,
    /// `KOWNIP_TRANSCODE_HWACCEL_DECODE`.
    pub decode: String,
    /// `KOWNIP_TRANSCODE_HWACCEL_MAX_SESSIONS`.
    pub max_sessions: i64,
    /// `KOWNIP_TRANSCODE_HWACCEL_PREFER`.
    pub prefer: String,
}

/// Checks the settings of one feature that a patch would put in effect, before
/// anything is stored. [`crate::export::strm::Export`],
/// [`crate::platform::config::nfs::Nfs`] and [`crate::platform::tls::Tls`] implement it.
pub trait SettingsCheck: Send + Sync {
    /// Whether a change to `key` needs this check.
    fn covers(&self, key: &str) -> bool;
    /// `Ok` when the settings among `resolved` may be stored; else the key
    /// to blame and why.
    fn check<'a>(&'a self, resolved: &'a [Resolved])
        -> BoxFuture<'a, Result<(), (String, String)>>;
}

/// The process facts the service needs beyond the configuration.
#[derive(Default)]
pub struct Options {
    /// The transcode work dir the process started with, after stored values. A
    /// different value in effect means a restart is required.
    pub running_work_dir: String,
    /// The stored work dir that boot found unusable and ignored. Until it is
    /// changed, the settings report the environment or default value in its
    /// place.
    pub ignored_work_dir: String,
    /// The library roots the work dir must stay out of. `None` means there are
    /// no libraries to check against.
    pub libraries: Option<std::sync::Arc<dyn LibraryRoots>>,
    /// The value each start-up setting had when the process started, keyed by
    /// environment name and in canonical text form. A setting with a different
    /// value in effect needs a restart. Empty means nothing to compare.
    pub running: HashMap<String, String>,
    /// The checks; a patch runs each one that covers a changed key.
    /// Empty checks nothing.
    pub checks: Vec<std::sync::Arc<dyn SettingsCheck>>,
}

/// Merges stored values, the environment and defaults, and applies changes
/// live.
pub struct Service {
    cfg: Config,
    store: std::sync::Arc<dyn Stored>,
    applier: Option<std::sync::Arc<dyn Applier>>,
    lookup_env: LookupEnv,
    running_work_dir: String,
    ignored_work_dir: String,
    libraries: Option<std::sync::Arc<dyn LibraryRoots>>,
    running: HashMap<String, String>,
    checks: Vec<std::sync::Arc<dyn SettingsCheck>>,
    /// Serialises patches so a later one sees the earlier one.
    mu: tokio::sync::Mutex<()>,
}

impl Service {
    /// Builds the service over `cfg`, the configuration `load` built from the
    /// environment and defaults (before any stored values), and `store`.
    pub fn new(
        cfg: Config,
        store: std::sync::Arc<dyn Stored>,
        applier: Option<std::sync::Arc<dyn Applier>>,
        opts: Options,
    ) -> Service {
        Service {
            cfg,
            store,
            applier,
            lookup_env: Box::new(|key| std::env::var(key).ok()),
            running_work_dir: opts.running_work_dir,
            ignored_work_dir: opts.ignored_work_dir,
            libraries: opts.libraries,
            running: opts.running,
            checks: opts.checks,
            mu: tokio::sync::Mutex::new(()),
        }
    }

    /// Replaces the environment lookup; tests use it to pin a layer without
    /// touching the process environment.
    pub fn with_env_lookup(
        mut self,
        lookup: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Service {
        self.lookup_env = Box::new(lookup);
        self
    }

    /// Every setting with the value in effect and its source.
    pub async fn get(&self) -> Result<Vec<Resolved>, Failure> {
        let _guard = self.mu.lock().await;
        self.get_locked().await
    }

    async fn get_locked(&self) -> Result<Vec<Resolved>, Failure> {
        let mut stored = self.store.all().await.map_err(Failure::internal)?;
        if stored.get(WORK_DIR_KEY).map(String::as_str) == Some(self.ignored_work_dir.as_str()) {
            stored.remove(WORK_DIR_KEY);
        }
        let stored: HashMap<String, String> = stored.into_iter().collect();
        let lookup = &self.lookup_env;
        let mut resolved = resolve(&self.cfg, &stored, |key| lookup(key))
            .map_err(|e| Failure::internal(Error::new(format!("settings: resolve: {e}"))))?;
        for item in &mut resolved {
            if item.key() == WORK_DIR_KEY {
                item.restart_required = !same_path(item.value.text(), &self.running_work_dir);
            } else if item.setting.startup {
                if let Some(running) = self.running.get(item.key()) {
                    item.restart_required = item.setting.format(&item.value) != *running;
                }
            }
        }
        Ok(resolved)
    }

    /// Validates every key and value, stores the whole patch in one
    /// transaction, then applies each changed setting live. Nothing is stored
    /// or applied when any part is rejected.
    pub async fn patch(
        &self,
        patch: BTreeMap<String, Box<RawValue>>,
    ) -> Result<Vec<Resolved>, Failure> {
        let _guard = self.mu.lock().await;

        if patch.is_empty() {
            return Err(Failure::Api(
                api::bad_request(
                    api::ErrorCode::InvalidSetting,
                    "at least one setting is required",
                )
                .with_details(serde_json::json!({ "keys": Vec::<String>::new() })),
            ));
        }

        let mut changes = Vec::with_capacity(patch.len());
        for (key, raw) in &patch {
            let Some(setting) = config::lookup_setting(key) else {
                return Err(not_writable(key));
            };
            // One name per setting: the dotted registry name is for search and
            // display, and a patch that could use either would need a rule for
            // the two in one request.
            if *key != setting.key {
                return Err(Failure::Api(
                    api::bad_request(
                        api::ErrorCode::DottedSettingName,
                        format!("name the setting {}, not {key}", setting.key),
                    )
                    .with_details(serde_json::json!({ "key": key, "use": setting.key })),
                ));
            }
            if !setting.writable {
                return Err(not_writable(key));
            }
            let mut change = parse_change(&setting, raw)?;
            if setting.key == WORK_DIR_KEY && !change.remove {
                let raw_value = change
                    .value
                    .as_ref()
                    .map(|value| value.text().to_string())
                    .unwrap_or_default();
                let resolved = self.check_work_dir(&raw_value).await?;
                change.value = Some(SettingValue::Text(resolved));
            }
            if setting.key == MEDIA_DIR_KEY && !change.remove {
                let raw_value = change
                    .value
                    .as_ref()
                    .map(|value| value.text().to_string())
                    .unwrap_or_default();
                let resolved = check_media_dir(&raw_value)
                    .map_err(|reason| Failure::Api(invalid_value(MEDIA_DIR_KEY, &reason)))?;
                change.value = Some(SettingValue::Text(resolved));
            }
            if (setting.key == EXPORT_DIR_KEY
                || setting.key == crate::platform::config::nfs::PATH_KEY)
                && !change.remove
            {
                // Stored canonical, so the folder the checks see is the one
                // the export writes to. The other checks run below.
                let raw_value = change
                    .value
                    .as_ref()
                    .map(|value| value.text().to_string())
                    .unwrap_or_default();
                if !raw_value.is_empty() {
                    let canonical = canonical_dir(&raw_value)
                        .map_err(|reason| Failure::Api(invalid_value(&setting.key, &reason)))?;
                    change.value = Some(SettingValue::Text(canonical));
                }
            }
            changes.push(change);
        }

        let mut set: BTreeMap<String, String> = BTreeMap::new();
        let mut remove: Vec<String> = Vec::new();
        for change in &changes {
            if change.remove {
                remove.push(change.key.clone());
                continue;
            }
            if let Some(value) = &change.value {
                set.insert(change.key.clone(), change.setting.format(value));
            }
        }
        self.run_checks(&changes, &set, &remove).await?;

        self.store
            .apply(set, remove)
            .await
            .map_err(|e| Failure::internal(Error::new(format!("settings: patch: {e}"))))?;

        // Read the result back so a reset reports the environment or default it
        // fell back to, and each change applies the value in effect.
        let resolved = self.get_locked().await?;
        let by_key: HashMap<&str, &Resolved> = resolved.iter().map(|r| (r.key(), r)).collect();
        let mut hardware = false;
        for change in &changes {
            if let Some(r) = by_key.get(change.key.as_str()) {
                self.apply(r);
                hardware = hardware || change.key.starts_with("KOWNIP_TRANSCODE_HWACCEL");
            }
            if change.setting.setting_type == SettingType::Secret {
                self.apply_secret(change);
            }
        }
        // The hardware settings go to vod together: a new device re-probes, and
        // one call per patch means one probe whatever the number of keys.
        if hardware {
            if let Some(applier) = &self.applier {
                let text = |key: &str| {
                    by_key
                        .get(key)
                        .map(|r| r.value.text().to_string())
                        .unwrap_or_default()
                };
                let integer = |key: &str| by_key.get(key).map(|r| r.value.integer()).unwrap_or(0);
                applier.set_hardware(HardwareSettings {
                    mode: text("KOWNIP_TRANSCODE_HWACCEL"),
                    device: text("KOWNIP_TRANSCODE_HWACCEL_DEVICE"),
                    decode: text("KOWNIP_TRANSCODE_HWACCEL_DECODE"),
                    max_sessions: integer("KOWNIP_TRANSCODE_HWACCEL_MAX_SESSIONS"),
                    prefer: text("KOWNIP_TRANSCODE_HWACCEL_PREFER"),
                });
            }
        }
        Ok(resolved)
    }

    /// Sends a changed secret to the live components. A resolved secret
    /// carries no value, so it is read from the change itself: the new value,
    /// or the configuration's own after a reset.
    fn apply_secret(&self, change: &Change) {
        let Some(applier) = &self.applier else {
            return;
        };
        let secret = match &change.value {
            Some(value) => Secret::new(value.text()),
            None => config::secret_value(&self.cfg, &change.key),
        };
        applier.set_secret(&change.key, &secret);
    }

    /// Validates a new work dir and returns its resolved path, the one that is
    /// stored. Nothing is stored when it returns an error.
    async fn check_work_dir(&self, raw: &str) -> Result<String, Failure> {
        let roots = self.library_roots().await?;
        match prepare_work_dir(raw, &roots, &self.running_work_dir, false) {
            Ok((resolved, _created)) => Ok(resolved),
            Err(reason) => Err(Failure::Api(invalid_value(WORK_DIR_KEY, &reason))),
        }
    }

    /// Checks the settings the patch (`changes`, as `set` and `remove`) would
    /// put in effect, with each check that covers a changed key. Nothing is stored when it returns an error.
    async fn run_checks(
        &self,
        changes: &[Change],
        set: &BTreeMap<String, String>,
        remove: &[String],
    ) -> Result<(), Failure> {
        let checks: Vec<&std::sync::Arc<dyn SettingsCheck>> = self
            .checks
            .iter()
            .filter(|check| changes.iter().any(|c| check.covers(&c.key)))
            .collect();
        if checks.is_empty() {
            return Ok(());
        }
        let mut stored = self.store.all().await.map_err(Failure::internal)?;
        for key in remove {
            stored.remove(key);
        }
        stored.extend(set.iter().map(|(k, v)| (k.clone(), v.clone())));
        let stored: HashMap<String, String> = stored.into_iter().collect();
        let lookup = &self.lookup_env;
        let resolved = resolve(&self.cfg, &stored, |key| lookup(key))
            .map_err(|e| Failure::internal(Error::new(format!("settings: resolve: {e}"))))?;
        for check in checks {
            check
                .check(&resolved)
                .await
                .map_err(|(key, reason)| Failure::Api(invalid_value(&key, &reason)))?;
        }
        Ok(())
    }

    async fn library_roots(&self) -> Result<Vec<String>, Failure> {
        let Some(libraries) = &self.libraries else {
            return Ok(Vec::new());
        };
        libraries
            .root_paths()
            .await
            .map_err(|e| Failure::internal(Error::new(format!("settings: library roots: {e}"))))
    }

    /// Sends one effective value to the live components. It runs after the
    /// store committed, so the API and the process agree. The transcode work
    /// dir has no case: vod takes it when its engine is built.
    fn apply(&self, r: &Resolved) {
        let Some(applier) = &self.applier else {
            return;
        };
        match r.key() {
            "KOWNIP_SERVER_LOG_LEVEL" => applier.set_log_level(Level::parse(r.value.text())),
            key if key.starts_with("KOWNIP_LOGS_") => applier.set_logs_setting(key, &r.value),
            "KOWNIP_TRANSCODE_MAX_STREAMS" => applier.set_transcode_max_streams(r.value.integer()),
            "KOWNIP_TRANSCODE_MAX_CONCURRENT" => {
                applier.set_transcode_max_concurrent(r.value.integer())
            }
            "KOWNIP_PLAYBACK_LINK_TTL" => {
                if let Ok(d) = Duration::parse(r.value.text()) {
                    applier.set_playback_link_ttl(d);
                }
            }
            "KOWNIP_METADATA_PROVIDER" => applier.set_metadata_provider(r.value.text()),
            "KOWNIP_ACQUISITION_REQUIRE_APPROVAL" => {
                applier.set_requests_need_approval(r.value.text() == "true")
            }
            "KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_LANGUAGE"
            | "KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_MODE"
            | "KOWNIP_PLAYBACK_AUDIO_DEFAULT_LANGUAGE"
            | "KOWNIP_PLAYBACK_AUDIO_USE_DEFAULT_TRACK"
            | "KOWNIP_PLAYBACK_RESUME_MIN_PERCENT"
            | "KOWNIP_PLAYBACK_RESUME_MAX_PERCENT" => {
                applier.set_playback_setting(r.key(), &r.value)
            }
            "KOWNIP_SERVER_PUBLIC_URL"
            | "KOWNIP_ACCOUNTS_SIGNIN_METHODS"
            | "KOWNIP_SIGNIN_ARTWORK" => applier.set_signin_setting(r.key(), &r.value),
            "KOWNIP_SERVER_NAME"
            | "KOWNIP_SERVER_TRUSTED_PROXIES"
            | "KOWNIP_SERVER_TIMEZONE"
            | "KOWNIP_LIBRARIES_DEFAULT_SCAN_SCHEDULE" => {
                applier.set_server_setting(r.key(), &r.value)
            }
            "KOWNIP_JOBS_WORKERS"
            | "KOWNIP_JOBS_DISK_SLOTS"
            | "KOWNIP_JOBS_CPU_SLOTS"
            | "KOWNIP_JOBS_TMDB_SLOTS"
            | "KOWNIP_JOBS_AGE_AFTER"
            | "KOWNIP_JOBS_KEEP"
            | "KOWNIP_JOBS_MAX_AGE"
            | "KOWNIP_JOBS_LOG_MAX_AGE"
            | "KOWNIP_METADATA_CHANGES_SCHEDULE"
            | "KOWNIP_METADATA_SWEEP_SCHEDULE"
            | "KOWNIP_JOBS_PRUNE_SCHEDULE"
            | "KOWNIP_METADATA_TMDB_RATE"
            | "KOWNIP_METADATA_TMDB_BURST"
            | "KOWNIP_METADATA_TMDB_TASK_SHARE" => applier.set_task_setting(r.key(), &r.value),
            "KOWNIP_METADATA_STILLS"
            | "KOWNIP_METADATA_STILLS_MAX_SIZE"
            | "KOWNIP_METADATA_STILLS_MAX_AGE"
            | "KOWNIP_METADATA_EPISODES_WITHOUT_FILES" => {
                applier.set_search_setting(r.key(), &r.value)
            }
            key if key.starts_with("KOWNIP_SEARCH_") => {
                applier.set_search_setting(r.key(), &r.value)
            }
            "KOWNIP_EXPORT_WEBDAV_ENABLED" => applier.set_webdav_enabled(r.value.text() == "true"),
            crate::platform::config::nfs::ENABLED_KEY
            | crate::platform::config::nfs::PORT_KEY
            | crate::platform::config::nfs::MOUNT_KEY_KEY
            | crate::platform::config::nfs::PATH_KEY => applier.set_nfs_setting(r.key(), &r.value),
            key if key.starts_with(EXPORT_PREFIX) => applier.set_export_setting(key, &r.value),
            _ => {}
        }
    }
}

/// The prefix of the `.strm` export settings.
pub(crate) const EXPORT_PREFIX: &str = "KOWNIP_EXPORT_STRM_";
/// The export folder; [`crate::export::strm::DIR_KEY`].
pub(crate) const EXPORT_DIR_KEY: &str = "KOWNIP_EXPORT_STRM_DIR";
/// The public URL, the export's default base URL.
pub(crate) const PUBLIC_URL_KEY: &str = "KOWNIP_SERVER_PUBLIC_URL";

fn not_writable(key: &str) -> Failure {
    Failure::Api(
        api::bad_request(
            api::ErrorCode::InvalidSetting,
            format!("{key} is not a writable setting"),
        )
        .with_details(serde_json::json!({ "key": key })),
    )
}

/// One validated patch entry.
struct Change {
    key: String,
    setting: Setting,
    value: Option<SettingValue>,
    remove: bool,
}

/// Validates one patch entry. A JSON null resets the key.
fn parse_change(setting: &Setting, raw: &RawValue) -> Result<Change, Failure> {
    let text = raw.get().trim();
    if text == "null" {
        return Ok(Change {
            key: setting.key.clone(),
            setting: setting.clone(),
            value: None,
            remove: true,
        });
    }
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| {
        Failure::internal(Error::new(format!("settings: decode {}: {e}", setting.key)))
    })?;
    let parsed = match setting.setting_type {
        SettingType::Integer => {
            let Some(n) = value.as_i64() else {
                return Err(Failure::Api(invalid_value(
                    &setting.key,
                    "must be an integer",
                )));
            };
            setting.parse(&n.to_string())
        }
        _ => {
            let Some(text) = value.as_str() else {
                return Err(Failure::Api(invalid_value(
                    &setting.key,
                    "must be a string",
                )));
            };
            setting.parse(text)
        }
    };
    match parsed {
        Ok(value) => Ok(Change {
            key: setting.key.clone(),
            setting: setting.clone(),
            value: Some(value),
            remove: false,
        }),
        Err(e) => Err(Failure::Api(invalid_value(&setting.key, e.message()))),
    }
}

pub(crate) fn invalid_value(key: &str, reason: &str) -> api::Error {
    api::bad_request(api::ErrorCode::InvalidValue, format!("{key}: {reason}"))
        .with_details(serde_json::json!({ "key": key, "reason": reason }))
}

/// The layer an effective value came from, for tests.
pub fn source_of(resolved: &[Resolved], key: &str) -> Option<Source> {
    resolved.iter().find(|r| r.key() == key).map(|r| r.source)
}
