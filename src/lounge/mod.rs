//! Lounge rooms: synchronized group watching.
//!
//! [`room`] is the pure state machine for one room (phases, the ready gate,
//! commands and control). It does no I/O and reads no clock; later layers
//! (stalls, persistence, transport) drive it with events.

pub mod names;
pub mod room;
pub mod store;
