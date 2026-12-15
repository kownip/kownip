//! Playback history: one stored row per playback session, kept for the admin
//! insights. The session registry is in memory and forgets a session when its
//! link expires; this keeps who played what, how, for how long and how far.
//!
//! - [`logic`]: the rules, with no I/O (what a pass does with a session, the
//!   values of a closed row, viewings and plays).
//! - [`store`]: the `playback_history` table.
//! - [`recorder`]: writes a row when a session opens and follows the registry
//!   on a timer to update, close and reopen rows.
//! - [`refusals`]: the refused starts (`playback_refusals`).
//! - [`reports`]: what players reported about their sessions.

pub mod logic;
pub mod recorder;
pub mod refusals;
pub mod reports;
pub mod store;

pub use logic::{Reading, Row, Viewing};
pub use recorder::Recorder;
pub use store::Store;
