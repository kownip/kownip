//! The ways other apps read the library: the WebDAV share ([`dav`]), the
//! signed per-file links under `/x/` ([`mount`]), the NFS export ([`nfs`]),
//! and the FUSE file system's answers (`fuse`, built on Linux with the
//! `fuse` feature, and for tests).

pub mod dav;
#[cfg(any(test, all(target_os = "linux", feature = "fuse")))]
pub mod fuse;
pub mod mount;
pub mod nfs;
