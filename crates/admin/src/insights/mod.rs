//! The admin insights: what was played, by whom, how and when, read from the
//! playback history (`moss_playback::history`) and the daily record
//! ([`crate::metricshistory::daily`]). Seven endpoints under
//! `/api/v1/admin/insights/`; `InsightsRange` in `api/openapi.yaml` defines the
//! terms.
//!
//! - [`buckets`]: cutting a range into days, weeks or months in a time zone.
//! - [`compute`]: plays, counts and rankings over the rows, with no I/O.
//! - [`store`]: the reads.
//! - [`http`]: the range parameters and the answers.

pub mod buckets;
pub mod compute;
pub mod http;
pub mod store;

pub use http::{Handler, LiveFn};

#[cfg(test)]
mod tests;
