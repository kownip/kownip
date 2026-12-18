//! The other way to download a post: every file as it was posted, then a PAR2 repair and
//! the archives unpacked on disk (`moss_usenet::unpack`).
//!
//! A job takes it when its files cannot be read straight out of its articles: the check
//! finds a compressed archive, or the check or the download finds articles missing and
//! the post has PAR2 files. It keeps its place among the active jobs to its end.
//!
//! All of it happens in the job's work folder, `.jobs/<client id>/<job id>.work`, which
//! nothing imports from:
//! - `raw/<n>` is file `n` of the NZB; `raw/<n>.json` says how much of it is kept, so a
//!   download goes on where it stopped;
//! - `out` is what the archives hold. A stop in a repair or an unpack starts that step
//!   again from `raw`;
//! - `ready` holds the files to import under their names. It appears whole, by a rename,
//!   and its files then move to the job's folder; a stop between two moves goes on with
//!   the rest.
//!
//! The job completes after the last move, and its work folder goes whenever it is over.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use futures_util::stream::{self, StreamExt as _};
use moss_usenet::nntp::{self, Body, BodyOpts, Client, Workload};
use moss_usenet::nzb::{self, Nzb, Segment};
use moss_usenet::plan::{is_checkable, Release};
use moss_usenet::unpack::{unpack, Control, Fault, Limits, Posted, Repair, UnpackError};
use tokio::io::{AsyncSeekExt as _, AsyncWriteExt as _};
use tokio_util::sync::CancellationToken;
use tokio_util::task::AbortOnDropHandle;

use super::active::Place;
use super::client::release_from_plan;
use super::runtime::Activity;
use super::snapshot::free_bytes;
use super::{remove_partials, target_of, Job, Passwords, State, UsenetEngine};

/// Articles asked for ahead of the one being written, and the bytes they may take.
const AHEAD: usize = 64;
const AHEAD_BYTES: u64 = 64 << 20;
/// The first bytes of a PAR2 file, whatever it is called.
const PAR2_MAGIC: &[u8] = b"PAR2\0PKT";

/// The step a job shows while its PAR2 files are read and its files repaired.
pub const REPAIRING_STEP: &str = "Repairing";

/// The step a job shows while its archives are unpacked.
pub const EXTRACTING_STEP: &str = "Extracting";

/// What a job on this way is doing now.
#[derive(Clone)]
pub(super) enum Unpacking {
    /// It downloads the post.
    Fetching,
    Repairing(Arc<Control>),
    Extracting(Arc<Control>),
}

impl Unpacking {
    /// The step the job shows and how far it is, while it works on the disk.
    pub(super) fn step(&self) -> Option<(&'static str, u8)> {
        match self {
            Unpacking::Fetching => None,
            Unpacking::Repairing(control) => Some((REPAIRING_STEP, control.percent())),
            Unpacking::Extracting(control) => Some((EXTRACTING_STEP, control.percent())),
        }
    }
}

/// How much of a posted file is in `raw`, as saved beside it.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct Kept {
    /// The segments done, from the first on: written, or found on no provider.
    segments: usize,
    /// The encoded bytes of those found on no provider.
    lost: u64,
    /// The name in its articles.
    name: Option<String>,
    /// The size its articles claim.
    size: u64,
    /// The most bytes one of its articles held.
    part: u64,
    /// The ranges written, in order.
    ranges: Vec<Range<u64>>,
}

impl Kept {
    fn took(&mut self, body: &Body) {
        let range = body.offset..body.offset.saturating_add(body.data.len() as u64);
        self.name = self.name.take().or_else(|| body.name.clone());
        self.size = self.size.max(body.file_size);
        self.part = self.part.max(body.data.len() as u64);
        match self.ranges.last_mut() {
            Some(last) if last.end == range.start => last.end = range.end,
            _ => self.ranges.push(range),
        }
    }

    /// Its size and the ranges missing from it.
    fn holes(&self) -> (u64, Vec<Range<u64>>) {
        let mut ranges = self.ranges.clone();
        ranges.sort_by_key(|range| range.start);
        let (mut end, mut holes) = (0, Vec::new());
        for range in ranges {
            if range.start > end {
                holes.push(end..range.start);
            }
            end = end.max(range.end);
        }
        if end == 0 {
            return (0, vec![Posted::LOST]);
        }
        // A size its articles cannot add up to is not believed, but the file is not whole.
        let most = self.part.saturating_mul(2 * self.segments as u64);
        let size = if self.size <= most {
            self.size
        } else {
            end + 1
        };
        if size > end {
            holes.push(end..size);
        }
        (size.max(end), holes)
    }
}

/// Why a download of posted files stopped.
enum FetchError {
    Cancelled,
    /// The job fails, with this message.
    Failed(String),
    /// The disk is full or fails, which is no fault of the post.
    Disk(String),
    /// The providers could not answer; it goes on later.
    Unavailable(String),
}

impl From<std::io::Error> for FetchError {
    fn from(error: std::io::Error) -> Self {
        FetchError::Disk(format!("the disk of the downloader: {error}"))
    }
}

/// The way of one job through its work folder.
struct Work<'a> {
    engine: &'a UsenetEngine,
    id: &'a str,
    nzb: &'a Nzb,
    raw: PathBuf,
    limits: Limits,
    /// What the PAR2 files of the post could replace, in encoded bytes.
    parity: u64,
    cancel: &'a CancellationToken,
}

/// A PAR2 file of the post not read yet.
struct Volume {
    file: usize,
    bytes: u64,
    /// The recovery slices its name says it has (`.vol3+4.par2`).
    slices: Option<usize>,
}

fn is_par2(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".par2")
}

/// The recovery slices a PAR2 volume's name counts; `None` for a name that does not.
fn slices_of(name: &str) -> Option<usize> {
    let lower = name.to_ascii_lowercase();
    let (_, count) = lower.strip_suffix(".par2")?.rsplit_once('+')?;
    count.parse().ok()
}

/// Takes the volume to fetch next when `short` slices are missing: the smallest that has
/// as many, else the one with the most.
fn next_volume(volumes: &mut Vec<Volume>, short: usize) -> Option<Volume> {
    let enough = |v: &&Volume| v.slices.is_some_and(|n| n >= short);
    let pick = volumes
        .iter()
        .filter(enough)
        .min_by_key(|v| v.bytes)
        .or_else(|| {
            volumes
                .iter()
                .max_by_key(|v| (v.slices, std::cmp::Reverse(v.bytes)))
        })?
        .file;
    let at = volumes.iter().position(|v| v.file == pick)?;
    Some(volumes.swap_remove(at))
}

/// Deletes a folder that may not be there.
pub(super) fn remove_folder(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Moves every file under `from` to the same path under `to`.
fn move_files(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            move_files(&entry.path(), &target)?;
        } else {
            std::fs::rename(entry.path(), target)?;
        }
    }
    Ok(())
}

impl UsenetEngine {
    /// The work folder of job `id`.
    pub(super) fn work_dir(&self, id: &str) -> PathBuf {
        self.jobs_dir().join(format!("{id}.work"))
    }

    /// Deletes the work folder of job `id`, which is over or gone.
    pub(super) fn remove_work(&self, id: &str) {
        if let Err(e) = remove_folder(&self.work_dir(id)) {
            tracing::warn!(error = %e, "usenet engine: the work folder of a job could not be deleted");
        }
    }

    /// Whether a post with missing articles may still be repaired.
    pub(super) fn can_repair(nzb: &Nzb) -> bool {
        nzb.files.iter().any(|file| is_par2(file.name()))
    }

    /// Sends job `id` this way: what it downloaded so far goes, and it is saved, so a
    /// restart takes the same way.
    pub(super) fn take_the_post(&self, id: &str, nzb: &Nzb) {
        let total = nzb.files.iter().filter(|f| !is_par2(f.name()));
        let total = total.flat_map(|f| &f.segments).map(|s| u64::from(s.bytes));
        let total = total.sum();
        let Some(old) = self.jobs.lock().expect("jobs").get(id).cloned() else {
            return;
        };
        // Before the job is saved without them: after a stop in between, it downloads
        // them again and comes here again.
        remove_partials(&old);
        for (path, _) in &old.files {
            match std::fs::remove_file(target_of(&old.dir, path)) {
                Err(e) if e.kind() != ErrorKind::NotFound => {
                    tracing::warn!(error = %e, "usenet engine: a file of a damaged download could not be deleted");
                }
                _ => {}
            }
        }
        if let Some(job) = self.jobs.lock().expect("jobs").get_mut(id) {
            let opened = job.release.take().map(|release| release.passwords);
            job.release = Some(release_from_plan(
                Release::of_nzb(nzb),
                opened.unwrap_or_default(),
            ));
            job.files.clear();
            job.checkpoint = None;
            job.total = total;
            job.articles = 0;
            job.missing.store(0, Ordering::Relaxed);
            job.unpack = Some(Unpacking::Fetching);
        }
        self.set(id, State::Downloading { done: 0 });
        self.save(id);
    }

    fn set_unpacking(&self, id: &str, unpacking: Unpacking) {
        if let Some(job) = self.jobs.lock().expect("jobs").get_mut(id) {
            job.unpack = Some(unpacking);
        }
        self.queue.changed();
    }

    /// Whether job `j` works on the disk, and downloads nothing more for now.
    pub(super) fn is_on_disk(j: &Job) -> bool {
        matches!(j.state, State::Downloading { .. })
            && j.unpack
                .as_ref()
                .is_some_and(|unpack| unpack.step().is_some())
    }

    /// Downloads the post of `job` as it was posted, repairs it and unpacks it. The job
    /// ends completed or failed, unless `cancel` fires: then it goes on at the next
    /// start.
    pub(super) async fn download_post(
        &self,
        id: &str,
        job: &Job,
        nzb: &Nzb,
        cancel: &CancellationToken,
        place: &mut Option<Place>,
    ) {
        let parity = nzb.files.iter().filter(|file| is_par2(file.name()));
        let folder = self.work_dir(id);
        let work = Work {
            engine: self,
            id,
            nzb,
            raw: folder.join("raw"),
            limits: Limits::new(free_bytes),
            parity: parity.map(|file| file.bytes()).sum(),
            cancel,
        };
        let started = Instant::now();
        let result = loop {
            let Some(wait) = self.retry_wait(id) else {
                return;
            };
            if !wait.is_zero() {
                *place = None;
                let waited = cancel.run_until_cancelled(tokio::time::sleep(wait));
                if waited.await.is_none() {
                    return;
                }
            }
            if !self.take_turn(id, place, cancel).await {
                return;
            }
            if let Some(job) = self.jobs.lock().expect("jobs").get_mut(id) {
                job.retry_at = None;
            }
            match work.run(job).await {
                Ok(()) => break Ok(()),
                Err(FetchError::Cancelled) => return,
                Err(FetchError::Failed(reason)) => break Err(reason),
                Err(FetchError::Disk(reason)) => {
                    if let Some(job) = self.jobs.lock().expect("jobs").get_mut(id) {
                        job.retryable = true;
                    }
                    break Err(reason);
                }
                Err(FetchError::Unavailable(e)) => {
                    if self.schedule_retry(id) {
                        tracing::info!(job = %job.name, reason = %e,
                            "usenet engine: the providers are unavailable; the download waits");
                        continue;
                    }
                    break Err(self.out_of_tries(id, &e));
                }
            }
        };
        // A halt also closes the connections: what fails as it stops is the stop.
        if cancel.is_cancelled() {
            return;
        }
        let ms = started.elapsed().as_millis() as u64;
        match result {
            Ok(()) => {
                tracing::info!(job = %job.name, ms, "usenet engine: unpacked");
                self.set(id, State::Completed);
            }
            Err(reason) => {
                tracing::info!(job = %job.name, ms, %reason, "usenet engine: unpack failed");
                self.set(id, State::Failed(reason));
            }
        }
        self.remove_work(id);
    }
}

impl Work<'_> {
    async fn run(&self, job: &Job) -> Result<(), FetchError> {
        let folder = self.engine.work_dir(self.id);
        let ready = folder.join("ready");
        if !tokio::fs::try_exists(&ready).await? {
            self.make_ready(job, &folder, &ready).await?;
        }
        let dir = job.dir.clone();
        tokio::task::spawn_blocking(move || move_files(&ready, &dir))
            .await
            .expect("moving files does not panic")?;
        Ok(())
    }

    /// Makes `ready`, with what the library can take of the post.
    async fn make_ready(&self, job: &Job, folder: &Path, ready: &Path) -> Result<(), FetchError> {
        let files = &self.nzb.files;
        let (mut volumes, mut first): (Vec<Volume>, Vec<usize>) = (Vec::new(), Vec::new());
        for (file, posted) in files.iter().enumerate() {
            if !is_par2(posted.name()) {
                first.push(file);
                continue;
            }
            volumes.push(Volume {
                file,
                bytes: posted.bytes(),
                slices: slices_of(posted.name()),
            });
        }
        // The index of each set says what the files are called; a set without one has
        // the same in every volume.
        let mut parity: Vec<usize> = volumes
            .iter()
            .filter(|v| !files[v.file].name().to_ascii_lowercase().contains(".vol"))
            .map(|v| v.file)
            .collect();
        if parity.is_empty() {
            parity.extend(volumes.iter().min_by_key(|v| v.bytes).map(|v| v.file));
        }
        volumes.retain(|v| !parity.contains(&v.file));
        first.extend(&parity);
        let fetched = self.fetch(&first).await?;
        let mut posted = Vec::new();
        let mut parity = Vec::new();
        for file in fetched {
            let mut head = [0; 8];
            let is_parity = is_par2(&file.subject)
                || read_head(&file.path, &mut head).await? && head == PAR2_MAGIC;
            if is_parity {
                parity.push(file.path);
            } else {
                posted.push(file);
            }
        }

        let mut repair = Repair::default();
        (repair, posted) = self
            .on_disk(Unpacking::Repairing, move |ctl, _| {
                for path in parity {
                    repair.add(&path, ctl)?;
                }
                repair.name(&mut posted, ctl)?;
                Ok((repair, posted))
            })
            .await?;
        let damaged = posted.iter().any(|file| !file.holes.is_empty());
        let mut repaired = false;
        if damaged && Self::has_parity(&repair, &volumes) {
            (repair, posted) = self.repair(repair, posted, &mut volumes).await?;
            repaired = true;
        }
        let unpacked = loop {
            let out = folder.join("out");
            let passwords = Passwords::of_nzb(self.nzb).and(&job.passwords);
            let (name, files) = (job.name.clone(), posted.clone());
            let result = self
                .try_on_disk(Unpacking::Extracting, move |ctl, limits| {
                    remove_folder(&out)?;
                    unpack(&files, &out, &name, &passwords, limits, ctl)
                })
                .await;
            match result {
                Ok(unpacked) => break unpacked,
                // The articles were all there, but what they hold is not what was posted.
                Err(e)
                    if e.fault == Fault::Damaged
                        && !repaired
                        && Self::has_parity(&repair, &volumes) =>
                {
                    tracing::info!(job = %job.name, reason = %e, "usenet engine: the post is damaged");
                    (repair, posted) = self.repair(repair, posted, &mut volumes).await?;
                    repaired = true;
                }
                Err(e) => return Err(self.failed(e)),
            }
        };
        // Saved before `ready` is there: a restart that finds it only moves its files.
        if let Some(job) = self.engine.jobs.lock().expect("jobs").get_mut(self.id) {
            job.total = unpacked.bytes();
            if let Some(release) = &mut job.release {
                release.passwords = unpacked.passwords.clone().and(&release.passwords);
            }
        }
        self.engine.save(self.id);
        let ready = ready.to_owned();
        self.on_disk(Unpacking::Extracting, move |_, _| unpacked.stage(&ready))
            .await
    }

    fn has_parity(repair: &Repair, volumes: &[Volume]) -> bool {
        repair.sets() > 0 || !volumes.is_empty()
    }

    /// Repairs `posted`, with as many of the PAR2 `volumes` as it takes.
    async fn repair(
        &self,
        mut repair: Repair,
        mut posted: Vec<Posted>,
        volumes: &mut Vec<Volume>,
    ) -> Result<(Repair, Vec<Posted>), FetchError> {
        let mut checked = 0;
        loop {
            if repair.sets() > checked {
                checked = repair.sets();
                let raw = self.raw.clone();
                (repair, posted) = self
                    .on_disk(Unpacking::Repairing, move |ctl, limits| {
                        repair.check(&mut posted, &raw, limits, ctl)?;
                        Ok((repair, posted))
                    })
                    .await?;
            }
            // Without a set known yet, any volume tells more.
            let short = if checked == 0 {
                Some(1)
            } else {
                repair.short_of()
            };
            let next = short
                .filter(|&short| short > 0)
                .and_then(|short| next_volume(volumes, short));
            let Some(volume) = next else {
                break;
            };
            let fetched = self.fetch(&[volume.file]).await?;
            repair = self
                .on_disk(Unpacking::Repairing, move |ctl, _| {
                    for file in fetched {
                        repair.add(&file.path, ctl)?;
                    }
                    Ok(repair)
                })
                .await?;
        }
        self.on_disk(Unpacking::Repairing, move |ctl, limits| {
            repair.run(&mut posted, limits, ctl)?;
            Ok((repair, posted))
        })
        .await
    }

    async fn on_disk<T: Send + 'static>(
        &self,
        step: fn(Arc<Control>) -> Unpacking,
        work: impl FnOnce(&Control, &Limits) -> Result<T, UnpackError> + Send + 'static,
    ) -> Result<T, FetchError> {
        self.try_on_disk(step, work)
            .await
            .map_err(|e| self.failed(e))
    }

    /// Runs `work` on a blocking thread while the job shows `step`. A cancel stops it and
    /// waits for it: nothing writes in the work folder after the job's task ended.
    async fn try_on_disk<T: Send + 'static>(
        &self,
        step: fn(Arc<Control>) -> Unpacking,
        work: impl FnOnce(&Control, &Limits) -> Result<T, UnpackError> + Send + 'static,
    ) -> Result<T, UnpackError> {
        let control = Arc::new(Control::default());
        self.engine
            .set_unpacking(self.id, step(Arc::clone(&control)));
        let limits = self.limits;
        let mut task = tokio::task::spawn_blocking({
            let control = Arc::clone(&control);
            move || work(&control, &limits)
        });
        let result = tokio::select! {
            result = &mut task => result,
            () = self.cancel.cancelled() => {
                control.cancel();
                task.await
            }
        };
        match result {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic.into_panic()),
        }
    }

    /// What the job ends with for `error`.
    fn failed(&self, error: UnpackError) -> FetchError {
        if error.fault == Fault::Cancelled {
            return FetchError::Cancelled;
        }
        // The log names the file; the job's message is the reason alone.
        tracing::info!(job = self.id, reason = %error, "usenet engine: the post cannot be unpacked");
        match error.fault {
            Fault::Disk => FetchError::Disk(error.reason),
            _ => FetchError::Failed(error.reason),
        }
    }

    /// Downloads `files` of the NZB to `raw` as they were posted, from what is kept of
    /// them on. Fails early when more is missing than the PAR2 files could replace.
    async fn fetch(&self, files: &[usize]) -> Result<Vec<Posted>, FetchError> {
        self.engine.set_unpacking(self.id, Unpacking::Fetching);
        tokio::fs::create_dir_all(&self.raw).await?;
        let mut kept = Vec::with_capacity(files.len());
        for &file in files {
            kept.push(self.kept(file).await?);
        }
        let bytes = |segments: &[Segment]| segments.iter().map(|s| u64::from(s.bytes)).sum::<u64>();
        let total: u64 = files.iter().map(|&f| self.nzb.files[f].bytes()).sum();
        let mut progress = Progress {
            done: 0,
            articles: 0,
            lost: 0,
        };
        for (&file, kept) in files.iter().zip(&kept) {
            progress.done += bytes(&self.nzb.files[file].segments[..kept.segments]);
            progress.articles += kept.segments as u64;
            if is_checkable(self.nzb.files[file].name()) {
                progress.lost += kept.lost;
            }
        }
        self.limits
            .check_space(&self.raw, total - progress.done)
            .map_err(|e| self.failed(e))?;
        if let Some(job) = self.engine.jobs.lock().expect("jobs").get_mut(self.id) {
            job.total = total;
        }
        let state = State::Downloading {
            done: progress.done,
        };
        self.engine.set(self.id, state);
        let mut posted = Vec::with_capacity(files.len());
        for (&file, kept) in files.iter().zip(kept) {
            let kept = self.fetch_file(file, kept, &mut progress).await?;
            let (_, holes) = kept.holes();
            posted.push(Posted {
                path: self.raw.join(file.to_string()),
                subject: self.nzb.files[file].name().to_owned(),
                yenc: kept.name,
                par2: None,
                holes,
            });
        }
        if let Some(job) = self.engine.jobs.lock().expect("jobs").get_mut(self.id) {
            job.retry_attempt = 0;
        }
        Ok(posted)
    }

    fn sidecar(&self, file: usize) -> PathBuf {
        self.raw.join(format!("{file}.json"))
    }

    /// What is kept of `file`: nothing when the file itself is gone.
    async fn kept(&self, file: usize) -> Result<Kept, FetchError> {
        if !tokio::fs::try_exists(self.raw.join(file.to_string())).await? {
            return Ok(Kept::default());
        }
        let saved = tokio::fs::read(self.sidecar(file)).await.ok();
        let kept = saved.and_then(|json| serde_json::from_slice::<Kept>(&json).ok());
        Ok(kept
            .filter(|kept| kept.segments <= self.nzb.files[file].segments.len())
            .unwrap_or_default())
    }

    /// Syncs `out` and saves what is kept of `file`.
    async fn keep(
        &self,
        file: usize,
        kept: &Kept,
        out: &mut tokio::fs::File,
    ) -> std::io::Result<()> {
        out.flush().await?;
        out.sync_data().await?;
        let (path, part) = (self.sidecar(file), self.raw.join(format!("{file}.part")));
        tokio::fs::write(&part, serde_json::to_vec(kept)?).await?;
        tokio::fs::rename(&part, &path).await
    }

    async fn fetch_file(
        &self,
        file: usize,
        mut kept: Kept,
        progress: &mut Progress,
    ) -> Result<Kept, FetchError> {
        let segments = &self.nzb.files[file].segments;
        if kept.segments == segments.len() && !segments.is_empty() {
            return Ok(kept);
        }
        let path = self.raw.join(file.to_string());
        let mut out = tokio::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(kept.segments == 0)
            .open(&path)
            .await?;
        let result = self
            .fetch_segments(file, &mut kept, &mut out, progress)
            .await;
        if result.is_ok() {
            out.set_len(kept.holes().0).await?;
        }
        // What was written is kept, also when the download stops here.
        self.keep(file, &kept, &mut out).await?;
        result.map(|()| kept)
    }

    async fn fetch_segments(
        &self,
        file: usize,
        kept: &mut Kept,
        out: &mut tokio::fs::File,
        progress: &mut Progress,
    ) -> Result<(), FetchError> {
        let (engine, segments) = (self.engine, &self.nzb.files[file].segments);
        let checkpoint = engine.checkpoint_bytes.load(Ordering::Relaxed);
        let largest = segments.iter().map(|s| u64::from(s.bytes)).max();
        let ahead = usize::try_from(AHEAD_BYTES / largest.unwrap_or(1).max(1));
        let ahead = ahead.unwrap_or(AHEAD).clamp(4, AHEAD);
        let counts = is_checkable(self.nzb.files[file].name());
        let mut since = 0;
        while kept.segments < segments.len() {
            if !engine.clear_to_go(self.id, self.cancel).await {
                return Err(FetchError::Cancelled);
            }
            let _activity = Activity::download(&engine.signals);
            // Each in a task of its own: while the speed limit holds this loop, they end and
            // give their connections back.
            let mut bodies = stream::iter(kept.segments..segments.len())
                .map(|i| {
                    let fetch = fetch(Arc::clone(&engine.client), segments[i].clone());
                    AbortOnDropHandle::new(tokio::spawn(fetch))
                })
                .buffered(ahead);
            // A pause lets go of what is asked ahead.
            while !engine.flow.gate.is_paused() {
                let next = self.cancel.run_until_cancelled(bodies.next()).await;
                let Some(body) = next.ok_or(FetchError::Cancelled)? else {
                    break;
                };
                let encoded = u64::from(segments[kept.segments].bytes);
                let body = body.unwrap_or_else(|e| std::panic::resume_unwind(e.into_panic()));
                let body = body.map_err(FetchError::Unavailable)?;
                // One that says it is past the end of its file is as good as lost: written
                // there, it would make a file of any size.
                let body = body.filter(|body| fits(&self.nzb.files[file], body));
                if let Some(body) = body {
                    let size = body.data.len() as u64;
                    let charged = engine.flow.limiter.charge(size);
                    let charged = self.cancel.run_until_cancelled(charged).await;
                    charged.ok_or(FetchError::Cancelled)?;
                    out.seek(std::io::SeekFrom::Start(body.offset)).await?;
                    out.write_all(&body.data).await?;
                    kept.took(&body);
                    since += size;
                } else {
                    kept.lost += encoded;
                    if let Some(job) = engine.jobs.lock().expect("jobs").get(self.id) {
                        job.missing.fetch_add(1, Ordering::Relaxed);
                    }
                    if counts {
                        progress.lost += encoded;
                    }
                }
                kept.segments += 1;
                progress.done += encoded;
                progress.articles += 1;
                engine.advance(self.id, progress.done, progress.articles, Instant::now());
                if progress.lost > self.parity {
                    let reason = "Missing articles on every provider, more than the PAR2 files \
                                  of the post can repair.";
                    return Err(FetchError::Failed(reason.into()));
                }
                if since >= checkpoint {
                    self.keep(file, kept, out).await?;
                    since = 0;
                }
            }
        }
        Ok(())
    }
}

/// Whether `body` can be a part of `file`: it ends within the size the NZB gives the
/// file, or its articles can add up to. Twice that, as an NZB can be a little wrong.
fn fits(file: &nzb::File, body: &Body) -> bool {
    let length = body.data.len() as u64;
    let parts = length.saturating_mul(file.segments.len() as u64);
    let most = file.bytes().max(parts).saturating_mul(2);
    body.offset
        .checked_add(length)
        .is_some_and(|end| end <= most)
}

/// The body of `segment`, from the first of its ids a provider has whole; `None` when
/// there is none. Fails when the providers cannot say.
async fn fetch(client: Arc<Client>, segment: Segment) -> Result<Option<Body>, String> {
    let mut asked = HashSet::new();
    for id in std::iter::once(&segment.id).chain(&segment.alternates) {
        if id.is_empty() || !asked.insert(id) {
            continue;
        }
        match client.body(id, Workload::Queue, BodyOpts::default()).await {
            Ok(body) => return Ok(Some(body)),
            Err(
                nntp::Error::NotFound
                | nntp::Error::CrcMismatch { .. }
                | nntp::Error::Yenc(_)
                | nntp::Error::TooLarge
                | nntp::Error::InvalidArgument(_),
            ) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(None)
}

/// What a fetch did, in the files it was asked for.
struct Progress {
    /// Encoded bytes asked for, also those no provider has.
    done: u64,
    articles: u64,
    /// Encoded bytes of media and archives no provider has.
    lost: u64,
}

/// Fills `head` from the start of the file at `path`; `false` when it is shorter.
async fn read_head(path: &Path, head: &mut [u8]) -> std::io::Result<bool> {
    use tokio::io::AsyncReadExt as _;
    match tokio::fs::File::open(path).await?.read_exact(head).await {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}
