//! Acquisition: finding, grabbing and importing releases. This module holds
//! the parts with I/O (indexers, clients, the database); the rules that judge
//! a release are pure and live in [`crate::release`]. Design:
//! `docs/downloaders.md`.
//!
//! - [`search`]: ask every enabled indexer, decide and rank what they list.
//! - [`grab`]: send a release to a download client and record it.
//! - [`poll`]: follow open grabs, [`import`] what finished, put what failed on
//!   the [`blocklist`].
//! - [`requests`]: someone asks for a title; search, grab and follow it
//!   (routes in [`http`]).

pub mod blocklist;
pub mod grab;
pub mod http;
pub mod import;
pub mod poll;
pub mod requests;
pub mod search;
pub mod streams;

#[cfg(test)]
mod tests;
