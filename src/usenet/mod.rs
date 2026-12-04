//! The in-house Usenet engine: provider connections, yEnc, NZB files, and seekable
//! reads over posted files and the stored members of RAR and 7z archives.
//!
//! Design: `docs/usenet-engine.md`. Much of it is derived from InfiniDysk (MIT) and the
//! yEnc kernels from usenet-rs (MIT); each such file names its source, and the notices
//! are in `LICENSES/`. Other modules use only what this module re-exports
//! (`scripts/check-usenet-boundary.sh`).

pub mod archive;
pub mod layout;
pub mod nntp;
pub mod nzb;
pub mod reader;
#[cfg(test)]
mod testkit;
pub mod yenc;
