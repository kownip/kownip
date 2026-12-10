//! Lets the admin surface pick a directory on the host. A request reads one
//! directory and answers its subdirectories: no file names, sizes, contents or
//! timestamps, and nothing is written. Port of `internal/admin/fs`.

pub mod http;
pub mod service;

pub use service::{Entry, Listing, Service, MAX_ENTRIES};

#[cfg(test)]
mod tests;
