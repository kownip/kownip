//! Acquisition: finding, grabbing and importing releases. This module holds
//! the parts with I/O (indexers, clients, the database); the rules that judge
//! a release are pure and live in [`moss_release`]. Design:
//! `docs/downloaders.md`.
//!
//! - [`activity`]: what the clients say about open grabs now.
//! - [`search`]: ask every enabled indexer, decide and rank what they list.
//! - [`health`]: indexer back-off, limits and the search result cache.
//! - [`grab`]: send a release to a download client and record it.
//! - [`poll`]: follow open grabs, [`import`] what finished, put what failed on
//!   the [`blocklist`].
//! - [`requests`]: someone asks for a title; search, grab and follow it
//!   (routes in [`http`]).
//! - [`tags`]: tag checks and the rule that limits a title's indexers and
//!   clients.
//! - [`titles`]: search a film or episode of the library and grab the best
//!   release (title page searches and the `title-search` job).
//! - [`fast_start`]: download ahead of the files users will likely play
//!   next (the `fast-start` job); [`fast_start_http`] serves the warm
//!   requests kow sends on hover and title open.
//! - [`wanted`]: the timed `wanted-missing`, `wanted-cutoff` and `rss-sync`
//!   jobs.
#![deny(unsafe_code)]

pub mod activity;
pub mod blocklist;
pub mod client_redownload;
pub mod clients;
pub mod codes;
pub mod database_id;
pub mod downloaders;
pub mod fast_start;
pub mod fast_start_http;
pub mod grab;
pub mod grab_history;
mod grab_regroup;
pub mod health;
pub mod http;
pub mod import;
pub mod layout_reconcile;
pub mod naming;
pub mod poll;
pub mod quality;
pub mod redownload;
pub mod requests;
pub mod search;
pub mod stream_sources;
pub mod streams;
pub mod tags;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod titles;
pub mod usenet_check;
pub mod usenet_health;
pub mod usenet_release;
pub mod usenet_repair;
pub mod wanted;

#[cfg(test)]
mod client_dependents_tests;
#[cfg(test)]
mod fast_start_tests;
#[cfg(test)]
mod health_tests;
#[cfg(test)]
mod http_tests;
#[cfg(test)]
mod metadata_tests;
#[cfg(test)]
mod rename_props;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod usenet_check_tests;
#[cfg(test)]
mod usenet_health_tests;
#[cfg(test)]
mod usenet_verify_tests;
#[cfg(test)]
mod wanted_tests;
