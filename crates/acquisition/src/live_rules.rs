//! The limits every release must pass (`KOWNIP_ACQUISITION_MINIMUM_AGE_MINUTES`,
//! `_RETENTION_DAYS`, `_MAXIMUM_SIZE_MB`), shared by every search and changed
//! without a restart.

use std::sync::Arc;

use moss_platform::live::Live;
use moss_release::ReleaseLimits;
use tokio::sync::Notify;

/// The limits in effect. Clones share them.
#[derive(Clone)]
pub struct LiveRules {
    limits: Arc<Live<ReleaseLimits>>,
    changed: Arc<Notify>,
}

impl Default for LiveRules {
    fn default() -> LiveRules {
        LiveRules::new(ReleaseLimits::default())
    }
}

impl LiveRules {
    /// The rules with `limits`.
    pub fn new(limits: ReleaseLimits) -> LiveRules {
        LiveRules {
            limits: Arc::new(Live::new(limits)),
            changed: Arc::new(Notify::new()),
        }
    }

    /// The limits now.
    pub fn limits(&self) -> ReleaseLimits {
        *self.limits.load()
    }

    /// Replaces the limits and looks at the held releases again.
    pub fn set_limits(&self, limits: ReleaseLimits) {
        self.limits.store(limits);
        self.recheck();
    }

    /// Looks at the held releases again soon: the delay profile changed.
    pub fn recheck(&self) {
        self.changed.notify_one();
    }

    /// Notified by [`Self::recheck`].
    pub(crate) fn changed(&self) -> Arc<Notify> {
        Arc::clone(&self.changed)
    }
}
