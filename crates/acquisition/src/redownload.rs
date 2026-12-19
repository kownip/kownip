//! Searches again for a grab that no request holds, after its download
//! failed or an administrator removed and blocklisted it (Sonarr's
//! "redownload failed" and "remove and blocklist"). A grab a request holds is
//! searched for by the request (`Requests`).
//!
//! While such a search runs, the grab it replaces is marked
//! ([`is_researching`]), so a title's acquisition list keeps showing the
//! failed grab as searching again instead of nothing.

use std::sync::Arc;

use super::grab::{GrabError, GrabStore};
use super::holds::How;
use super::poll::{GrabEvents, Removed};
use super::requests::RequestStore;
use super::titles::{Error as SearchError, TitleKind, TitleSearch};
use moss_catalog::history::{self, TitleRef};
use moss_platform::background::Background;
use moss_platform::db::Db;

/// Grabs whose items are being searched again in this process now, by id,
/// with how many searches hold each (a failure and a "remove and blocklist"
/// of one grab can overlap). Process-wide so that the acquisition route can
/// read it; ids are unique, so tests do not see each other.
static RESEARCHING: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, usize>>,
> = std::sync::LazyLock::new(Default::default);

/// Whether the items of grab `grab_id` are being searched again now.
pub fn is_researching(grab_id: &str) -> bool {
    RESEARCHING
        .lock()
        .expect("researching")
        .get(grab_id)
        .is_some_and(|n| *n > 0)
}

/// Every grab whose items are being searched again now.
pub fn researching() -> Vec<String> {
    RESEARCHING
        .lock()
        .expect("researching")
        .iter()
        .filter(|(_, n)| **n > 0)
        .map(|(id, _)| id.clone())
        .collect()
}

/// Marks a grab as searched again until dropped, also when the search
/// fails or panics.
#[must_use]
pub(crate) struct Researching(String);

impl Researching {
    /// Marks `grab_id`.
    pub(crate) fn mark(grab_id: &str) -> Researching {
        *RESEARCHING
            .lock()
            .expect("researching")
            .entry(grab_id.to_string())
            .or_default() += 1;
        Researching(grab_id.to_string())
    }
}

impl Drop for Researching {
    fn drop(&mut self) {
        let mut set = RESEARCHING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = set.get_mut(&self.0) {
            *n -= 1;
            if *n == 0 {
                set.remove(&self.0);
            }
        }
    }
}

/// Searches again for grabs without a request.
#[derive(Clone)]
pub struct Redownload {
    db: Db,
    requests: RequestStore,
    search: Arc<TitleSearch>,
    background: Background,
}

impl Redownload {
    /// A listener that searches with `search` on the app's `background`
    /// work (shutdown stops and waits for a search); `requests` tells which
    /// grabs a request holds.
    pub fn new(
        db: Db,
        requests: RequestStore,
        search: Arc<TitleSearch>,
        background: Background,
    ) -> Redownload {
        Redownload {
            db,
            requests,
            search,
            background,
        }
    }

    /// Searches for the items of grab `grab_id` now. Does nothing when a
    /// request holds the grab. Errors are logged.
    pub async fn research(&self, grab_id: &str) {
        match self.requests.holds_grab(grab_id).await {
            Ok(false) => {}
            Ok(true) => return,
            Err(e) => {
                tracing::warn!(grab = %grab_id, error = %e, "redownload: cannot read who holds the grab");
                return;
            }
        }
        let grab = match GrabStore::new(self.db.clone()).get(grab_id).await {
            Ok(Some(grab)) => grab,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(grab = %grab_id, error = %e, "redownload: cannot read the grab");
                return;
            }
        };
        let Some(target) = &grab.target else {
            return;
        };
        let refs = match history::targets(&self.db, target).await {
            Ok(refs) => refs,
            Err(e) => {
                tracing::warn!(grab = %grab_id, error = %e, "redownload: cannot find the title");
                return;
            }
        };
        for r in refs {
            self.search_one(grab_id, &r).await;
        }
    }

    async fn search_one(&self, grab_id: &str, r: &TitleRef) {
        let done = match (r.kind.as_str(), &r.episode_id) {
            (_, Some(episode)) => self
                .search
                .search_episode(episode, How::Automatic)
                .await
                .map(|_| ()),
            ("movie", None) => self
                .search
                .search_title(TitleKind::Movie, &r.id, How::Automatic, &|_| {})
                .await
                .map(|_| ()),
            _ => {
                tracing::info!(grab = %grab_id, series = %r.id, "redownload: a season grab is not searched again");
                return;
            }
        };
        match done {
            Ok(()) => {}
            // The search found a release that an active grab is already
            // downloading: nothing failed.
            Err(SearchError::Grab(GrabError::AlreadyGrabbed { grab_id: active }, _)) => {
                tracing::info!(grab = %grab_id, active = %active, "redownload: a release is already on its way");
            }
            Err(e) => {
                tracing::warn!(grab = %grab_id, error = %e, "redownload: the search failed");
            }
        }
    }

    /// Runs [`research`](Self::research) as tracked background work that
    /// stops at shutdown. The grab is marked before this returns, so it
    /// shows as searched again from the moment its failure is reported until
    /// the search ends.
    fn spawn(&self, grab_id: &str) {
        let mark = Researching::mark(grab_id);
        let this = self.clone();
        let grab_id = grab_id.to_string();
        let stop = self.background.token();
        self.background.spawn("redownload", async move {
            tokio::select! {
                () = this.research(&grab_id) => {}
                () = stop.cancelled() => {
                    tracing::info!(grab = %grab_id, "redownload: shutdown stopped the search");
                }
            }
            drop(mark);
        });
    }
}

/// The listeners for grab events: the requests first, then the search for
/// grabs no request holds, which runs on `background`.
pub fn events(
    requests: Arc<super::requests::Requests>,
    search: Arc<TitleSearch>,
    background: Background,
) -> Arc<dyn GrabEvents> {
    let redownload = Redownload::new(
        requests.store().db(),
        requests.store().clone(),
        search,
        background,
    );
    Arc::new(super::poll::Fanout(vec![
        requests as Arc<dyn GrabEvents>,
        Arc::new(redownload),
    ]))
}

#[async_trait::async_trait]
impl GrabEvents for Redownload {
    async fn imported(&self, _grab_id: &str) {}

    async fn failed(&self, grab_id: &str, _reason: &str, research: bool, transient: bool) {
        if research && !transient {
            self.spawn(grab_id);
        }
    }

    async fn removed(&self, grab_id: &str, how: Removed) {
        if how == Removed::BlockAndSearch {
            self.spawn(grab_id);
        }
    }
}
