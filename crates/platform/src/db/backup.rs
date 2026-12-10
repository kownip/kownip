//! Snapshots of the SQLite database, written with `VACUUM INTO`.
//!
//! A copy of the database file is not a backup: in WAL mode the newest commits
//! can still be in `moss.db-wal`. `VACUUM INTO` writes one consistent,
//! self-contained file from a live database while other connections keep
//! working.
//!
//! A snapshot is named `moss-<UTC time>-<label>.db`. It is first written as
//! `<name>.partial` and renamed when complete, so a crash or a full disk never
//! leaves a half-written file under a snapshot name. Postgres is not handled
//! here: use `pg_dump`.

use std::path::{Path, PathBuf};

use super::{Db, Error};
use crate::timestamp::Timestamp;

/// The folder in the data directory that holds the snapshots.
pub const DIR: &str = "backups";
/// How many snapshots of each label are kept.
pub const KEEP: usize = 7;
/// The label of the snapshot taken before migrations run.
pub const LABEL_PRE_MIGRATE: &str = "pre-migrate";
/// The label of the daily snapshot.
pub const LABEL_DAILY: &str = "daily";

const PREFIX: &str = "moss-";
const SUFFIX: &str = ".db";
const PARTIAL: &str = ".partial";

/// The snapshot folder of the data directory `data_dir`.
pub fn dir(data_dir: &str) -> PathBuf {
    Path::new(data_dir).join(DIR)
}

/// Writes a snapshot of `db` into `dir` and returns its path. `label` must be
/// one word of `[a-z-]`; it groups snapshots for [`prune`].
pub async fn snapshot(db: &Db, dir: &Path, label: &str, now: Timestamp) -> Result<PathBuf, Error> {
    if db.is_postgres() {
        return Err(Error::Message(
            "backup: snapshots need the sqlite database".to_string(),
        ));
    }
    std::fs::create_dir_all(dir)
        .map_err(|e| Error::Message(format!("backup: create {}: {e}", dir.display())))?;
    let name = file_name(now, label);
    let path = dir.join(&name);
    let partial = dir.join(format!("{name}{PARTIAL}"));
    // `VACUUM INTO` refuses a target that exists. A leftover from a crash is
    // not a snapshot.
    remove_if_present(&partial)?;
    let target = partial.to_string_lossy().into_owned();
    if let Err(e) = db.query("VACUUM INTO ?").bind(target).execute(db).await {
        let _ = std::fs::remove_file(&partial);
        return Err(Error::query(format!("backup: write {name}"), e));
    }
    if let Err(e) = std::fs::rename(&partial, &path) {
        let _ = std::fs::remove_file(&partial);
        return Err(Error::Message(format!("backup: finish {name}: {e}")));
    }
    Ok(path)
}

/// Deletes all but the newest `keep` snapshots of each label in `dir`, and
/// any `.partial` file. Returns the deleted paths. A missing folder is empty.
pub fn prune(dir: &Path, keep: usize) -> Result<Vec<PathBuf>, Error> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(Error::Message(format!(
                "backup: read {}: {e}",
                dir.display()
            )))
        }
    };
    let mut by_label: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    let mut deleted = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(PREFIX) && name.ends_with(PARTIAL) {
            remove_if_present(&entry.path())?;
            deleted.push(entry.path());
            continue;
        }
        if let Some((_, label)) = parse_name(&name) {
            by_label.entry(label.to_string()).or_default().push(name);
        }
    }
    for names in by_label.values_mut() {
        // The time comes first and sorts as text, so the newest is last.
        names.sort_unstable();
        let excess = names.len().saturating_sub(keep);
        for name in &names[..excess] {
            let path = dir.join(name);
            remove_if_present(&path)?;
            deleted.push(path);
        }
    }
    Ok(deleted)
}

/// `moss-<UTC time to the millisecond>-<label>.db`.
fn file_name(now: Timestamp, label: &str) -> String {
    let at = chrono::DateTime::from_timestamp_millis(now.0).unwrap_or_default();
    format!(
        "{PREFIX}{}-{label}{SUFFIX}",
        at.format("%Y%m%dT%H%M%S%.3fZ")
    )
}

/// The time text and the label of a snapshot name, or `None` for any other
/// file.
fn parse_name(name: &str) -> Option<(&str, &str)> {
    let rest = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    let (time, label) = rest.split_once('-')?;
    (!time.is_empty() && !label.is_empty()).then_some((time, label))
}

fn remove_if_present(path: &Path) -> Result<(), Error> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::Message(format!(
            "backup: remove {}: {e}",
            path.display()
        ))),
    }
}

#[cfg(test)]
#[path = "backup_tests.rs"]
mod tests;
