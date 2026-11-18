//! moss, ported from Go.
//!
//! Modules mirror the Go package tree under `internal/`. Everything that every
//! feature shares lives under [`platform`]; [`json`] replaces Go's
//! `encoding/json` so that response bytes match the Go server's exactly.
#![forbid(unsafe_code)]

pub mod gotime;
pub mod http;
pub mod json;
#[cfg(any(test, feature = "mock"))]
pub mod mock;
pub mod platform;
pub mod playback;

pub mod accounts;
pub mod admin;
pub mod app;
pub mod catalog;
pub mod server;
pub mod storage;
pub mod vodengine;

/// The vod crate. Only [`vodengine`] may name it: `scripts/check-vod-boundary.sh`
/// enforces that every other module goes through the boundary.
pub use vod;
