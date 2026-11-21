//! The settings file: the non-secret server settings an admin changed, kept in
//! `settings.toml`.
//!
//! moss reads the file once at start and keeps the parsed values in memory.
//! Reads come from memory. The file is only written while moss runs: a hand
//! edit made then is overwritten by the next save, and an edit made between
//! runs is read at the next start. Secrets and user preferences never go in
//! this file.
//!
//! Layout: one table per settings page, one entry per setting, as in the
//! registry name without its `admin.settings.` prefix:
//!
//! ```toml
//! [playback]
//! link_ttl = "6h"
//! ```

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::platform::config::{self, Setting, SettingType};

use super::service::{BoxFuture, Stored};
use super::Error;

/// The text at the top of a file moss writes.
const HEADER: &str = "# Written by kownip. While kownip runs, changes made here by hand are\n\
# overwritten at the next save from the admin portal; changes made while it\n\
# is stopped are read at the next start. API keys are not kept in this file.\n\n";

/// The settings file and the values read from it, keyed by environment name
/// with each value in its canonical text form.
pub struct FileStore {
    path: PathBuf,
    /// Held across a whole save, so two saves cannot interleave.
    state: Mutex<BTreeMap<String, String>>,
    existed: bool,
}

impl FileStore {
    /// Reads `path`. A missing file is an empty store, and [`FileStore::existed`]
    /// says so. A key moss does not know, a secret, a setting only the
    /// environment may set, or a value of the wrong type or range is an error
    /// that names the key.
    pub fn open(path: impl Into<PathBuf>) -> Result<FileStore, Error> {
        let path = path.into();
        let (values, existed) = match std::fs::read_to_string(&path) {
            Ok(text) => (parse(&text, &path)?, true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (BTreeMap::new(), false),
            Err(e) => {
                return Err(Error::new(format!(
                    "settings file {}: read: {e}",
                    path.display()
                )))
            }
        };
        Ok(FileStore {
            path,
            state: Mutex::new(values),
            existed,
        })
    }

    /// Whether the file was there when moss started.
    pub fn existed(&self) -> bool {
        self.existed
    }

    /// The file's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The values in memory, keyed by environment name.
    pub fn all(&self) -> BTreeMap<String, String> {
        self.state.lock().expect("settings file state").clone()
    }

    /// Sets and removes entries, writes the file, and only then changes the
    /// values in memory. Nothing changes when the write fails.
    pub fn apply(&self, set: &BTreeMap<String, String>, remove: &[String]) -> Result<(), Error> {
        let mut state = self.state.lock().expect("settings file state");
        let mut next = state.clone();
        for (key, value) in set {
            next.insert(key.clone(), value.clone());
        }
        for key in remove {
            next.remove(key);
        }
        write_atomic(&self.path, &render(&next)?)?;
        *state = next;
        Ok(())
    }

    /// Replaces every entry with `values`, as [`FileStore::apply`] does. The
    /// service uses it to put the file back after a later step failed.
    pub fn replace(&self, values: BTreeMap<String, String>) -> Result<(), Error> {
        let mut state = self.state.lock().expect("settings file state");
        write_atomic(&self.path, &render(&values)?)?;
        *state = values;
        Ok(())
    }
}

/// `(page, name)` of a setting in the file.
fn file_key(setting: &Setting) -> (&str, &str) {
    let short = setting
        .name
        .strip_prefix("admin.settings.")
        .unwrap_or(&setting.name);
    short.split_once('.').unwrap_or(("", short))
}

/// Whether a setting may be kept in the file.
fn in_file(setting: &Setting) -> bool {
    setting.setting_type != SettingType::Secret && setting.writable
}

/// Reads the text of a settings file.
fn parse(text: &str, path: &Path) -> Result<BTreeMap<String, String>, Error> {
    let at = |msg: String| Error::new(format!("settings file {}: {msg}", path.display()));
    let table: toml::Table = text.parse().map_err(|e| at(format!("{e}")))?;
    let known = config::settings();
    let mut out = BTreeMap::new();
    for (page, entries) in &table {
        let toml::Value::Table(entries) = entries else {
            return Err(at(format!("{page}: expected a [{page}] table")));
        };
        for (name, value) in entries {
            let label = format!("{page}.{name}");
            let Some(setting) = known
                .iter()
                .find(|s| file_key(s) == (page.as_str(), name.as_str()))
            else {
                return Err(at(format!("{label} is not a setting")));
            };
            if setting.setting_type == SettingType::Secret {
                return Err(at(format!(
                    "{label} is a secret; it is not kept in this file"
                )));
            }
            if !setting.writable {
                return Err(at(format!(
                    "{label} is set by the environment only ({})",
                    setting.key
                )));
            }
            let raw = match (setting.setting_type, value) {
                (SettingType::Integer, toml::Value::Integer(n)) => n.to_string(),
                (SettingType::Integer, _) => {
                    return Err(at(format!("{label} must be an integer")));
                }
                (_, toml::Value::String(text)) => text.clone(),
                _ => return Err(at(format!("{label} must be a string"))),
            };
            let parsed = setting
                .parse(&raw)
                .map_err(|e| at(format!("{label}: {}", e.message())))?;
            out.insert(setting.key.clone(), setting.format(&parsed));
        }
    }
    Ok(out)
}

/// The text of the file for `values`.
fn render(values: &BTreeMap<String, String>) -> Result<String, Error> {
    let mut pages: BTreeMap<String, toml::Table> = BTreeMap::new();
    for (key, raw) in values {
        let Some(setting) = config::lookup_setting(key) else {
            return Err(Error::new(format!("settings file: {key} is not a setting")));
        };
        if !in_file(&setting) {
            return Err(Error::new(format!(
                "settings file: {key} is not kept in the file"
            )));
        }
        let value = if setting.setting_type == SettingType::Integer {
            raw.parse::<i64>()
                .map(toml::Value::Integer)
                .map_err(|e| Error::new(format!("settings file: {key}: {e}")))?
        } else {
            toml::Value::String(raw.clone())
        };
        let (page, name) = file_key(&setting);
        pages
            .entry(page.to_string())
            .or_default()
            .insert(name.to_string(), value);
    }
    let mut root = toml::Table::new();
    for (page, entries) in pages {
        root.insert(page, toml::Value::Table(entries));
    }
    let body =
        toml::to_string(&root).map_err(|e| Error::new(format!("settings file: encode: {e}")))?;
    Ok(format!("{HEADER}{body}"))
}

/// Writes `text` to a temporary file next to `path`, then renames it over
/// `path`, so a crash leaves the old file or the new one and never half of
/// either. The file is private to the owner.
fn write_atomic(path: &Path, text: &str) -> Result<(), Error> {
    let fail = |what: &str, e: std::io::Error| {
        Error::new(format!("settings file {}: {what}: {e}", path.display()))
    };
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(dir) = dir {
        std::fs::create_dir_all(dir).map_err(|e| fail("create directory", e))?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp).map_err(|e| fail("create", e))?;
        // A leftover temp file from a crash keeps its old mode; set it again.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(|e| fail("set mode 0600", e))?;
        }
        file.write_all(text.as_bytes())
            .map_err(|e| fail("write", e))?;
        file.sync_all().map_err(|e| fail("sync", e))?;
        std::fs::rename(&tmp, path).map_err(|e| fail("replace", e))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// The environment names the settings table used before the `KOWNIP_*` rename,
/// with the names that replace them.
const LEGACY_KEYS: &[(&str, &str)] = &[
    ("MOSS_HTTP_ADDR", "KOWNIP_SERVER_HTTP_ADDR"),
    ("MOSS_DATA_DIR", "KOWNIP_SERVER_DATA_DIR"),
    ("MOSS_WEB_DIR", "KOWNIP_SERVER_WEB_DIR"),
    ("MOSS_DB_DRIVER", "KOWNIP_SERVER_DB_DRIVER"),
    ("MOSS_DB_DSN", "KOWNIP_SERVER_DB_DSN"),
    ("MOSS_LOG_LEVEL", "KOWNIP_SERVER_LOG_LEVEL"),
    (
        "MOSS_SEGMENT_DURATION_MS",
        "KOWNIP_TRANSCODE_SEGMENT_DURATION_MS",
    ),
    ("MOSS_PLAYBACK_LINK_TTL", "KOWNIP_PLAYBACK_LINK_TTL"),
    (
        "MOSS_SUBTITLE_DEFAULT_LANGUAGE",
        "KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_LANGUAGE",
    ),
    (
        "MOSS_SUBTITLE_DEFAULT_MODE",
        "KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_MODE",
    ),
    (
        "MOSS_AUDIO_DEFAULT_LANGUAGE",
        "KOWNIP_PLAYBACK_AUDIO_DEFAULT_LANGUAGE",
    ),
    (
        "MOSS_AUDIO_USE_DEFAULT_TRACK",
        "KOWNIP_PLAYBACK_AUDIO_USE_DEFAULT_TRACK",
    ),
    (
        "MOSS_RESUME_MIN_PERCENT",
        "KOWNIP_PLAYBACK_RESUME_MIN_PERCENT",
    ),
    (
        "MOSS_RESUME_MAX_PERCENT",
        "KOWNIP_PLAYBACK_RESUME_MAX_PERCENT",
    ),
    ("MOSS_SERVER_NAME", "KOWNIP_SERVER_NAME"),
    (
        "MOSS_LIBRARY_SCAN_INTERVAL",
        "KOWNIP_LIBRARIES_DEFAULT_SCAN_SCHEDULE",
    ),
    ("MOSS_METADATA_LANGUAGE", "KOWNIP_METADATA_LANGUAGE"),
    ("MOSS_METADATA_COUNTRY", "KOWNIP_METADATA_COUNTRY"),
    ("MOSS_FFMPEG_PATH", "KOWNIP_TRANSCODE_FFMPEG_PATH"),
    ("MOSS_TRANSCODE_WORK_DIR", "KOWNIP_TRANSCODE_WORK_DIR"),
    ("MOSS_TRANSCODE_CACHE_BYTES", "KOWNIP_TRANSCODE_CACHE_BYTES"),
    (
        "MOSS_TRANSCODE_MAX_CONCURRENT",
        "KOWNIP_TRANSCODE_MAX_CONCURRENT",
    ),
    ("MOSS_HWACCEL", "KOWNIP_TRANSCODE_HWACCEL"),
    ("MOSS_HWACCEL_DEVICE", "KOWNIP_TRANSCODE_HWACCEL_DEVICE"),
    ("MOSS_HWACCEL_DECODE", "KOWNIP_TRANSCODE_HWACCEL_DECODE"),
    (
        "MOSS_HWACCEL_MAX_SESSIONS",
        "KOWNIP_TRANSCODE_HWACCEL_MAX_SESSIONS",
    ),
    ("MOSS_HWACCEL_PREFER", "KOWNIP_TRANSCODE_HWACCEL_PREFER"),
    ("MOSS_TRANSCODE_MAX_STREAMS", "KOWNIP_TRANSCODE_MAX_STREAMS"),
    ("MOSS_TASK_WORKERS", "KOWNIP_JOBS_WORKERS"),
    ("MOSS_TASK_DISK_SLOTS", "KOWNIP_JOBS_DISK_SLOTS"),
    ("MOSS_TASK_CPU_SLOTS", "KOWNIP_JOBS_CPU_SLOTS"),
    ("MOSS_TASK_TMDB_SLOTS", "KOWNIP_JOBS_TMDB_SLOTS"),
    ("MOSS_TASK_AGE_AFTER", "KOWNIP_JOBS_AGE_AFTER"),
    ("MOSS_JOB_KEEP", "KOWNIP_JOBS_KEEP"),
    ("MOSS_JOB_MAX_AGE", "KOWNIP_JOBS_MAX_AGE"),
    ("MOSS_JOB_LOG_MAX_AGE", "KOWNIP_JOBS_LOG_MAX_AGE"),
    ("MOSS_TMDB_RATE", "KOWNIP_METADATA_TMDB_RATE"),
    ("MOSS_TMDB_BURST", "KOWNIP_METADATA_TMDB_BURST"),
    ("MOSS_TMDB_TASK_SHARE", "KOWNIP_METADATA_TMDB_TASK_SHARE"),
    ("MOSS_SESSION_TTL", "KOWNIP_ACCOUNTS_SESSION_TTL"),
    ("MOSS_SESSION_MAX_AGE", "KOWNIP_ACCOUNTS_SESSION_MAX_AGE"),
    ("MOSS_COOKIE_SECURE", "KOWNIP_ACCOUNTS_COOKIE_SECURE"),
    ("MOSS_TMDB_API_KEY", "KOWNIP_METADATA_TMDB_API_KEY"),
    (
        "MOSS_SEARCH_ONLINE_FOR_USERS",
        "KOWNIP_SEARCH_ONLINE_FOR_USERS",
    ),
    (
        "MOSS_SEARCH_ONLINE_PER_MINUTE",
        "KOWNIP_SEARCH_ONLINE_PER_MINUTE",
    ),
    (
        "MOSS_SEARCH_METADATA_MAX_AGE",
        "KOWNIP_SEARCH_METADATA_MAX_AGE",
    ),
    (
        "MOSS_SEARCH_ALIAS_LANGUAGES",
        "KOWNIP_SEARCH_ALIAS_LANGUAGES",
    ),
    (
        "MOSS_SEARCH_ALIAS_COUNTRIES",
        "KOWNIP_SEARCH_ALIAS_COUNTRIES",
    ),
];

/// What [`import_database_rows`] did with the rows it found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Imported {
    /// The settings now in the file.
    pub moved: Vec<String>,
    /// Rows that were dropped, each with the reason.
    pub dropped: Vec<(String, String)>,
}

/// The first start after the settings file was introduced: moves every
/// non-secret row of the settings table into the file, then deletes those rows.
/// Secret rows stay. A row that no longer names a writable setting, or whose
/// value no longer passes its rule, is dropped and reported. Does nothing when
/// the file already existed at start or the table holds no such row.
pub async fn import_database_rows(
    file: &FileStore,
    db: &super::store::Store,
) -> Result<Imported, Error> {
    let mut done = Imported::default();
    if file.existed() {
        return Ok(done);
    }
    let mut set = BTreeMap::new();
    let mut delete = Vec::new();
    for (old, value) in db.all().await? {
        let key = LEGACY_KEYS
            .iter()
            .find(|(legacy, _)| *legacy == old)
            .map_or(old.as_str(), |(_, new)| *new);
        let Some(setting) = config::lookup_setting(key) else {
            delete.push(old.clone());
            done.dropped.push((old, "not a setting".to_string()));
            continue;
        };
        if setting.setting_type == SettingType::Secret {
            continue;
        }
        delete.push(old.clone());
        if !setting.writable {
            done.dropped
                .push((old, "not a writable setting".to_string()));
            continue;
        }
        match setting.parse(&value) {
            Ok(parsed) => {
                set.insert(setting.key.clone(), setting.format(&parsed));
                done.moved.push(setting.key);
            }
            Err(e) => done.dropped.push((old, e.message().to_string())),
        }
    }
    if delete.is_empty() {
        return Ok(done);
    }
    // The file first: a crash between the two steps leaves rows that the next
    // start ignores, because the file now exists.
    file.apply(&set, &[])?;
    db.apply(&BTreeMap::new(), &delete).await?;
    Ok(done)
}

/// The persistence the service uses: non-secret values go to the settings
/// file, secrets stay in the database.
pub struct Split {
    file: std::sync::Arc<FileStore>,
    db: std::sync::Arc<dyn Stored>,
}

impl Split {
    /// Splits storage between `file` and `db`.
    pub fn new(file: std::sync::Arc<FileStore>, db: std::sync::Arc<dyn Stored>) -> Split {
        Split { file, db }
    }
}

/// Whether `key` names a secret setting.
fn is_secret(key: &str) -> Result<bool, Error> {
    config::lookup_setting(key)
        .map(|s| s.setting_type == SettingType::Secret)
        .ok_or_else(|| Error::new(format!("settings: {key} is not a setting")))
}

impl Stored for Split {
    /// The file's values and the database's secrets. A non-secret row left in
    /// the database is ignored: the first-boot move takes it into the file.
    fn all(&self) -> BoxFuture<'_, Result<BTreeMap<String, String>, Error>> {
        Box::pin(async move {
            let mut all = self.file.all();
            for (key, value) in self.db.all().await? {
                if is_secret(&key).unwrap_or(false) {
                    all.insert(key, value);
                }
            }
            Ok(all)
        })
    }

    /// Writes the file first, then the database. If the database write fails,
    /// the file goes back to what it held.
    fn apply(
        &self,
        set: BTreeMap<String, String>,
        remove: Vec<String>,
    ) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            let mut file_set = BTreeMap::new();
            let mut file_remove = Vec::new();
            let mut db_set = BTreeMap::new();
            let mut db_remove = Vec::new();
            for (key, value) in set {
                if is_secret(&key)? {
                    db_set.insert(key, value);
                } else {
                    file_set.insert(key, value);
                }
            }
            for key in remove {
                if is_secret(&key)? {
                    db_remove.push(key);
                } else {
                    file_remove.push(key);
                }
            }
            let before = self.file.all();
            let touches_file = !file_set.is_empty() || !file_remove.is_empty();
            if touches_file {
                self.file.apply(&file_set, &file_remove)?;
            }
            if !db_set.is_empty() || !db_remove.is_empty() {
                if let Err(e) = self.db.apply(db_set, db_remove).await {
                    if touches_file {
                        if let Err(undo) = self.file.replace(before) {
                            return Err(Error::new(format!(
                                "{e}; the settings file could not be put back: {undo}"
                            )));
                        }
                    }
                    return Err(e);
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
