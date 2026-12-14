//! Stored post lists (`.layout` blobs) and the shared cache of parsed ones.
//!
//! An on-demand Usenet file's post list (its `Source`) is a blob in the Usenet engine's
//! own folder, `<data dir>/usenet/layouts/` by default: never in a media library.
//!
//! ```text
//! <dir>/3f/a2/3fa2c9...<file id>.layout       (first four characters of the file id)
//!
//! "KWLY" | format:u16 LE | header length:u32 LE | header (JSON) | body (zstd)
//! ```
//!
//! - The **header** is read without the body: it names the file the blob belongs to, so
//!   the catalog rows can be rebuilt from the blobs alone.
//! - The **body** is `Source::to_compact`, compressed with zstd level 1 (higher levels
//!   gain nothing on message-ids) with zstd's content checksum, so a damaged body is
//!   refused, never misread. Its [`layout_key`] is computed once, when it is written, and
//!   kept in the header (hashing on every read would cost more than decompressing).
//! - A blob is written as `<name>.partial`, synced, then renamed: a crash leaves no
//!   half-written blob under a real name.
//!
//! The store does blocking file I/O: call it from a blocking thread.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use moss_usenet::plan::Source;
use quick_cache::Weighter;
use serde::{Deserialize, Serialize};

/// The first bytes of every blob.
pub const MAGIC: &[u8; 4] = b"KWLY";
/// The container format this build writes and reads.
pub const FORMAT: u16 = 1;
/// The extension of a blob.
pub const EXTENSION: &str = "layout";
/// The extension of a blob still being written.
const PARTIAL: &str = "partial";
/// zstd level: 1 is as small as any level on message-ids, and the fastest.
const LEVEL: i32 = 1;
/// The longest header accepted (a header is a few hundred bytes).
const MAX_HEADER: u32 = 1 << 20;

/// What a blob says about the file it belongs to. Read without the body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutHeader {
    /// The database the file is in (its `database_instance` id). The blob
    /// reconcile removes a blob of this database with no file, and keeps one of
    /// another database (a database made again) for the file to come back.
    #[serde(default)]
    pub database: String,
    /// The catalog file (`video_files.id`); also the blob's name.
    pub file_id: String,
    /// The library the file is in, and its root when written (found by root when the
    /// id is gone).
    pub library_id: String,
    pub library_root: String,
    /// The file's path under the library root.
    pub rel_path: String,
    /// The file's path in its release.
    pub name: String,
    /// The stream's size in bytes (`Source::len`).
    pub size: u64,
    /// The engine job the file came from (`usenet_downloads.download_id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    /// The hash of the body ([`layout_key`]).
    pub layout_key: String,
    /// The import's target (the grab's `Target` JSON): the title the file is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<serde_json::Value>,
}

/// Why a blob cannot be written or read.
#[derive(Debug, thiserror::Error)]
pub enum LayoutError {
    #[error("no layout is stored for this file")]
    Missing,
    #[error("not a usable file id for a layout: {0:?}")]
    BadId(String),
    #[error("layout I/O: {0}")]
    Io(#[from] io::Error),
    #[error("not a layout blob")]
    Magic,
    #[error("layout blob format {0} is not supported (this build reads format {FORMAT})")]
    Format(u16),
    #[error("layout blob header: {0}")]
    Header(String),
    #[error("layout blob body: {0}")]
    Body(String),
}

/// The key of a post list: a short hash of its compact form. Fast-start and the health
/// checks name a file's data by it.
pub fn layout_key(compact: &[u8]) -> String {
    use sha2::Digest as _;
    hex::encode(&sha2::Sha256::digest(compact)[..12])
}

/// The blob of `source`, with `header.layout_key` and `header.size` set from it.
pub fn encode(header: &LayoutHeader, source: &Source) -> Result<Vec<u8>, LayoutError> {
    let compact = source.to_compact();
    let header = LayoutHeader {
        layout_key: layout_key(&compact),
        size: source.len(),
        ..header.clone()
    };
    let head = serde_json::to_vec(&header).map_err(|e| LayoutError::Header(e.to_string()))?;
    let mut compressor = zstd::bulk::Compressor::new(LEVEL)?;
    compressor.include_checksum(true)?;
    let body = compressor.compress(&compact)?;
    let mut out = Vec::with_capacity(10 + head.len() + body.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT.to_le_bytes());
    out.extend_from_slice(&(head.len() as u32).to_le_bytes());
    out.extend_from_slice(&head);
    out.extend_from_slice(&body);
    Ok(out)
}

/// The header of a blob that starts with `bytes`, and where its body starts.
fn header_of(mut input: impl Read) -> Result<(LayoutHeader, usize), LayoutError> {
    let mut fixed = [0u8; 10];
    read_exact(&mut input, &mut fixed)?;
    if &fixed[..4] != MAGIC {
        return Err(LayoutError::Magic);
    }
    let format = u16::from_le_bytes([fixed[4], fixed[5]]);
    if format != FORMAT {
        return Err(LayoutError::Format(format));
    }
    let len = u32::from_le_bytes([fixed[6], fixed[7], fixed[8], fixed[9]]);
    if len > MAX_HEADER {
        return Err(LayoutError::Header(format!("{len} bytes is too long")));
    }
    let mut head = vec![0u8; len as usize];
    read_exact(&mut input, &mut head)?;
    let header = serde_json::from_slice(&head).map_err(|e| LayoutError::Header(e.to_string()))?;
    Ok((header, 10 + len as usize))
}

/// A truncated blob is a bad blob, not an I/O failure.
fn read_exact(input: &mut impl Read, buf: &mut [u8]) -> Result<(), LayoutError> {
    input.read_exact(buf).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => LayoutError::Header("the blob ends early".into()),
        _ => LayoutError::Io(e),
    })
}

/// Reads a whole blob: its header and its post list, checked against the header.
pub fn decode(bytes: &[u8]) -> Result<(LayoutHeader, Source), LayoutError> {
    let (header, start) = header_of(bytes)?;
    // The frame's checksum is checked here.
    let compact = zstd::stream::decode_all(&bytes[start..])
        .map_err(|e| LayoutError::Body(format!("cannot decompress: {e}")))?;
    let source = Source::from_compact(&compact).map_err(|e| LayoutError::Body(e.to_string()))?;
    if source.len() != header.size {
        return Err(LayoutError::Body(format!(
            "the body is {} bytes long, the header says {}",
            source.len(),
            header.size
        )));
    }
    Ok((header, source))
}

/// The blobs of one folder.
#[derive(Debug, Clone)]
pub struct LayoutStore {
    dir: PathBuf,
}

impl LayoutStore {
    /// A store rooted at `dir` (created on the first write).
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The store's folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where the blob of `file_id` is. A file id is ASCII letters, digits and `-`, at
    /// least four characters (the two folder levels), so it never leaves the folder.
    pub fn path(&self, file_id: &str) -> Result<PathBuf, LayoutError> {
        let ok = file_id.len() >= 4
            && file_id.len() <= 128
            && file_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if !ok {
            return Err(LayoutError::BadId(file_id.to_string()));
        }
        let lower = file_id.to_ascii_lowercase();
        Ok(self
            .dir
            .join(&lower[..2])
            .join(&lower[2..4])
            .join(format!("{file_id}.{EXTENSION}")))
    }

    /// Writes the blob of `header.file_id`, replacing any. Returns the header as stored
    /// (`layout_key` and `size` set from `source`).
    pub fn write(
        &self,
        header: &LayoutHeader,
        source: &Source,
    ) -> Result<LayoutHeader, LayoutError> {
        let path = self.path(&header.file_id)?;
        let bytes = encode(header, source)?;
        let folder = path.parent().expect("a blob path has a folder");
        fs::create_dir_all(folder)?;
        let partial = path.with_extension(format!("{EXTENSION}.{PARTIAL}"));
        let written = (|| {
            let mut file = fs::File::create(&partial)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            fs::rename(&partial, &path)?;
            sync_dir(folder)
        })();
        if let Err(e) = written {
            let _ = fs::remove_file(&partial);
            return Err(e.into());
        }
        let (stored, _) = header_of(bytes.as_slice())?;
        Ok(stored)
    }

    /// The header of the blob of `file_id`, read without its body.
    pub fn read_header(&self, file_id: &str) -> Result<LayoutHeader, LayoutError> {
        let file = open(&self.path(file_id)?)?;
        Ok(header_of(io::BufReader::new(file))?.0)
    }

    /// Writes `layout` as the blob of `header.file_id` ([`Self::write`]).
    pub fn write_layout(
        &self,
        header: &LayoutHeader,
        layout: &StoredLayout,
    ) -> Result<LayoutHeader, LayoutError> {
        self.write(header, layout.source())
    }

    /// The header and post list of the blob of `file_id`.
    pub fn read(&self, file_id: &str) -> Result<(LayoutHeader, Source), LayoutError> {
        let mut bytes = Vec::new();
        open(&self.path(file_id)?)?.read_to_end(&mut bytes)?;
        decode(&bytes)
    }

    /// Deletes the blob of `file_id` and its emptied folders. `false` when there was none.
    pub fn remove(&self, file_id: &str) -> Result<bool, LayoutError> {
        let path = self.path(file_id)?;
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        }
        let mut folder = path.parent();
        for _ in 0..2 {
            let Some(dir) = folder else { break };
            // Fails while the folder holds other blobs: that is the point.
            if fs::remove_dir(dir).is_err() {
                break;
            }
            folder = dir.parent();
        }
        Ok(true)
    }

    /// The file ids of every stored blob, sorted. A missing folder is an empty store.
    pub fn list(&self) -> Result<Vec<String>, LayoutError> {
        let mut ids = Vec::new();
        self.walk(|path| {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if let Some(id) = name.strip_suffix(&format!(".{EXTENSION}")) {
                ids.push(id.to_string());
            }
        })?;
        ids.sort();
        Ok(ids)
    }

    /// Deletes `.partial` files (writes a crash cut short) last changed more than `age`
    /// ago. Returns how many.
    pub fn sweep_partials(&self, age: Duration) -> Result<usize, LayoutError> {
        let cutoff = SystemTime::now()
            .checked_sub(age)
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let mut stale = Vec::new();
        self.walk(|path| {
            let partial = path.extension().is_some_and(|e| e == PARTIAL);
            let old = fs::metadata(path)
                .and_then(|m| m.modified())
                .is_ok_and(|modified| modified < cutoff);
            if partial && old {
                stale.push(path.to_path_buf());
            }
        })?;
        for path in &stale {
            fs::remove_file(path)?;
        }
        Ok(stale.len())
    }

    /// Calls `visit` for every file two folder levels down.
    fn walk(&self, mut visit: impl FnMut(&Path)) -> Result<(), LayoutError> {
        for first in read_dir(&self.dir)? {
            for second in read_dir(&first)? {
                for file in read_dir(&second)? {
                    visit(&file);
                }
            }
        }
        Ok(())
    }
}

/// The entries of `dir`; none when it is missing or not a folder.
fn read_dir(dir: &Path) -> io::Result<Vec<PathBuf>> {
    match fs::read_dir(dir) {
        Ok(entries) => entries.map(|e| e.map(|e| e.path())).collect(),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(Vec::new())
        }
        Err(e) => Err(e),
    }
}

fn open(path: &Path) -> Result<fs::File, LayoutError> {
    fs::File::open(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => LayoutError::Missing,
        _ => LayoutError::Io(e),
    })
}

/// Makes a rename in `dir` durable (a no-op where folders cannot be opened).
fn sync_dir(dir: &Path) -> io::Result<()> {
    match fs::File::open(dir) {
        Ok(folder) => folder.sync_all().or(Ok(())),
        Err(_) => Ok(()),
    }
}

/// A loaded post list: its key and the parsed list every reader of the file shares.
/// What callers outside the engine hold: they never see the engine's own types.
#[derive(Clone)]
pub struct StoredLayout {
    key: String,
    source: Arc<Source>,
}

impl std::fmt::Debug for StoredLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredLayout")
            .field("key", &self.key)
            .field("size", &self.size())
            .finish_non_exhaustive()
    }
}

impl StoredLayout {
    /// Parses `Source` JSON (an engine job's layout) and computes its key.
    pub fn from_json(json: &str) -> Result<Self, String> {
        let source = Source::from_json(json.trim()).map_err(|e| e.to_string())?;
        Ok(Self::of(source))
    }

    /// Reads the blob file at `path` (any path: a copy of a blob, for tools).
    pub fn read_blob(path: &Path) -> Result<(LayoutHeader, Self), String> {
        let bytes = fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let (header, source) = decode(&bytes).map_err(|e| e.to_string())?;
        let key = header.layout_key.clone();
        Ok((header, Self::cached(key, Arc::new(source))))
    }

    pub(crate) fn of(source: Source) -> Self {
        Self {
            key: layout_key(&source.to_compact()),
            source: Arc::new(source),
        }
    }

    pub(crate) fn cached(key: String, source: Arc<Source>) -> Self {
        Self { key, source }
    }

    /// The list's key ([`layout_key`]): what fast-start and the health checks name the
    /// file's data by.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The file's size in bytes.
    pub fn size(&self) -> u64 {
        self.source.len()
    }

    /// The distinct primary message-ids, in file order.
    pub fn segments(&self) -> Vec<String> {
        distinct(self.source.segments().map(|s| s.message_id.as_str()))
    }

    /// The distinct primary message-ids of a posted file, `None` for an archive member
    /// (its PAR2 set covers the volumes, not the file).
    pub fn plain_segments(&self) -> Option<Vec<String>> {
        match &*self.source {
            Source::Plain { layout } => Some(distinct(
                layout.segments().iter().map(|s| s.message_id.as_str()),
            )),
            Source::Member { .. } => None,
        }
    }

    pub(crate) fn source(&self) -> &Arc<Source> {
        &self.source
    }
}

fn distinct<'a>(ids: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    ids.filter(|id| !id.is_empty() && seen.insert(*id))
        .map(str::to_owned)
        .collect()
}

/// Parsed post lists shared by every reader of a file, bounded by their memory.
///
/// A file opened by vod, the byte server and the fast-start fill, with up to four pooled
/// readers each, parses its list once; every reader holds the same `Arc<Source>`.
pub struct LayoutCache {
    memory: quick_cache::sync::Cache<String, Arc<Source>, ByMemory>,
}

/// About what a parsed list holds in memory: each article's id and fields.
#[derive(Clone)]
struct ByMemory;

impl Weighter<String, Arc<Source>> for ByMemory {
    fn weight(&self, _: &String, source: &Arc<Source>) -> u64 {
        const PER_SEGMENT: u64 = 72; // Segment fields, the String header and the `ends` entry.
        source
            .segments()
            .map(|s| PER_SEGMENT + s.message_id.len() as u64)
            .sum::<u64>()
            .max(1)
    }
}

impl LayoutCache {
    /// A cache holding at most about `capacity` bytes of parsed lists.
    pub fn new(capacity: u64) -> Self {
        Self {
            memory: quick_cache::sync::Cache::with_weighter(64, capacity, ByMemory),
        }
    }

    /// The list under `key`, parsed by `load` on a miss. Concurrent misses for one key
    /// run `load` once.
    pub fn get_or_load<E>(
        &self,
        key: &str,
        load: impl FnOnce() -> Result<Source, E>,
    ) -> Result<Arc<Source>, E> {
        self.memory.get_or_insert_with(key, || load().map(Arc::new))
    }

    /// The list under `key`, if it is loaded.
    pub fn get(&self, key: &str) -> Option<Arc<Source>> {
        self.memory.get(key)
    }

    /// Forgets the list under `key` (its file was replaced or removed).
    pub fn forget(&self, key: &str) {
        self.memory.remove(key);
    }
}

/// How much parsed post-list memory the process keeps: about ten 4K remuxes, or
/// hundreds of episodes.
const SHARED_CACHE_BYTES: u64 = 128 * 1024 * 1024;

/// The process's cache of parsed post lists, shared by every runtime and engine.
pub fn shared_cache() -> &'static LayoutCache {
    static CACHE: std::sync::OnceLock<LayoutCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| LayoutCache::new(SHARED_CACHE_BYTES))
}
