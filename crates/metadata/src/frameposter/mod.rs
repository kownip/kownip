//! Posters taken from the video itself, for titles that have no art.
//!
//! [`sample`] reads a few dozen keyframes spread over the body of the file
//! ([`pick::candidate_times`]); [`pick`] rejects the unusable ones, ranks the
//! rest and places a 2:3 crop on the winner, and [`render`] writes the
//! poster and backdrop. [`tasks`] runs it as a background job for titles
//! without artwork; the `poster-dev` command runs it on files and writes a
//! contact sheet, to tune the picker.

pub mod pick;
pub mod sample;
pub mod tasks;

#[cfg(test)]
mod tasks_tests;
#[cfg(test)]
mod tests;

pub use pick::{candidate_times, pick, Candidate, Fit, Pick, Rect, Reject, Scored};
pub use sample::{render, sample};
