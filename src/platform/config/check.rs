use std::future::Future;
use std::pin::Pin;

use super::Resolved;

/// The applier's async return type, spelled once.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Checks the settings of one feature that a patch would put in effect, before
/// anything is stored. [`crate::export::strm::Export`],
/// [`crate::platform::config::nfs::Nfs`] and [`crate::platform::tls::Tls`] implement it.
pub trait SettingsCheck: Send + Sync {
    /// Whether a change to `key` needs this check.
    fn covers(&self, key: &str) -> bool;
    /// `Ok` when the settings among `resolved` may be stored; else the key
    /// to blame and why.
    fn check<'a>(&'a self, resolved: &'a [Resolved])
        -> BoxFuture<'a, Result<(), (String, String)>>;
}
