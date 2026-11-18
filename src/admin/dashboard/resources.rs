//! The process, storage and library-root part of the dashboard. Port of
//! `internal/admin/dashboard/resources.go`.
//!
//! A missing part is omitted from the response, so one unreadable path does
//! not hide the rest.

use std::sync::Arc;

use super::http::{BoxFuture, LibrariesFn};
use crate::catalog::Library;

/// Process memory use. Go read `runtime.MemStats`; moss-server supplies the
/// allocator's own figures (handoff O20).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Memory {
    /// Bytes allocated and still live.
    pub alloc_bytes: u64,
    /// Bytes obtained from the operating system.
    pub sys_bytes: u64,
}

/// The data directory's filesystem. `free_bytes` is space available to this
/// process, not just unallocated.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DataDirSpace {
    /// Bytes available to this process.
    pub free_bytes: i64,
    /// The filesystem's size.
    pub total_bytes: i64,
}

/// Whether a library's root path can be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryRoot {
    /// The library's id.
    pub library_id: String,
    /// Whether the root is readable.
    pub readable: bool,
}

/// The process and storage part of the dashboard. A `None` part is omitted
/// from the response.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resources {
    /// The process's memory use.
    pub memory: Option<Memory>,
    /// Free and total space of the data directory.
    pub data_dir: Option<DataDirSpace>,
    /// One entry per library, in list order.
    pub library_roots: Option<Vec<LibraryRoot>>,
}

/// The allocator's figures for the process. moss-server implements it over
/// jemalloc; a build without that allocator reports `None` and the field stays
/// out of the response.
pub trait MemoryStats: Send + Sync {
    /// The process's memory use, or `None` when the allocator cannot report.
    fn memory(&self) -> Option<Memory>;
}

/// A [`MemoryStats`] that never reports: no allocator, no memory section.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoMemory;

impl MemoryStats for NoMemory {
    fn memory(&self) -> Option<Memory> {
        None
    }
}

/// Builds a [`super::Sources`] resources function. `libraries` is needed for
/// `library_roots`; `None` leaves them out. The function itself never fails:
/// each part that cannot be read is left `None`.
pub fn resources_source(
    data_dir: String,
    libraries: Option<LibrariesFn>,
    memory: Arc<dyn MemoryStats>,
) -> impl Fn() -> BoxFuture<'static, Result<Resources, String>> + Send + Sync {
    move || {
        let data_dir = data_dir.clone();
        let libraries = libraries.clone();
        let memory = Arc::clone(&memory);
        Box::pin(async move {
            let mut resources = Resources {
                memory: memory.memory(),
                ..Resources::default()
            };

            if !data_dir.is_empty() {
                if let Ok((free, total)) = disk_space(&data_dir) {
                    resources.data_dir = Some(DataDirSpace {
                        free_bytes: free,
                        total_bytes: total,
                    });
                }
            }

            if let Some(libraries) = libraries {
                if let Ok(libs) = libraries().await {
                    resources.library_roots = Some(
                        libs.iter()
                            .map(|library| LibraryRoot {
                                library_id: library.id.clone(),
                                readable: dir_readable(&library.root_path),
                            })
                            .collect(),
                    );
                }
            }

            Ok(resources)
        })
    }
}

/// The free and total bytes of the filesystem holding `path`.
pub fn disk_space(path: &str) -> Result<(i64, i64), String> {
    let stats = rustix::fs::statfs(path).map_err(|e| e.to_string())?;
    let block_size = stats.f_bsize as i64;
    Ok((
        stats.f_bavail as i64 * block_size,
        stats.f_blocks as i64 * block_size,
    ))
}

/// Whether `path` is a directory that can be opened. A missing or unreadable
/// root is not an error: it is simply not readable.
pub fn dir_readable(path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_dir() {
        return false;
    }
    std::fs::File::open(path).is_ok()
}

/// The library type `resources_source` reads; kept so a caller can name it.
pub type Libraries = Vec<Library>;
