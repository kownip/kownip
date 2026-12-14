//! The aggregated admin dashboard: health, libraries, jobs and recent media
//! activity in one response, so an admin tool does not stitch several calls
//! together. Port of `internal/admin/dashboard`.
//!
//! Every part comes from a small closure in [`Sources`]; the app composition
//! wires the real sources.

pub mod http;
pub mod resources;
pub mod watching;

pub use http::{parse_count, Handler, JobsSummary, MetadataProvider, ServerInfo, Sources};
pub use resources::{
    dir_readable, disk_space, resources_source, DataDirSpace, LibraryRoot, Memory, MemoryStats,
    NoMemory, Resources,
};

#[cfg(test)]
mod tests;
