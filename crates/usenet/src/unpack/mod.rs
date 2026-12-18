//! Repairs and unpacks a post that was downloaded to disk as it was posted: PAR2 repair
//! ([`Repair`]), then the archives in it ([`unpack`]).
//!
//! Everything here blocks: run it on a blocking thread, with a [`Control`] to stop it. The
//! post is hostile input. Nothing is written under a name it chooses: each unpacked file
//! gets a number in the output folder, links are left out, and only [`Unpacked::stage`]
//! makes names, from cleaned path parts. [`Limits`] bound the files, their bytes and the
//! memory, and the free space is checked before anything is written.

mod extract;
mod repair;
#[cfg(test)]
mod tests;

use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use moss_par2::disk::DiskError;

pub use extract::{unpack, Unpacked};
pub use repair::Repair;

use crate::plan::names;

/// What went wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// The post does not hold the bytes it should: a PAR2 repair can help.
    Damaged,
    /// No known password opens an archive.
    Password,
    /// The disk is too full, or cannot be written.
    Disk,
    /// [`Control::cancel`] was called.
    Cancelled,
    /// Anything else: the post cannot be used.
    Unusable,
}

/// Why a repair or an unpack failed. Never holds a password.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}{reason}", .file.as_deref().map(|f| format!("{f}: ")).unwrap_or_default())]
pub struct UnpackError {
    pub fault: Fault,
    /// The file of the post it is about.
    pub file: Option<String>,
    /// The reason, without the file name.
    pub reason: String,
}

impl UnpackError {
    fn new(fault: Fault, reason: impl Into<String>) -> Self {
        Self {
            fault,
            file: None,
            reason: reason.into(),
        }
    }

    fn cancelled() -> Self {
        Self::new(Fault::Cancelled, "cancelled")
    }

    fn of(mut self, file: &str) -> Self {
        self.file.get_or_insert_with(|| file.to_owned());
        self
    }
}

/// An error of the disk the job is on, not of the post.
impl From<io::Error> for UnpackError {
    fn from(error: io::Error) -> Self {
        Self::new(Fault::Disk, format!("the disk of the downloader: {error}"))
    }
}

impl From<DiskError> for UnpackError {
    fn from(error: DiskError) -> Self {
        match error {
            DiskError::Io(error) => error.into(),
            DiskError::Par2(moss_par2::Error::Cancelled) => Self::cancelled(),
            DiskError::Par2(error) => Self::new(Fault::Damaged, format!("PAR2 repair: {error}")),
        }
    }
}

/// Stops a repair or an unpack from another thread, and tells how far it is.
#[derive(Default)]
pub struct Control {
    cancelled: AtomicBool,
    rar: rars::ReadCancellation,
    done: Arc<AtomicU64>,
    total: AtomicU64,
}

impl Control {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.rar.cancel();
    }

    /// How much of the work known so far is done, `0..=99`.
    #[must_use]
    pub fn percent(&self) -> u8 {
        let (done, total) = (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        );
        let percent = u128::from(done) * 100 / u128::from(total.max(1));
        u8::try_from(percent.min(99)).expect("99 at most")
    }

    fn check(&self) -> Result<(), UnpackError> {
        if self.cancelled.load(Ordering::Relaxed) {
            Err(UnpackError::cancelled())
        } else {
            Ok(())
        }
    }

    /// Starts to count from nothing, up to `total`.
    fn expect(&self, total: u64) {
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
    }
}

/// How much one post may take.
#[derive(Clone, Copy)]
pub struct Limits {
    /// Files in all its archives.
    pub files: usize,
    /// Bytes unpacked from all its archives, nested ones included: this many times the
    /// post, and `bytes` more.
    pub ratio: u64,
    pub bytes: u64,
    /// Bytes of one dictionary of an unpacker.
    pub dictionary: u64,
    /// Bytes to leave free on the disk.
    pub reserve: u64,
    /// The free bytes of the disk a folder is on; `None` when it cannot be read.
    pub free: fn(&Path) -> Option<u64>,
    pub threads: usize,
    /// Bytes of recovery data a repair holds in memory.
    pub repair_memory: usize,
}

impl Limits {
    /// The usual limits. Media hardly packs, so twenty times the post (and room for a
    /// small one) is far more than a real post needs.
    #[must_use]
    pub fn new(free: fn(&Path) -> Option<u64>) -> Self {
        Self {
            files: 10_000,
            ratio: 20,
            bytes: 1 << 30,
            dictionary: 512 << 20,
            reserve: 512 << 20,
            free,
            threads: std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2)),
            repair_memory: 256 << 20,
        }
    }

    /// Refuses to write `bytes` more to the disk `dir` is on when it has no room.
    pub fn check_space(&self, dir: &Path, bytes: u64) -> Result<(), UnpackError> {
        let needed = bytes.saturating_add(self.reserve);
        match (self.free)(dir) {
            Some(free) if free < needed => Err(UnpackError::new(
                Fault::Disk,
                format!(
                    "not enough free disk space: {} needed, {} free",
                    megabytes(needed),
                    megabytes(free)
                ),
            )),
            _ => Ok(()),
        }
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1_000_000))
}

/// One file of a post on disk, as it was posted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Posted {
    pub path: PathBuf,
    /// The name in the NZB.
    pub subject: String,
    /// The name in its articles.
    pub yenc: Option<String>,
    /// The name its PAR2 set gives it ([`Repair::name`]).
    pub par2: Option<String>,
    /// The ranges no article filled (they hold zeros), in order; [`Self::LOST`] for a
    /// file no article of which was found.
    pub holes: Vec<Range<u64>>,
}

impl Posted {
    /// The hole of a file of which nothing is there, whatever its length.
    pub const LOST: Range<u64> = 0..u64::MAX;

    fn name(&self) -> &str {
        names::pick_name(self.par2.as_deref(), &self.subject, self.yenc.as_deref()).0
    }

    /// Whether the import cannot do without it: media, or part of an archive.
    fn is_needed(&self) -> bool {
        let name = self.name();
        names::classify(name) != names::Kind::Plain || names::media_kind(name).is_some()
    }
}
