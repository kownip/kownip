//! Remote path mappings: a client in another container or on another machine
//! reports paths as it sees them (`/downloads/complete/X`); moss may see the
//! same folder elsewhere (`/mnt/dl/complete/X`).

/// One mapping: on `host`, `remote_path` is `local_path` for moss.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RemotePathMapping {
    /// The client's host, as set on the client (case does not matter).
    pub host: String,
    /// The folder as the client reports it.
    pub remote_path: String,
    /// The same folder as moss sees it.
    pub local_path: String,
}

/// `path` as moss sees it. The mapping for `host` with the longest remote
/// folder that holds `path` wins; with none, `path` is returned as is. Folder
/// names are compared whole (`/data` does not match `/database`), and both
/// `/` and `\` separate folders, so a Windows client maps too.
pub fn map_path(mappings: &[RemotePathMapping], host: &str, path: &str) -> String {
    let mut best: Option<(&RemotePathMapping, usize)> = None;
    for m in mappings {
        if !m.host.trim().eq_ignore_ascii_case(host.trim()) {
            continue;
        }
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
