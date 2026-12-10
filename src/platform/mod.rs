//! Shared infrastructure, mirroring Go's `internal/platform`.
//!
//! Each module names the Go package it replaces.

pub mod api;
pub mod background;
pub mod changes;
pub mod config;
pub mod db;
#[cfg(test)]
pub mod golden;
pub mod http;
pub mod identity;
pub mod languagecode;
pub mod live;
pub mod logging;
pub mod logs;
pub mod metrics;
pub mod random;
pub mod ratelimit;
pub mod registry;
pub mod schedules;
pub mod sealed;
pub mod secrets;
pub mod tasks;
#[cfg(test)]
pub mod testlog;
pub mod timer;
pub mod tls;
