//! The supported embedding entry point: `Engine`, its options, the public DTOs
//! and the capability rules (Go's package `vod`).
//!
//! Everything else in this crate mirrors `internal/`, which Go's import rules
//! keep unreachable from another module. This module is what a caller (moss)
//! uses: `Engine::new` returns an engine whose handler serves the same URL
//! grammar and the same bytes as the vod binary.
pub use crate::source::{File, Id, Source};

// Go's root package aliases these values, so an embedder writes
// `vod.ErrUnauthorized` rather than reaching into an internal error package.
// The Rust spelling is `vod::api::ERR_UNAUTHORIZED`; `Error::is` is `errors.Is`.
pub use crate::source::httpfile::ERR_RANGE_UNSUPPORTED;
pub use crate::source::ERR_NOT_FOUND;
pub use crate::verr::{
    ERR_FORBIDDEN, ERR_UNAUTHORIZED, ERR_UNSUPPORTED_CODEC, ERR_UNSUPPORTED_FORMAT,
};

/// The request and response values `Handler::handle` takes and returns (Go's
/// `*http.Request` / `http.ResponseWriter`); re-exported so an embedder never
/// has to name the engine's internal `httpx` module.
pub use crate::httpx::{
    AuthorizerRequest, Headers, Request, RequestCompletion, Response, WireError, WriteOutcome,
    ERR_COMPLETION_DROPPED,
};

/// How far before a seek target a client fetches the segmented subtitles
/// (`seg-K-tN.ass`, and `seg-K-tN.vtt` of a Cues-loaded Matroska file): a
/// segment holds the cues that start in it.
pub use crate::httpx::SUBTITLE_LOOKBACK_MS;

/// Go's `context.Context` and the `context.CancelFunc` pair, re-exported
/// because a request carries one: Go's server hands `ServeHTTP` a request
/// whose context it cancels when the client disconnects, and an embedding
/// server does the same by putting a cancelable child in
/// [`Request::context`] and keeping the matching [`CancelFunc`] in its
/// transport. See [`Handler::serve`](engine::Handler::serve) for the contract.
pub use crate::context::{CancelFunc, Context};

pub mod types;
pub use types::*;

pub mod json;

pub mod capability;
pub use capability::*;

pub mod location;
pub use location::*;

pub mod probe;
pub use probe::*;

pub mod hwaccel;
pub use hwaccel::*;

pub mod engine;
pub use engine::*;

#[cfg(test)]
mod audio_transcode_tests;

#[cfg(test)]
mod capability_tests;

#[cfg(test)]
mod codec_honesty_tests;

#[cfg(test)]
mod location_tests;

#[cfg(test)]
mod probe_tests;

#[cfg(test)]
mod types_tests;

#[cfg(test)]
mod transcode_wiring_tests;

#[cfg(test)]
mod engine_tests;

#[cfg(test)]
mod subtitle_serve_tests;
