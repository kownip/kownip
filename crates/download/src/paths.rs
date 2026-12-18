//! Path mappings: a client in another container or on another machine reports
//! paths as it sees them (`/downloads/complete/X`); kownip may see the same
//! folder elsewhere (`/mnt/dl/complete/X`). Each download client keeps its own
//! list.

/// One mapping of a client: `remote_path` is `local_path` for kownip.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathMapping {
    /// The folder as the client reports it.
    pub remote_path: String,
    /// The same folder as kownip sees it.
    pub local_path: String,
}

/// `path` as kownip sees it. The mapping with the longest remote folder that
/// holds `path` wins; with none, `path` is returned as is. Folder names are
/// compared whole (`/data` does not match `/database`), and both `/` and `\`
/// separate folders, so a Windows client maps too.
pub fn map_path(mappings: &[PathMapping], path: &str) -> String {
    let mut best: Option<(&PathMapping, usize)> = None;
    for m in mappings {
        let remote = trim_end_sep(m.remote_path.trim());
        if strip_folder(path, remote).is_none() {
            continue;
        }
        if best.is_none_or(|(_, len)| remote.len() > len) {
            best = Some((m, remote.len()));
        }
    }
    let Some((m, len)) = best else {
        return path.to_string();
    };
    let rest = &path[len..];
    let rest = rest.trim_start_matches(['/', '\\']);
    let local = trim_end_sep(m.local_path.trim());
    if rest.is_empty() {
        return if local.is_empty() {
            "/".into()
        } else {
            local.into()
        };
    }
    let sep = if local.contains('\\') && !local.contains('/') {
        '\\'
    } else {
        '/'
    };
    let rest = if sep == '/' {
        rest.replace('\\', "/")
    } else {
        rest.replace('/', "\\")
    };
    format!("{local}{sep}{rest}")
}

fn trim_end_sep(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() && !path.is_empty() {
        ""
    } else {
        trimmed
    }
}

/// The rest of `path` after the folder `folder`, or `None` when `path` is
/// not inside it. An empty `folder` is the root and holds every absolute
/// path.
fn strip_folder<'a>(path: &'a str, folder: &str) -> Option<&'a str> {
    if folder.is_empty() {
        return path.starts_with(['/', '\\']).then_some(path);
    }
    let windows = folder.contains('\\') || folder.as_bytes().get(1) == Some(&b':');
    let head = path.get(..folder.len())?;
    let same = if windows {
        head.replace('\\', "/")
            .eq_ignore_ascii_case(&folder.replace('\\', "/"))
    } else {
        head == folder
    };
    if !same {
        return None;
    }
    let rest = &path[folder.len()..];
    (rest.is_empty() || rest.starts_with(['/', '\\'])).then_some(rest)
}
