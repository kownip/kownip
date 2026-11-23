//! The sign-in artwork: a few library backdrops that the sign-in page may
//! show before anyone signs in. moss picks them at random and keeps the pick
//! for an hour, so only these images are public.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

use super::Store;

/// The most backdrops in one pick.
pub const MAX: usize = 5;
/// The fewest backdrops worth showing; fewer means the forest photo.
pub const MIN: usize = 3;
/// How long one pick lasts.
pub const KEEP: Duration = Duration::from_secs(60 * 60);

/// One pick: the owners and a number that changes with each pick, for the
/// image URLs, so a browser does not show an old pick from its cache.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pick {
    /// `(owner_kind, owner_id)` of each backdrop, in slot order.
    pub owners: Vec<(String, String)>,
    /// Changes with each new pick.
    pub version: u64,
}

impl Pick {
    /// Whether the pick has enough backdrops to show.
    pub fn usable(&self) -> bool {
        self.owners.len() >= MIN
    }

    /// The image paths for the sign-in page, one per slot.
    pub fn paths(&self) -> Vec<String> {
        (0..self.owners.len())
            .map(|slot| format!("/images/signin/{slot}?v={}", self.version))
            .collect()
    }
}

/// The clock, so tests can move time.
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// Picks the sign-in backdrops and keeps the pick for [`KEEP`].
pub struct SigninArt {
    store: Arc<Store>,
    now: Clock,
    current: Mutex<Option<(Instant, Pick)>>,
}

impl SigninArt {
    /// A picker over `store` on the real clock.
    pub fn new(store: Arc<Store>) -> SigninArt {
        SigninArt::with_clock(store, Arc::new(Instant::now))
    }

    /// A picker over `store` on `now`.
    pub fn with_clock(store: Arc<Store>, now: Clock) -> SigninArt {
        SigninArt {
            store,
            now,
            current: Mutex::new(None),
        }
    }

    /// The pick in effect; a new one when the last is older than [`KEEP`].
    /// A database error gives an empty pick and is tried again next time.
    pub async fn pick(&self) -> Pick {
        let now = (self.now)();
        let mut current = self.current.lock().await;
        if let Some((at, pick)) = current.as_ref() {
            if now.duration_since(*at) < KEEP {
                return pick.clone();
            }
        }
        let version = current.as_ref().map_or(1, |(_, p)| p.version + 1);
        match self.store.random_backdrop_owners(MAX as i64).await {
            Ok(owners) => {
                let pick = Pick { owners, version };
                *current = Some((now, pick.clone()));
                pick
            }
            Err(error) => {
                tracing::warn!(%error, "signin artwork: could not pick backdrops");
                Pick::default()
            }
        }
    }
}

#[cfg(test)]
mod tests;
