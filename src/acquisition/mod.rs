//! Acquisition: finding, grabbing and importing releases. This module holds
//! the parts with I/O (indexers, clients, the database); the rules that judge
//! a release are pure and live in [`crate::release`]. Design:
//! `docs/downloaders.md`.
//!
//! - [`search`]: ask every enabled indexer, decide and rank what they list.
//! - [`grab`]: send a release to a download client and record it.

pub mod grab;
pub mod search;

#[cfg(test)]
mod tests;
