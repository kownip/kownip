//! The download client and indexer settings and their store.

pub mod downloader;
pub mod model;
pub mod store;

#[cfg(test)]
mod sealed_tests;
#[cfg(test)]
mod store_tests;
