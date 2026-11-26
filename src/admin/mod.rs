//! The admin portal's API. Port of `internal/admin`.

#[cfg(test)]
mod admin_tests;

pub mod accessadmin;
pub mod acquisition;
pub mod adminsearch;
pub mod dashboard;
pub mod diagnostics;
pub mod fs;
pub mod hardware;
pub mod images;
pub mod issues;
pub mod jobsapi;
pub mod metricshistory;
pub mod naming;
pub mod peer;
pub mod quality;
pub mod schedules;
pub mod settings;
pub mod streams;
pub mod titles;
pub mod useradmin;
