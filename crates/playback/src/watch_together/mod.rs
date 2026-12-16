//! Watch Together: synchronized group watching.
//!
//! [`room`] is the pure state machine for one room (phases, the ready gate,
//! commands and control). It does no I/O and reads no clock; later layers
//! (stalls, persistence, transport) drive it with events.

pub mod actor;
pub mod catalog_deps;
pub mod deps;
pub mod http;
pub mod metrics;
pub mod names;
pub mod registry;
pub mod room;
pub mod socket;
pub mod store;
pub mod wire;

#[cfg(test)]
mod mem_store;
