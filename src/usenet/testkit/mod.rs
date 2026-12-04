// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/testkit/src/lib.rs at aef7af05. See LICENSES/infinidysk-MIT.txt.
//! Test support: a loopback NNTP server and a deterministic yEnc corpus. Compiled for
//! tests only.

mod corpus;
mod server;

pub(crate) use corpus::{encode, post, Article, Corpus};
pub(crate) use server::{Impairment, LoopbackServer};
