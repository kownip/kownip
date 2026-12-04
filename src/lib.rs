//! moss: the media server and API for libraries, metadata, accounts, playback
//! and watch state.
//!
//! The server began as a port of a Go implementation. Comments that cite
//! `internal/...`, `cmd/...` or `parity/...` paths point into that Go tree,
//! which was removed and is kept at the git tag `go-final` (read it with
//! `git show go-final:<path>`). Everything that every feature shares lives
//! under [`platform`]; [`json`] replaces Go's `encoding/json` so that response
//! bytes stay exactly what the Go server wrote.
//!
//! Test and offline-development stand-ins live in `mock` (compiled for tests or
//! with the `mock` feature only); product code must not use them.
#![deny(unsafe_code)]

pub mod http;
pub mod json;
pub mod lounge;
#[cfg(any(test, feature = "mock"))]
pub mod mock;
pub mod platform;
pub mod playback;
pub mod timestamp;

pub mod accounts;
pub mod acquisition;
pub mod admin;
pub mod app;
pub mod catalog;
pub mod download;
pub mod export;
pub mod indexer;
pub mod metadata;
pub mod naming;
pub mod release;
pub mod scan;
pub mod schedule;
pub mod search;
pub mod segments;
pub mod server;
pub mod storage;
pub mod usenet;
pub mod vodengine;

/// The `User-Agent` moss sends to indexers and download clients. Some
/// indexers (NZBgeek) refuse a request without one.
pub const USER_AGENT: &str = concat!("kownip/", env!("CARGO_PKG_VERSION"));

/// The vod crate. Only [`vodengine`] may name it: `scripts/check-vod-boundary.sh`
/// enforces that every other module goes through the boundary.
pub use vod;
