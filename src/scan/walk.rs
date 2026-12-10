//! The `scan.walk` handler: walking, indexing and cleaning as one resumable
//! task. Port of `internal/catalog/scan/walk.go`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};

use super::probe::probe_task;
use super::shows::ShowIndex;
use super::{add_failures, FileError, Owner, Progress, Result as ScanResult, Scanner};
use crate::metadata::TitleRef;
use moss_catalog::parse::is_video_file;
use moss_catalog::{Library, VideoFile};
use moss_platform::tasks::{self, NewTask, Priority, Runtime, Task, TaskFailure};
use moss_platform::timestamp::Timestamp;
use moss_vodengine::storage::local::{is_legacy_of, version_of};
use moss_vodengine::storage::stream::{self, Marker};

/// How many files the walk indexes, stamps and turns into probe tasks at a
/// time. A variable so tests can shrink it.
static ENQUEUE_BATCH: AtomicUsize = AtomicUsize::new(500);

fn enqueue_batch() -> usize {
    ENQUEUE_BATCH.load(Ordering::Relaxed).max(1)
}

/// The walk's checkpoint, saved on its task row. Everything the final result
/// needs is in it, so a resumed walk continues the counts.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct WalkState {
    /// Stamps every file the walk sees; a resumed walk keeps it.
    scan_id: String,
    /// The last directory whose own files are finished, in walk order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last: Option<String>,
    /// The paths the walk could not read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unreadable: Vec<String>,
    /// What the walk counted so far.
    result: ScanResult,
}

/// One entry of a directory, as the walk sees it.
#[derive(Debug, Clone)]
struct Entry {
    name: String,
    is_dir: bool,
}

/// One video file found on disk.
#[derive(Debug, Clone)]
struct OnDisk {
    rel: String,
    size: i64,
    mtime: Timestamp,
    version: String,
    /// For a marker: its content, when it can be read. Read once here, for
    /// the recorded size and the file's `stream_sources` row.
    marker: Option<Marker>,
}

/// The `scan.walk` handler.
pub(crate) async fn walk(
    scanner: &Scanner,
    task: Task,
    rt: Runtime,
) -> std::result::Result<(), TaskFailure> {
    let lib = match scanner.store.get_library(&task.key).await {
        Ok(lib) => lib,
        Err(moss_catalog::Error::NotFound) => {
            return Err(TaskFailure::fatal(format!(
                "scan: {}",
                moss_catalog::Error::NotFound
            )))
        }
        Err(e) => return Err(TaskFailure::plain(format!("scan: {e}"))),
    };
    match lib.kind.as_str() {
        moss_catalog::KIND_MOVIES | moss_catalog::KIND_SHOWS => {}
        _ => {
            return Err(TaskFailure::fatal(format!(
                "scan: library {:?} is {:?}, only movies and shows libraries are supported",
                lib.name, lib.kind
            )))
        }
    }
    if lib.storage_type != "local" {
        return Err(TaskFailure::fatal(format!(
            "scan: library {:?} has unsupported storage {:?}",
            lib.name, lib.storage_type
        )));
    }
    match tokio::fs::metadata(&lib.root_path).await {
        Ok(meta) if meta.is_dir() => {}
        _ => {
            return Err(TaskFailure::fatal(format!(
                "scan: library root {:?} is unavailable",
                lib.root_path
            )))
        }
    }

    let mut state = match rt.checkpoint() {
        Some(value) => serde_json::from_value::<WalkState>(value)
            .map_err(|e| TaskFailure::plain(format!("scan: unreadable checkpoint: {e}")))?,
        None => WalkState::default(),
    };
    if state.scan_id.is_empty() {
        state.scan_id = new_scan_id();
    }
    // So a stop before the first directory ends still keeps the id.
    save_checkpoint(&rt, &state);

    // Folders and files a title delete left out of the library.
    let excluded = scanner
        .store
        .scan_exclusions(&lib.id)
        .await
        .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?;
    let mut walker = Walker {
        excluded,
        scanner,
        rt: rt.clone(),
        lib: lib.clone(),
        state,
        prio: task.priority,
        show: None,
        movies: HashMap::new(),
        movie_merges: scanner.store.merge_count(),
        created: Vec::new(),
    };
    if lib.kind == moss_catalog::KIND_SHOWS {
        walker.show = Some(ShowIndex::new(
            std::sync::Arc::clone(&scanner.store),
            &lib.id,
        ));
    }
    walker.dir("").await?;

    // Cleaning: live files this scan (or its earlier part) did not stamp.
    walker.report(Progress {
        phase: "cleaning".to_string(),
        found: walker.state.result.found,
        dir: String::new(),
    });
    let now = scanner.now();
    let gone = walker
        .scanner
        .store
        .unstamped_files(&lib.id, &walker.state.scan_id)
        .await
        .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?;
    let live_gone = gone
        .iter()
        .filter(|file| !super::under_any(&file.rel_path, &walker.state.unreadable))
        .count();
    if walker.state.result.found == 0 && live_gone > 0 && root_is_empty(&lib.root_path).await {
        // An empty root that held files is a drive that is not mounted, not a
        // library that was emptied: marking every file removed would purge
        // them and their watch progress after the grace period.
        return Err(TaskFailure::fatal(format!(
            "scan: library root {:?} is empty but the library has {live_gone} files; \
             is the drive mounted? No file was marked removed. To empty the library \
             on purpose, delete it",
            lib.root_path
        )));
    }
    let mut removed_ids = Vec::new();
    for file in gone {
        if walker.rt.cancel_token().is_cancelled() {
            return Err(TaskFailure::plain("scan: canceled".to_string()));
        }
        if super::under_any(&file.rel_path, &walker.state.unreadable) {
            continue;
        }
        walker.scanner.engine.invalidate(&file.id).await;
        walker
            .scanner
            .store
            .mark_file_removed(&file.id, now)
            .await
            .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?;
        removed_ids.push(file.id.clone());
        walker.state.result.removed += 1;
    }
    // Quality fields for files the walk did not save (older rows).
    walker.scanner.store.fill_file_quality(&lib.id).await;
    if let (false, Some(lounges)) = (removed_ids.is_empty(), scanner.lounges.get()) {
        lounges.files_gone_soon(removed_ids);
    }
    if scanner.purge_grace.0 >= 0 {
        let purged = walker
            .scanner
            .store
            .purge_removed(&lib.id, now.sub(scanner.purge_grace))
            .await
            .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?;
        walker.state.result.purged = purged;
    }
    walker
        .scanner
        .store
        .touch_scan(&lib.id, now)
        .await
        .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?;
    // The Usenet health check seeds new files, the `.strm` export syncs and
    // detection plans on it.
    scanner
        .store
        .db()
        .announce(vec![moss_platform::changes::Change::scanned(
            lib.id.as_str(),
        )]);
    let result = walker.state.result.clone();
    walker
        .rt
        .set_result(move |_prev| tasks::to_raw(&result))
        .await;
    walker.report(Progress {
        phase: "walked".to_string(),
        found: walker.state.result.found,
        dir: String::new(),
    });
    walker.rt.log(
        moss_platform::tasks::Level::Info,
        "scan: walk finished",
        vec![
            ("found", walker.state.result.found.into()),
            ("added", walker.state.result.added.into()),
            ("updated", walker.state.result.updated.into()),
            ("unchanged", walker.state.result.unchanged.into()),
            ("restored", walker.state.result.restored.into()),
            ("removed", walker.state.result.removed.into()),
            ("purged", walker.state.result.purged.into()),
        ],
    );
    Ok(())
}

fn save_checkpoint(rt: &Runtime, state: &WalkState) {
    if let Ok(value) = serde_json::to_value(state) {
        rt.save_checkpoint(value);
    }
}

fn new_scan_id() -> String {
    moss_platform::random::hex(16)
}

struct Walker<'a> {
    /// The library's scan exclusions: the walk skips each of these paths and
    /// everything below it.
    excluded: Vec<String>,
    scanner: &'a Scanner,
    rt: Runtime,
    lib: Library,
    state: WalkState,
    prio: Priority,
    show: Option<ShowIndex>,
    /// The movie ids found or created by this walk, keyed by parsed title and
    /// year.
    movies: HashMap<String, String>,
    /// The store's merge count when `movies` was filled: a merge (a metadata
    /// refresh that met a row of the same film) deletes rows, so the cache
    /// starts over when it moves.
    movie_merges: u64,
    /// Titles created since the last hand-off to metadata.
    created: Vec<TitleRef>,
}

impl Walker<'_> {
    /// Whether entry `name` of directory `rel` is excluded from the scan.
    fn skipped(&self, rel: &str, name: &str) -> bool {
        !self.excluded.is_empty()
            && super::under_any(&moss_catalog::parse::path_join(rel, name), &self.excluded)
    }

    fn report(&self, progress: Progress) {
        self.rt.report(tasks::to_raw(&progress));
    }

    async fn checkpoint(&mut self, rel: &str) {
        self.state.last = Some(rel.to_string());
        save_checkpoint(&self.rt, &self.state);
        if let Some(hook) = &self.scanner.after_dir {
            hook.after_dir(rel, &self.rt.cancel_token()).await;
        }
    }

    fn unreadable(&mut self, rel: &str, error: &str) {
        let rel = if rel.is_empty() { "." } else { rel };
        self.state.unreadable.push(rel.to_string());
        add_failures(
            &mut self.state.result,
            vec![FileError {
                rel_path: rel.to_string(),
                message: error.to_string(),
            }],
        );
    }

    /// Passes the titles created so far to the library's metadata job, at the
    /// scan's priority.
    async fn hand_off(&mut self) {
        if self.created.is_empty() {
            return;
        }
        let refs = std::mem::take(&mut self.created);
        let count = refs.len();
        if let Err(e) = crate::metadata::hand_off(&self.rt, &self.lib, self.prio, refs).await {
            if !self.rt.cancel_token().is_cancelled() {
                self.rt
                    .warn(&format!(
                        "scan: could not hand titles to the metadata job: {} (titles {count})",
                        e
                    ))
                    .await;
            }
        }
    }

    /// Visits `rel` (`""` for the root): its video files first, then each
    /// subdirectory in name order.
    async fn dir(&mut self, rel: &str) -> std::result::Result<(), TaskFailure> {
        if self.rt.cancel_token().is_cancelled() {
            return Err(TaskFailure::plain("scan: canceled".to_string()));
        }
        let done = self
            .state
            .last
            .as_ref()
            .is_some_and(|last| dir_compare(rel, last) <= 0);
        // A subtree wholly before the checkpoint is skipped.
        if done
            && self
                .state
                .last
                .as_ref()
                .is_some_and(|last| dir_compare(rel, last) < 0 && !is_ancestor_dir(rel, last))
        {
            return Ok(());
        }
        let entries = match read_dir(&self.lib.root_path, rel).await {
            Ok(entries) => entries,
            Err(message) => {
                if !done {
                    self.unreadable(rel, &message);
                    self.checkpoint(rel).await;
                }
                return Ok(());
            }
        };
        if !done {
            let names: Vec<String> = entries
                .iter()
                .filter(|e| !e.is_dir && is_video_file(&e.name) && !self.skipped(rel, &e.name))
                .map(|e| e.name.clone())
                .collect();
            let batch = enqueue_batch();
            let mut start = 0;
            while start < names.len() {
                let end = (start + batch).min(names.len());
                self.files(rel, &names[start..end]).await?;
                start = end;
            }
        }
        if !done {
            // This directory's files are finished; its subdirectories follow.
            self.checkpoint(rel).await;
        }
        let dirs: Vec<String> = entries
            .iter()
            .filter(|e| e.is_dir && !e.name.starts_with('.') && !self.skipped(rel, &e.name))
            .map(|e| e.name.clone())
            .collect();
        for name in dirs {
            let child = moss_catalog::parse::path_join(rel, &name);
            Box::pin(self.dir(&child)).await?;
        }
        Ok(())
    }

    /// Indexes one batch of video files of directory `dir`.
    async fn files(&mut self, dir: &str, names: &[String]) -> std::result::Result<(), TaskFailure> {
        let rels: Vec<String> = names
            .iter()
            .map(|name| moss_catalog::parse::path_join(dir, name))
            .collect();
        let found = stat_files(&self.lib.root_path, &rels).await;

        let mut stats = Vec::new();
        for rel in &rels {
            match found.get(rel) {
                Some(Ok(info)) => stats.push(info.clone()),
                Some(Err((missing, message))) => {
                    // A dangling symlink counts as missing, as Go's
                    // `fs.ErrNotExist` branch does.
                    if !missing {
                        self.unreadable(rel, message);
                    }
                }
                None => {}
            }
        }

        let paths: Vec<String> = stats.iter().map(|d| d.rel.clone()).collect();
        let existing = self
            .scanner
            .store
            .files_by_path(&self.lib.id, &paths)
            .await
            .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?;

        let mut stamp: Vec<String> = Vec::with_capacity(stats.len());
        let mut probes: Vec<NewTask> = Vec::new();
        for disk in stats {
            self.state.result.found += 1;
            // A row stamped with the old version form (device and inode
            // included) is the same file if size and mtime match: rewrite the
            // version and carry on as if it had not changed.
            let upgraded;
            let ex = match existing.get(&disk.rel) {
                Some(ex) if is_legacy_of(&ex.version, &disk.version) => {
                    self.scanner
                        .store
                        .set_file_version(&ex.id, &disk.version)
                        .await
                        .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?;
                    upgraded = VideoFile {
                        version: disk.version.clone(),
                        ..ex.clone()
                    };
                    Some(&upgraded)
                }
                other => other,
            };
            if let Some(ex) = ex {
                if ex.version == disk.version && ex.size != disk.size {
                    // Same bytes, stale size (a marker row recorded before
                    // markers recorded their stream size): fix the size
                    // only, without a re-probe.
                    self.scanner
                        .store
                        .set_file_size(&ex.id, disk.size)
                        .await
                        .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?;
                }
            }
            match ex {
                None => {
                    let Some(owner) = self.resolve(&disk.rel).await? else {
                        continue;
                    };
                    let mut file = VideoFile {
                        owner_kind: owner.kind,
                        owner_id: owner.id,
                        library_id: self.lib.id.clone(),
                        rel_path: disk.rel.clone(),
                        size: disk.size,
                        mtime: disk.mtime,
                        version: disk.version,
                        edition: owner.edition,
                        ..VideoFile::default()
                    };
                    self.scanner
                        .store
                        .save_video_file(&mut file, &mut [])
                        .await
                        .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?;
                    self.record_source(&file.id, disk.marker.as_ref()).await?;
                    self.state.result.added += 1;
                    stamp.push(file.id.clone());
                    probes.push(probe_task(&file));
                }
                Some(ex) if ex.version != disk.version => {
                    let mut ex = ex.clone();
                    self.scanner.engine.invalidate(&ex.id).await;
                    ex.size = disk.size;
                    ex.mtime = disk.mtime;
                    ex.version = disk.version.clone();
                    ex.media_info.clear();
                    ex.probed_at = Timestamp::ZERO;
                    ex.removed_at = Timestamp::ZERO;
                    self.scanner
                        .store
                        .save_video_file(&mut ex, &mut [])
                        .await
                        .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?;
                    self.record_source(&ex.id, disk.marker.as_ref()).await?;
                    self.state.result.updated += 1;
                    stamp.push(ex.id.clone());
                    probes.push(probe_task(&ex));
                }
                Some(ex) if ex.probed_at.is_zero() => {
                    // Never probed, or the probe failed: ask again.
                    if ex.removed() {
                        self.scanner
                            .store
                            .mark_file_restored(&ex.id)
                            .await
                            .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?;
                    }
                    self.state.result.updated += 1;
                    stamp.push(ex.id.clone());
                    probes.push(probe_task(ex));
                }
                Some(ex) if ex.removed() => {
                    self.scanner
                        .store
                        .mark_file_restored(&ex.id)
                        .await
                        .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?;
                    self.state.result.restored += 1;
                    stamp.push(ex.id.clone());
                }
                Some(ex) => {
                    self.state.result.unchanged += 1;
                    stamp.push(ex.id.clone());
                }
            }
        }
        self.scanner
            .store
            .stamp_files(&stamp, &self.state.scan_id)
            .await
            .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?;
        self.rt
            .enqueue(probes)
            .await
            .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?;
        self.hand_off().await;
        self.report(Progress {
            phase: "walking".to_string(),
            found: self.state.result.found,
            dir: dir.to_string(),
        });
        Ok(())
    }

    /// Records the `stream_sources` row of file `id` from its marker, read
    /// by this scan, so listings of the export tree have the release name
    /// without reading the marker. A file that is not a marker, or whose
    /// marker cannot be read, gets none here (the periodic seed retries).
    async fn record_source(
        &self,
        id: &str,
        marker: Option<&Marker>,
    ) -> std::result::Result<(), TaskFailure> {
        let Some(marker) = marker else {
            return Ok(());
        };
        moss_vodengine::storage::stream_sources::record(
            self.scanner.store.db(),
            id,
            marker,
            Timestamp::now().0,
        )
        .await
        .map_err(|e| TaskFailure::plain(format!("scan: {e}")))
    }

    /// Resolves one new file to its owner, creating rows as needed.
    async fn resolve(&mut self, rel: &str) -> std::result::Result<Option<Owner>, TaskFailure> {
        if let Some(show) = &mut self.show {
            let owner = show
                .owner_for(rel)
                .await
                .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?;
            for id in show.created.drain(..) {
                self.created.push(TitleRef {
                    kind: moss_catalog::OWNER_SERIES.to_string(),
                    id,
                });
            }
            return Ok(owner);
        }
        let parsed = moss_catalog::parse::parse_movie(rel);
        let id = self.movie_for(parsed, rel).await?;
        Ok(Some(Owner {
            kind: moss_catalog::OWNER_MOVIE.to_string(),
            id,
            edition: moss_catalog::parse::parse_movie(rel).edition,
        }))
    }

    /// The movie of the file at `rel`: the one its folder resolved to
    /// earlier in this scan, else the one its import mark names (the title
    /// the import was for, whatever the folder is called), else the one its
    /// folder title names ([`moss_catalog::Store::find_movie`]), else a new one.
    async fn movie_for(
        &mut self,
        parsed: moss_catalog::parse::ParsedMovie,
        rel: &str,
    ) -> std::result::Result<String, TaskFailure> {
        let key = parsed.key();
        let merges = self.scanner.store.merge_count();
        if merges != self.movie_merges {
            self.movies.clear();
            self.movie_merges = merges;
        }
        if let Some(id) = self.movies.get(&key) {
            return Ok(id.clone());
        }
        if let Some(id) = self
            .scanner
            .store
            .marked_title(&self.lib.id, rel)
            .await
            .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?
        {
            self.movies.insert(key, id.clone());
            return Ok(id);
        }
        let movie = match self
            .scanner
            .store
            .find_movie(&self.lib.id, &parsed.title, parsed.year)
            .await
        {
            Ok(movie) => movie,
            Err(moss_catalog::Error::NotFound) => {
                let mut movie = moss_catalog::Movie {
                    library_id: self.lib.id.clone(),
                    title: parsed.title.clone(),
                    sort_title: moss_catalog::parse::sort_title(&parsed.title),
                    year: parsed.year,
                    ..moss_catalog::Movie::default()
                };
                self.scanner
                    .store
                    .create_movie(&mut movie)
                    .await
                    .map_err(|e| TaskFailure::plain(format!("scan: {e}")))?;
                self.created.push(TitleRef {
                    kind: moss_catalog::OWNER_MOVIE.to_string(),
                    id: movie.id.clone(),
                });
                movie
            }
            Err(e) => return Err(TaskFailure::plain(format!("scan: {e}"))),
        };
        self.movies.insert(key, movie.id.clone());
        Ok(movie.id)
    }
}

/// What could not be stat'ed, and whether it was simply missing.
type StatResult = std::result::Result<OnDisk, (bool, String)>;

/// Reads one directory's entries, sorted by name as Go's `os.ReadDir` is.
/// Whether `root` holds no entry other than hidden ones (`.DS_Store`,
/// `.Trashes`): the look of a mount point with nothing mounted on it. A root
/// that cannot be read is not called empty.
async fn root_is_empty(root: &str) -> bool {
    let Ok(mut entries) = tokio::fs::read_dir(root).await else {
        return false;
    };
    loop {
        match entries.next_entry().await {
            Ok(Some(entry)) => {
                if !entry.file_name().to_string_lossy().starts_with('.') {
                    return false;
                }
            }
            Ok(None) => return true,
            Err(_) => return false,
        }
    }
}

async fn read_dir(root: &str, rel: &str) -> std::result::Result<Vec<Entry>, String> {
    let path = if rel.is_empty() {
        std::path::PathBuf::from(root)
    } else {
        std::path::Path::new(root).join(rel)
    };
    tokio::task::spawn_blocking(move || {
        let mut entries = Vec::new();
        let iter = std::fs::read_dir(&path).map_err(|e| e.to_string())?;
        for entry in iter {
            let entry = entry.map_err(|e| e.to_string())?;
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            entries.push(Entry {
                name: entry.file_name().to_string_lossy().into_owned(),
                is_dir,
            });
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    })
    .await
    .map_err(|e| format!("read dir: {e}"))?
}

/// Stats a batch of files, following symlinks as `local.Source` does.
async fn stat_files(root: &str, rels: &[String]) -> HashMap<String, StatResult> {
    let root = root.to_string();
    let rels = rels.to_vec();
    let stats = tokio::task::spawn_blocking(move || {
        let mut out = Vec::with_capacity(rels.len());
        for rel in rels {
            let path = std::path::Path::new(&root).join(&rel);
            let result = match std::fs::metadata(&path) {
                Ok(meta) if meta.is_file() => {
                    let marker = if stream::is_marker(&rel) {
                        stream::read_marker(&path)
                    } else {
                        None
                    };
                    Ok(OnDisk {
                        rel: rel.clone(),
                        // A marker records its stream size (as
                        // `stream::recorded_size`); `version` stays on-disk.
                        size: marker.as_ref().map_or(meta.len(), Marker::size) as i64,
                        mtime: Timestamp(mtime_ms(&meta)),
                        version: version_of(&meta),
                        marker,
                    })
                }
                Ok(_) => Err((true, String::new())),
                Err(e) => Err((e.kind() == std::io::ErrorKind::NotFound, e.to_string())),
            };
            out.push((rel, result));
        }
        out
    })
    .await
    .unwrap_or_default();
    stats.into_iter().collect()
}

fn mtime_ms(meta: &std::fs::Metadata) -> i64 {
    let Ok(modified) = meta.modified() else {
        return 0;
    };
    match modified.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i64,
        Err(e) => -(e.duration().as_millis() as i64),
    }
}

/// Orders directories the way the walk visits them: a directory before its
/// subdirectories, siblings by name.
fn dir_compare(a: &str, b: &str) -> i32 {
    let as_ = dir_parts(a);
    let bs = dir_parts(b);
    for (x, y) in as_.iter().zip(bs.iter()) {
        match x.cmp(y) {
            std::cmp::Ordering::Less => return -1,
            std::cmp::Ordering::Greater => return 1,
            std::cmp::Ordering::Equal => {}
        }
    }
    match as_.len().cmp(&bs.len()) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Greater => 1,
        std::cmp::Ordering::Equal => 0,
    }
}

fn dir_parts(rel: &str) -> Vec<&str> {
    if rel.is_empty() {
        Vec::new()
    } else {
        rel.split('/').collect()
    }
}

/// Whether `dir` is a proper ancestor of `other`; `""` is everyone's ancestor.
fn is_ancestor_dir(dir: &str, other: &str) -> bool {
    (dir.is_empty() && !other.is_empty()) || (other != dir && other.starts_with(&format!("{dir}/")))
}

/// [`dir_compare`] for the tests.
#[cfg(test)]
pub(crate) fn dir_compare_for_test(a: &str, b: &str) -> i32 {
    dir_compare(a, b)
}

/// [`is_ancestor_dir`] for the tests.
#[cfg(test)]
pub(crate) fn is_ancestor_dir_for_test(dir: &str, other: &str) -> bool {
    is_ancestor_dir(dir, other)
}

/// The walk's batch size, for a test that restores it.
#[cfg(test)]
pub(crate) fn enqueue_batch_for_test() -> usize {
    enqueue_batch()
}

/// Shrinks the walk's batch size, as Go's package-level `enqueueBatch` let its
/// tests.
#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn set_enqueue_batch(size: usize) {
    ENQUEUE_BATCH.store(size, Ordering::Relaxed);
}
