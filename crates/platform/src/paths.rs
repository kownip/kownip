//! Folder paths as settings name them: resolved the way the kernel resolves
//! them, canonical, compared and nested. The transcode work dir, the media
//! folders and the export folders are checked with these rules.

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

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
pub fn path_clean(raw: &str) -> String {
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
