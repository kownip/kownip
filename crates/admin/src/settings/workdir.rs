//! The transcode work dir check: what `KOWNIP_TRANSCODE_WORK_DIR` may name.
//! Port of `internal/admin/settings/workdir.go`.
//!
//! vod keeps its transcoded segments in the work dir, so the directory must be
//! one moss can create, write and never scan as media.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use moss_platform::paths::{contains, path_clean, resolve_dir, same_path};

/// The one path setting the API may change.
pub const WORK_DIR_KEY: &str = "KOWNIP_TRANSCODE_WORK_DIR";

/// The file vod writes into a work dir it creates. vod clears a directory that
/// carries it at startup and refuses a non-empty one without it. The name must
/// match vod's `internal/transcode/store.markerName`.
pub const VOD_MARKER: &str = ".vod-transcode";

/// Reports why a stored work dir cannot be used at boot, or `Ok(())` when it
/// can. It applies the rules of a PATCH, except that a non-empty directory
/// carrying vod's marker is accepted, because vod clears it at startup. Nothing
/// is left behind: a directory created to test the path is removed again.
pub fn check_stored_work_dir(raw: &str, roots: &[String]) -> Result<(), String> {
    let (_, created) = prepare_work_dir(raw, roots, "", true)?;
    remove_dirs(&created);
    Ok(())
}

/// Checks `raw` as a work dir and returns its resolved path and the directories
/// it created, which the caller keeps or removes. `running` is the directory in
/// use, which may stay as it is. `adopt_marked` accepts a non-empty directory
/// that carries vod's marker.
pub(crate) fn prepare_work_dir(
    raw: &str,
    roots: &[String],
    running: &str,
    adopt_marked: bool,
) -> Result<(String, Vec<String>), String> {
    if !Path::new(raw).is_absolute() {
        return Err("must be an absolute path".to_string());
    }
    let resolved = resolve_dir(raw).map_err(|e| format!("cannot resolve the path: {e}"))?;
    check_library_roots(&resolved, roots)?;

    let mut created = Vec::new();
    match std::fs::metadata(&resolved) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            created =
                make_dirs(&resolved).map_err(|e| format!("cannot create the directory: {e}"))?;
        }
        Err(e) => return Err(format!("cannot read the directory: {e}")),
        Ok(meta) if !meta.is_dir() => return Err("is not a directory".to_string()),
        Ok(_) => check_reusable(&resolved, running, adopt_marked)?,
    }

    if let Err(e) = probe_writable(&resolved) {
        remove_dirs(&created);
        return Err(format!("the directory is not writable by kownip: {e}"));
    }
    Ok((resolved, created))
}

/// Accepts an existing directory that is the running one, is empty, or, when
/// `adopt_marked` is set, carries vod's marker.
fn check_reusable(dir: &str, running: &str, adopt_marked: bool) -> Result<(), String> {
    if same_path(dir, running) {
        return Ok(());
    }
    let entries = std::fs::read_dir(dir).map_err(|e| format!("cannot read the directory: {e}"))?;
    if entries.count() == 0 {
        return Ok(());
    }
    if adopt_marked && std::fs::metadata(Path::new(dir).join(VOD_MARKER)).is_ok() {
        return Ok(());
    }
    Err("the directory is not empty; choose an empty or new directory".to_string())
}

/// Refuses a directory that is a library root, inside one, or that contains
/// one. The scanner skips only hidden directories, so vod's segments inside a
/// library would be indexed as media.
fn check_library_roots(resolved: &str, roots: &[String]) -> Result<(), String> {
    for root in roots {
        let root_resolved =
            resolve_dir(root).map_err(|e| format!("settings: library root {root}: {e}"))?;
        if contains(&root_resolved, resolved) {
            return Err("must not be inside a library root".to_string());
        }
        if contains(resolved, &root_resolved) {
            return Err("must not contain a library root".to_string());
        }
    }
    Ok(())
}

/// Creates `dir` and any missing parents with mode 0700. Returns the
/// directories it created, outermost first, so a later failure can undo them.
fn make_dirs(dir: &str) -> Result<Vec<String>, String> {
    let mut missing: Vec<String> = Vec::new();
    let mut current = PathBuf::from(path_clean(dir));
    loop {
        match std::fs::metadata(&current) {
            Ok(_) => break,
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        missing.push(current.to_string_lossy().into_owned());
        match current.parent() {
            Some(parent) if parent != current => current = parent.to_path_buf(),
            _ => break,
        }
    }
    let mut created = Vec::new();
    for path in missing.iter().rev() {
        let created_dir = {
            use std::os::unix::fs::DirBuilderExt as _;
            std::fs::DirBuilder::new().mode(0o700).create(path)
        };
        if let Err(e) = created_dir {
            remove_dirs(&created);
            return Err(e.to_string());
        }
        created.push(path.clone());
    }
    Ok(created)
}

/// Deletes directories [`make_dirs`] created, innermost first. It only removes
/// empty directories, so nothing another process wrote is lost.
fn remove_dirs(created: &[String]) {
    for path in created.iter().rev() {
        let _ = std::fs::remove_dir(path);
    }
}

/// Creates and removes a file in `dir` to prove moss can write there.
fn probe_writable(dir: &str) -> Result<(), String> {
    let base = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    for attempt in 0..100u32 {
        let name = Path::new(dir).join(format!(
            ".moss-write-probe-{}-{base}-{attempt}",
            std::process::id()
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&name)
        {
            Ok(file) => {
                drop(file);
                return std::fs::remove_file(&name).map_err(|e| e.to_string());
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("cannot create a probe file".to_string())
}
