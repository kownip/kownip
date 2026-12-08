//! vod: a video-on-demand engine that serves HLS and DASH from MP4, MKV and
//! WebM files by remuxing. Rust port of the Go implementation.
// The test helpers need `unsafe` (libc calls); product code never does.
#![cfg_attr(not(any(test, feature = "test-support")), forbid(unsafe_code))]
#![cfg_attr(any(test, feature = "test-support"), deny(unsafe_code))]
// Go parity for the ported surface: Go identifiers keep their spelling
// (`VOD_...`, `TrackArray`), and exported Go API is ported even where this
// crate has no caller for it yet.
#![allow(non_upper_case_globals, non_snake_case, dead_code)]
// Ported Go functions keep their Go parameter lists; bundling arguments into
// structs would break the 1:1 mapping with the code being ported.
#![allow(clippy::too_many_arguments)]
// Go's multi-value returns and `func`-typed fields become tuples and boxed
// closures here; a type alias per call site would obscure that mapping.
#![allow(clippy::type_complexity)]

#[macro_use]
pub mod error;
pub mod capability;
pub mod codec;
pub mod context;
pub mod ebml;
pub(crate) mod goflate;
pub mod gofmt;
pub mod goos;
pub mod gotime;
pub mod localtime;
pub(crate) mod lru;
pub mod media;
pub mod source;
/// Go's package-level aliases: `vod.Source`, `vod.File` (and the byte-oriented
/// `vod.Id` that replaces Go's `string` ID).
pub use source::{File, Id, Source};
pub mod verr;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

pub mod mp4;

pub mod hls;
pub mod mkv;
pub mod segment;

pub mod dash;

pub mod webm;

pub mod mpegts;

pub mod subtitles;

pub mod httpx;

pub mod transcode;

pub mod api;

pub mod database;
pub mod indexstore;
