//! Shared infrastructure, mirroring Go's `internal/platform`.
//!
//! Each module names the Go package it replaces.

pub mod api;
pub mod config;
pub mod db;
pub mod identity;
pub mod languagecode;
pub mod logging;
pub mod logs;
pub mod metrics;
pub mod registry;
pub mod secrets;
pub mod tasks;
