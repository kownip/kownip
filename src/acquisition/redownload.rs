//! Searches again for a grab that no request holds, after its download
//! failed or an administrator removed and blocklisted it (Sonarr's
//! "redownload failed" and "remove and blocklist"). A grab a request holds is
//! searched for by the request (`Requests`).

use std::sync::Arc;

use super::grab::GrabStore;
use super::poll::GrabEvents;
use super::requests::RequestStore;
use super::titles::{TitleKind, TitleSearch};
use crate::catalog::history::{self, TitleRef};
use crate::platform::db::Db;

/// Searches again for grabs without a request.
#[derive(Clone)]
pub struct Redownload {
    db: Db,
    requests: RequestStore,
    search: Arc<TitleSearch>,
}

impl Redownload {
    /// A listener that searches with `search`; `requests` tells which grabs
    /// a request holds.
    pub fn new(db: Db, requests: RequestStore, search: Arc<TitleSearch>) -> Redownload {
        Redownload {
            db,
            requests,
            search,
        }
    }

    /// Searches for the items of grab `grab_id` now. Does nothing when a
    /// request holds the grab. Errors are logged.
    pub async fn research(&self, grab_id: &str) {
        if !matches!(self.requests.holds_grab(grab_id).await, Ok(false)) {
            return;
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
            (_, Some(episode)) => self.search.search_episode(episode).await.map(|_| ()),
            ("movie", None) => self
                .search
                .search_title(TitleKind::Movie, &r.id, &|_| {})
                .await
                .map(|_| ()),
            _ => {
                tracing::info!(grab = %grab_id, series = %r.id, "redownload: a season grab is not searched again");
                return;
            }
        };
        if let Err(e) = done {
            tracing::warn!(grab = %grab_id, error = %e, "redownload: the search failed");
        }
    }

    /// Runs [`research`](Self::research) in the background.
    fn spawn(&self, grab_id: &str) {
        let this = self.clone();
        let grab_id = grab_id.to_string();
        tokio::spawn(async move { this.research(&grab_id).await });
    }
}

/// The listeners for grab events: the requests first, then the search for
/// grabs no request holds.
pub fn events(
    requests: Arc<super::requests::Requests>,
    search: Arc<TitleSearch>,
) -> Arc<dyn GrabEvents> {
    let redownload = Redownload::new(requests.store().db(), requests.store().clone(), search);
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

    async fn removed(&self, grab_id: &str, blocked: bool) {
        if blocked {
            self.spawn(grab_id);
        }
    }
}
