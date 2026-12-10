//! Stand-ins that exist only to test and to develop offline. Product code must
//! not use them: `scripts/check-mock-boundary.sh` enforces it, and the module is
//! compiled only for tests or with the `mock` feature.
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
