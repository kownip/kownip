//! The socket's JSON (plan 4.1).

use super::room::Phase;

/// The phase as the wire names it.
pub fn phase_name(phase: &Phase) -> &'static str {
    match phase {
        Phase::Paused => "paused",
        Phase::Playing => "playing",
        Phase::Waiting { .. } => "waiting",
        Phase::Ended => "ended",
    }
}
