//! moss: the media server and API for libraries, metadata, accounts, playback
//! and watch state.
//!
//! The server began as a port of a Go implementation. Comments that cite
//! `internal/...`, `cmd/...` or `parity/...` paths point into that Go tree,
//! which was removed and is kept at the git tag `go-final` (read it with
//! `git show go-final:<path>`). Everything that every feature shares lives
//! in the `moss-platform` crate ([`moss_platform`]).
//!
//! Test and offline-development stand-ins live in the `moss-mock` crate (a
//! dev-dependency, and behind the `mock` feature for tmdb-stub); product code
//! must not use them.
#![deny(unsafe_code)]

pub mod lounge;
pub mod playback;

pub mod accounts;
pub mod acquisition;
pub mod admin;
pub mod app;
pub mod catalog;
pub mod download;
pub mod export;
pub mod indexer;
pub mod metadata;
pub mod scan;
pub mod search;
pub mod segments;
pub mod server;

/// The `User-Agent` moss sends to indexers and download clients. Some
/// indexers (NZBgeek) refuse a request without one.
pub const USER_AGENT: &str = concat!("kownip/", env!("CARGO_PKG_VERSION"));
