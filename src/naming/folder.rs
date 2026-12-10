//! The rules for a title folder's name.

/// The longest title folder name a request may pick, in bytes (the common
/// file system limit for one name).
pub(crate) const MAX_FOLDER_NAME: usize = 255;

/// Why `name` cannot be a title folder directly under a library root, or
/// `None` when it can: [`plain_folder`] (not empty, no `\`, no NUL, no `.`
/// or `..`), and one path segment (no `/`), no control characters, at most
/// [`MAX_FOLDER_NAME`] bytes.
pub(crate) fn folder_name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return Some("folder cannot be empty");
    }
    if name.len() > MAX_FOLDER_NAME {
        return Some("folder is longer than 255 bytes");
    }
    if name.contains('/') || name.contains('\\') {
        return Some("folder is one folder name: no / or \\");
    }
    if name.chars().any(char::is_control) {
        return Some("folder cannot hold control characters");
    }
    if !plain_folder(name) {
        return Some("folder cannot be . or ..");
    }
    None
}

/// Whether `folder` names a folder strictly inside a root.
pub(crate) fn plain_folder(folder: &str) -> bool {
    !folder.is_empty()
        && !folder.starts_with('/')
        && !folder.contains('\\')
        && !folder.contains('\0')
        && folder
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}
