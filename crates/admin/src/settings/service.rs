//! The settings service: merges stored values, the environment and defaults,
//! and applies changes live. Port of `internal/admin/settings/service.go`.

use std::collections::{BTreeMap, HashMap};

use serde_json::value::RawValue;

use moss_platform::api::{self, Failure};
use moss_platform::config::{
    BoxFuture, Resolved, Setting, SettingType, SettingValue, Settings, SettingsCheck, Source,
};
use moss_platform::secrets::Secret;

use super::mediadir::{check_media_dir, MEDIA_DIR_KEY};
use super::workdir::{prepare_work_dir, WORK_DIR_KEY};
use super::Error;
use moss_platform::paths::{canonical_dir, same_path, LibraryRoots};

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

/// Receives the changes of a patch once they are validated and stored.
pub trait Applier: Send + Sync {
    /// Applies the settings named in `changed`, with their values among
    /// `resolved`, without interrupting work started under the old ones.
    /// `resolved` holds every setting in effect. A changed secret is among
    /// `changed` too, but its value only comes through
    /// [`Applier::set_secret`].
    fn apply(&self, resolved: &[Resolved], changed: &[&str]);
    /// A secret setting after a change: the stored value, or the environment,
    /// key file or built-in one after a reset. Empty means none.
    fn set_secret(&self, key: &str, secret: &Secret);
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
    settings: std::sync::Arc<dyn Settings>,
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
    /// Builds the service over `settings`, the list with the environment and
    /// defaults (before any stored values), and `store`.
    pub fn new(
        settings: std::sync::Arc<dyn Settings>,
        store: std::sync::Arc<dyn Stored>,
        applier: Option<std::sync::Arc<dyn Applier>>,
        opts: Options,
    ) -> Service {
        Service {
            settings,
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

    /// The settings list.
    pub fn settings(&self) -> &dyn Settings {
        &*self.settings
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
        let mut resolved = self
            .settings
            .resolve(&stored, &|key| lookup(key))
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
                    crate::codes::INVALID_SETTING,
                    "at least one setting is required",
                )
                .with_details(serde_json::json!({ "keys": Vec::<String>::new() })),
            ));
        }

        let mut changes = Vec::with_capacity(patch.len());
        for (key, raw) in &patch {
            let Some(setting) = self.settings.find(key) else {
                return Err(not_writable(key));
            };
            // One name per setting: the dotted registry name is for search and
            // display, and a patch that could use either would need a rule for
            // the two in one request.
            if *key != setting.key {
                return Err(Failure::Api(
                    api::bad_request(
                        crate::codes::DOTTED_SETTING_NAME,
                        format!("name the setting {}, not {key}", setting.key),
                    )
                    .with_details(serde_json::json!({ "key": key, "use": setting.key })),
                ));
            }
            if !setting.writable {
                return Err(not_writable(key));
            }
            let mut change = parse_change(setting, raw)?;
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
            if setting.canonical_dir && !change.remove {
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
        if let Some(applier) = &self.applier {
            let changed: Vec<&str> = changes.iter().map(|c| c.key.as_str()).collect();
            applier.apply(&resolved, &changed);
            for change in &changes {
                if change.setting.setting_type == SettingType::Secret {
                    applier.set_secret(&change.key, &self.secret(change));
                }
            }
        }
        Ok(resolved)
    }

    /// The value of a changed secret. A resolved secret carries no value, so
    /// it is read from the change itself: the new value, or the
    /// configuration's own after a reset.
    fn secret(&self, change: &Change) -> Secret {
        match &change.value {
            Some(value) => Secret::new(value.text()),
            None => self.settings.secret(&change.key),
        }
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
        let resolved = self
            .settings
            .resolve(&stored, &|key| lookup(key))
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
}

fn not_writable(key: &str) -> Failure {
    Failure::Api(
        api::bad_request(
            crate::codes::INVALID_SETTING,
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
    api::bad_request(crate::codes::INVALID_VALUE, format!("{key}: {reason}"))
        .with_details(serde_json::json!({ "key": key, "reason": reason }))
}

/// The layer an effective value came from, for tests.
pub fn source_of(resolved: &[Resolved], key: &str) -> Option<Source> {
    resolved.iter().find(|r| r.key() == key).map(|r| r.source)
}
