//! The export tree: the one mapping from the catalog to the paths other apps
//! see (the `.strm` export, WebDAV, a local mount), so every way in shows the
//! same tree.
//!
//! - A file's export path is `<library folder>/<rel_path>`. An on-demand file's
//!   `rel_path` carries its video extension like any other file.
//! - A library folder is the library's name made safe for every OS
//!   ([`safe_name`]); two libraries with the same safe name are told apart by
//!   id order: the later gets ` (2)`, ` (3)` ([`library_folders`]).
//! - Only files that are not removed. Size is the catalog's recorded size
//!   (the stream size for an on-demand file) and the time is the catalog's.
//!
//! Sidecar subtitles are not in the tree: the catalog does not record them
//! (only a video's embedded tracks).
//!
//! The functions here are pure. [`load`] and [`folder`] read their input
//! from the catalog's rows only, never a source, and they write nothing.
//! Listing the tree never starts a Usenet or torrent read.

pub mod fs;

use std::collections::{HashMap, HashSet};

use moss_catalog::VideoFile;
use moss_platform::db::{self, Db};
use moss_platform::timestamp::Timestamp;

/// Names Windows reserves for devices, with or without an extension.
const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// A library, as the tree needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Library {
    /// The library id.
    pub id: String,
    /// The library's name.
    pub name: String,
}

/// A catalog file, as the tree needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    /// The video file id.
    pub id: String,
    /// The library it is in.
    pub library_id: String,
    /// Its path under the library root.
    pub rel_path: String,
    /// The recorded size in bytes.
    pub size: i64,
    /// The catalog's modified time.
    pub mtime: Timestamp,
    /// The catalog's version of the file.
    pub version: String,
    /// Whether the catalog marks it removed.
    pub removed: bool,
    /// Whether it is on-demand (it has a `stream_sources` row).
    pub on_demand: bool,
}

impl File {
    /// The tree's view of a catalog row.
    pub fn of(file: &VideoFile, on_demand: bool) -> File {
        File {
            id: file.id.clone(),
            library_id: file.library_id.clone(),
            rel_path: file.rel_path.clone(),
            size: file.size,
            mtime: file.mtime,
            version: file.version.clone(),
            removed: file.removed(),
            on_demand,
        }
    }
}

/// One file of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The video file id.
    pub file_id: String,
    /// The export path: `<library folder>/<path>`, `/`-separated.
    pub path: String,
    /// The size in bytes.
    pub size: u64,
    /// The modified time.
    pub modified: Timestamp,
    /// The catalog's version of the file.
    pub version: String,
    /// The library it is in.
    pub library_id: String,
    /// Whether moss streams it on demand (Usenet, a torrent) rather than
    /// reading it from disk.
    pub on_demand: bool,
}

impl Entry {
    /// The last segment of the path: the name the file is saved under.
    pub fn name(&self) -> &str {
        file_name(&self.path)
    }
}

/// The tree of `files` over `libraries`: every file that is not removed and
/// whose library is known, sorted by path.
pub fn entries(libraries: &[Library], files: &[File]) -> Vec<Entry> {
    entries_in(&library_folders(libraries), files)
}

/// [`entries`] with the library folders already made
/// ([`library_folders`]), so a caller that needs one library's files still
/// names its folder against every library.
pub fn entries_in(folders: &HashMap<String, String>, files: &[File]) -> Vec<Entry> {
    let mut out: Vec<Entry> = files
        .iter()
        .filter(|file| !file.removed)
        .filter_map(|file| {
            let folder = folders.get(&file.library_id)?;
            Some(Entry {
                file_id: file.id.clone(),
                path: format!("{folder}/{}", file.rel_path),
                size: file.size.max(0) as u64,
                modified: file.mtime,
                version: file.version.clone(),
                library_id: file.library_id.clone(),
                on_demand: file.on_demand,
            })
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// Each library's folder name, by library id. Libraries are taken in id
/// order; a safe name already taken (ignoring case, as Windows and macOS
/// do) gets ` (2)`, ` (3)`, ... until it is free.
pub fn library_folders(libraries: &[Library]) -> HashMap<String, String> {
    let mut sorted: Vec<&Library> = libraries.iter().collect();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    let mut taken = HashSet::new();
    let mut out = HashMap::new();
    for library in sorted {
        let base = safe_name(&library.name);
        let mut name = base.clone();
        let mut n = 2;
        while !taken.insert(name.to_lowercase()) {
            name = format!("{base} ({n})");
            n += 1;
        }
        out.insert(library.id.clone(), name);
    }
    out
}

/// `name` made safe as a file or folder name on every OS: `/ \ : * ? " < >
/// |` and control characters become `_`, trailing dots and spaces go, a
/// Windows reserved device name (`CON`, `nul.txt`, ...) gets `_` after its
/// stem, and an empty result is `_`.
pub fn safe_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let kept = out.trim_end_matches(['.', ' ']).len();
    out.truncate(kept);
    if out.is_empty() {
        return "_".to_string();
    }
    let (stem, rest) = match out.find('.') {
        Some(dot) => out.split_at(dot),
        None => (out.as_str(), ""),
    };
    if RESERVED
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(stem.trim_end()))
    {
        return format!("{stem}_{rest}");
    }
    out
}

/// The last `/`-separated segment of `path`.
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The whole tree, read from the database only ([`libraries`], [`files`]).
pub async fn load(db: &Db) -> Result<Vec<Entry>, db::Error> {
    let libraries = libraries(db).await?;
    let files = files(db).await?;
    Ok(entries(&libraries, &files))
}

/// Every library, from the database.
pub async fn libraries(db: &Db) -> Result<Vec<Library>, db::Error> {
    db.query("SELECT id, name FROM libraries")
        .fetch_all(db)
        .await?
        .iter()
        .map(|row| {
            Ok(Library {
                id: row.get("id")?,
                name: row.get("name")?,
            })
        })
        .collect()
}

/// The columns of a [`File`] row ([`file_of`]): the file and whether it has
/// a `stream_sources` row.
const FILE_SELECT: &str = "SELECT v.id, v.library_id, v.rel_path, v.size, v.mtime_ms, v.version, \
     s.file_id AS stream_id FROM video_files v LEFT JOIN stream_sources s ON s.file_id = v.id \
     WHERE v.removed_at IS NULL";

/// The files that are not removed, of every library. A read: the
/// catalog's rows only, never a source.
pub async fn files(db: &Db) -> Result<Vec<File>, db::Error> {
    db.query(FILE_SELECT)
        .fetch_all(db)
        .await?
        .iter()
        .map(file_of)
        .collect()
}

/// A [`File`] from a row of [`FILE_SELECT`].
fn file_of(row: &db::Row) -> Result<File, db::Error> {
    Ok(File {
        id: row.get("id")?,
        library_id: row.get("library_id")?,
        rel_path: row.get("rel_path")?,
        size: row.get("size")?,
        mtime: Timestamp(row.get("mtime_ms")?),
        version: row.get("version")?,
        removed: false,
        on_demand: row.get::<Option<String>>("stream_id")?.is_some(),
    })
}

/// One folder of a library, as a listing needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folder {
    /// The files directly in it.
    pub files: Vec<File>,
    /// Its subfolders: each name with the newest time of the files under it.
    pub folders: Vec<(String, Timestamp)>,
}

impl Folder {
    /// Whether no file is in or under it.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.folders.is_empty()
    }
}

/// The folder `dir` of library `library_id` (`""` for the library root,
/// else `/`-separated, no slash at either end): the files directly in it
/// and one row per subfolder. A read of the rows under `dir` only: a
/// `rel_path` range on the `(library_id, rel_path)` unique index, never
/// the whole library, and never a source. Folder segments of an export path
/// are the file's `rel_path` folders, so `dir` is a `rel_path` prefix.
pub async fn folder(db: &Db, library_id: &str, dir: &str) -> Result<Folder, db::Error> {
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    // The rest of `rel_path` after the prefix; SQL `substr` counts
    // characters from 1. The number is computed here, not user text.
    let rest = format!("substr(v.rel_path, {})", prefix.chars().count() + 1);
    let find = if db.is_postgres() { "strpos" } else { "instr" };
    let range = match prefix_end(&prefix) {
        // Byte order, so the range is exactly the prefix: SQLite compares
        // text as bytes; Postgres would use the locale collation.
        Some(_) if db.is_postgres() => {
            r#" AND v.rel_path COLLATE "C" >= ? AND v.rel_path COLLATE "C" < ?"#
        }
        Some(_) => " AND v.rel_path >= ? AND v.rel_path < ?",
        None => "",
    };
    let bind = |query: db::Query| match prefix_end(&prefix) {
        Some(end) => query.bind(prefix.clone()).bind(end),
        None => query,
    };
    let files = bind(
        db.query(&format!(
            "{FILE_SELECT} AND v.library_id = ?{range} AND {find}({rest}, '/') = 0"
        ))
        .bind(library_id),
    )
    .fetch_all(db)
    .await?
    .iter()
    .map(file_of)
    .collect::<Result<Vec<File>, db::Error>>()?;
    let folders = bind(
        db.query(&format!(
            "SELECT substr({rest}, 1, {find}({rest}, '/') - 1) AS name, \
             MAX(v.mtime_ms) AS newest FROM video_files v \
             WHERE v.removed_at IS NULL AND v.library_id = ?{range} AND {find}({rest}, '/') > 0 \
             GROUP BY name"
        ))
        .bind(library_id),
    )
    .fetch_all(db)
    .await?
    .iter()
    .map(|row| Ok((row.get("name")?, Timestamp(row.get("newest")?))))
    .collect::<Result<Vec<(String, Timestamp)>, db::Error>>()?;
    Ok(Folder { files, folders })
}

/// The smallest string greater than every string that starts with
/// `prefix`: its last character moved up by one (in code point order, which
/// is UTF-8 byte order). `None` for `""`, which every string starts with.
fn prefix_end(prefix: &str) -> Option<String> {
    let mut chars: Vec<char> = prefix.chars().collect();
    while let Some(last) = chars.pop() {
        let next = match last as u32 + 1 {
            0xD800 => Some('\u{E000}'),
            n => char::from_u32(n),
        };
        if let Some(next) = next {
            chars.push(next);
            return Some(chars.into_iter().collect());
        }
    }
    None
}

/// Every folder of library `library_id` that has a file under it: the
/// `rel_path` folders of its files that are not removed, and their parents
/// (`""`, the library folder, is not included). A read of the library's
/// rows only; the NFS export uses it to find the folder a handle names
/// after a restart.
pub async fn dirs(db: &Db, library_id: &str) -> Result<HashSet<String>, db::Error> {
    let rows = db
        .query("SELECT rel_path FROM video_files WHERE removed_at IS NULL AND library_id = ?")
        .bind(library_id)
        .fetch_all(db)
        .await?;
    let mut out = HashSet::new();
    for row in &rows {
        let rel: String = row.get("rel_path")?;
        let mut at = rel.as_str();
        // A parent already in the set has its own parents in it too.
        while let Some((parent, _)) = at.rsplit_once('/') {
            if !out.insert(parent.to_string()) {
                break;
            }
            at = parent;
        }
    }
    Ok(out)
}

/// The newest catalog time of each library's files that are not removed,
/// by library id. A library with no files is absent.
pub async fn newest(db: &Db) -> Result<HashMap<String, Timestamp>, db::Error> {
    db.query(
        "SELECT library_id, MAX(mtime_ms) AS newest FROM video_files \
         WHERE removed_at IS NULL GROUP BY library_id",
    )
    .fetch_all(db)
    .await?
    .iter()
    .map(|row| {
        Ok((
            row.get::<String>("library_id")?,
            Timestamp(row.get::<i64>("newest")?),
        ))
    })
    .collect()
}
