//! DASH manifest construction.
mod mpd;
pub use mpd::*;

#[cfg(test)]
mod golden_tests;
