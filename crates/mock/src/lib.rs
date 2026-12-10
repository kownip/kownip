//! Stand-ins that exist only to test and to develop offline. Product code must
//! not use them: `scripts/check-mock-boundary.sh` enforces it. Other crates take
//! this one as a dev-dependency; moss also takes it behind its `mock` feature,
//! for the tmdb-stub binary.
#![deny(unsafe_code)]
//!
//! - [`http`]: a fake HTTP server that records requests (indexers, download
//!   clients).
//! - [`oidc`]: a fake outside OpenID Connect provider (sign-in tests).
//! - [`tmdb`]: a fake TMDB API (also the `tmdb-stub` binary).
//! - [`vod`]: a canned in-memory vod engine.

pub mod http;
pub mod oidc;
pub mod tmdb;
pub mod vod;
