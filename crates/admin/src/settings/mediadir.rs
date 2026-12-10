//! Checks `KOWNIP_MEDIA_DIR` before it is stored: the folder the admin folder
//! browser opens at when an admin adds a library.

use std::path::Path;

use moss_platform::paths::resolve_dir;

/// The media folder setting.
pub const MEDIA_DIR_KEY: &str = "KOWNIP_MEDIA_DIR";

/// Checks `raw` as the media folder and returns its resolved path, the value
/// that is stored. The path must be absolute and name a directory that kownip
/// can read. Nothing is created or written.
pub fn check_media_dir(raw: &str) -> Result<String, String> {
    if !Path::new(raw).is_absolute() {
        return Err("must be an absolute path".to_string());
    }
    let resolved = resolve_dir(raw).map_err(|e| format!("cannot resolve the path: {e}"))?;
    match std::fs::metadata(&resolved) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err("the folder does not exist".to_string())
        }
        Err(e) => return Err(format!("cannot read the folder: {e}")),
        Ok(meta) if !meta.is_dir() => return Err("is not a directory".to_string()),
        Ok(_) => {}
    }
    std::fs::read_dir(&resolved).map_err(|e| format!("cannot read the folder: {e}"))?;
    Ok(resolved)
}
