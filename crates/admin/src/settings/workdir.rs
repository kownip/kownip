//! The transcode work dir check: what `KOWNIP_TRANSCODE_WORK_DIR` may name.
//! Port of `internal/admin/settings/workdir.go`.
//!
//! vod keeps its transcoded segments in the work dir, so the directory must be
//! one moss can create, write and never scan as media.

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

/// The one path setting the API may change.
pub const WORK_DIR_KEY: &str = "KOWNIP_TRANSCODE_WORK_DIR";

/// The file vod writes into a work dir it creates. vod clears a directory that
/// carries it at startup and refuses a non-empty one without it. The name must
/// match vod's `internal/transcode/store.markerName`.
pub const VOD_MARKER: &str = ".vod-transcode";

/// A future a library-root source returns.
pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// The root path of every library, so vod's segments are never placed where a
/// scan would index them. The app implements it over the catalog.
///
/// It is async because the catalog read is: the roots are read on every check,
/// so a library created or deleted meanwhile is seen (handoff O23).
pub trait LibraryRoots: Send + Sync {
    /// Every library root.
    fn root_paths(&self) -> BoxFuture<'_, Result<Vec<String>, String>>;
}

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

/// Bounds symlink hops in [`resolve_dir`], as the kernel does.
const MAX_SYMLINKS: usize = 40;

/// Returns the absolute path with symlinks and ".." resolved the way the
/// kernel resolves them: ".." after a symlink goes to the parent of the link's
/// target. The directory need not exist; the part after the first missing name
/// is kept as Go's `filepath.Join` cleans it. A relative `raw` is taken from
/// the working directory, as vod takes it.
pub fn resolve_dir(raw: &str) -> Result<String, String> {
    let raw = if Path::new(raw).is_absolute() {
        raw.to_string()
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(raw)
            .to_string_lossy()
            .into_owned()
    };
    resolve_path(&raw, 0)
}

fn resolve_path(raw: &str, hops: usize) -> Result<String, String> {
    if hops > MAX_SYMLINKS {
        return Err("too many levels of symbolic links".to_string());
    }
    let parts: Vec<&str> = raw.split('/').collect();
    let mut cur = PathBuf::from("/");
    for (i, part) in parts.iter().enumerate() {
        match *part {
            "" | "." => continue,
            ".." => {
                cur = cur.parent().map(Path::to_path_buf).unwrap_or(cur);
                continue;
            }
            _ => {}
        }
        let next = cur.join(part);
        let meta = match std::fs::symlink_metadata(&next) {
            Err(e) if e.kind() == ErrorKind::NotFound => {
                // The rest of the path cannot be resolved; Go cleans it
                // lexically, so a later ".." is applied here.
                let mut joined = next.clone();
                for rest in &parts[i + 1..] {
                    joined.push(rest);
                }
                return Ok(path_clean(&joined.to_string_lossy()));
            }
            Err(e) => return Err(e.to_string()),
            Ok(meta) => meta,
        };
        if !meta.file_type().is_symlink() {
            cur = next;
            continue;
        }
        let target = std::fs::read_link(&next).map_err(|e| e.to_string())?;
        let target = if target.is_absolute() {
            target
        } else {
            cur.join(target)
        };
        // The rest of the path is resolved from the target, so it is joined
        // unclean: a ".." after the link must see the target's real parent.
        let rest = parts[i + 1..].join("/");
        return resolve_path(&format!("{}/{}", target.to_string_lossy(), rest), hops + 1);
    }
    Ok(cur.to_string_lossy().into_owned())
}

/// Returns the absolute `raw` in the form a folder setting is stored and
/// checked in: the deepest part that exists, resolved by the kernel
/// (symlinks and `..`), then the missing names added back. `.` and empty
/// names go. A `..` among the missing names is refused: what it means
/// depends on what is created there later. So is a broken symlink where the
/// first missing name is, since creating the folder would follow it.
pub fn canonical_dir(raw: &str) -> Result<String, String> {
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err("must be an absolute path".to_string());
    }
    let parts: Vec<Component<'_>> = path.components().collect();
    for exists in (1..=parts.len()).rev() {
        let prefix: PathBuf = parts[..exists].iter().collect();
        let mut real = match std::fs::canonicalize(&prefix) {
            Ok(real) => real,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("cannot resolve {}: {e}", prefix.display())),
        };
        for (i, part) in parts[exists..].iter().enumerate() {
            match part {
                Component::Normal(name) => real.push(name),
                Component::CurDir => {}
                _ => {
                    return Err("must not use .. below a folder that does not exist yet".to_string())
                }
            }
            if i == 0 && std::fs::symlink_metadata(&real).is_ok() {
                return Err(format!("{} is a broken symbolic link", real.display()));
            }
        }
        return Ok(real.to_string_lossy().into_owned());
    }
    Err("cannot resolve the path".to_string())
}

/// Go's `filepath.Clean` for an absolute path.
fn path_clean(raw: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for part in raw.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            other => out.push(other.to_string()),
        }
    }
    format!("/{}", out.join("/"))
}

/// Whether two directory paths name the same place. An empty path matches only
/// an empty path.
pub fn same_path(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return a == b;
    }
    match (resolve_dir(a), resolve_dir(b)) {
        (Ok(ra), Ok(rb)) => ra == rb,
        _ => path_clean(a) == path_clean(b),
    }
}

/// Whether `path` is `root` or lies below it. It only cleans the two paths
/// (no symlinks followed): callers pass paths they have already resolved.
pub fn contains(root: &str, path: &str) -> bool {
    let root = path_clean(root);
    let path = path_clean(path);
    if root == "/" {
        return true;
    }
    path == root || path.starts_with(&format!("{root}/"))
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
