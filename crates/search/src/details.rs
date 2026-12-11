//! What a title's provider says beyond its stored row, for
//! `GET /api/v1/metadata/{id}/details`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use moss_metadata::TitleDetails;
use moss_platform::identity;
use moss_platform::timestamp::Timestamp;

use super::online::{Online, OnlineError, ONLINE_CACHE_TTL};

/// Asks the provider of a film or series row for its details, and stores the
/// row detailed.
#[async_trait]
pub trait DetailsProvider: Send + Sync {
    /// The details of the row `id`.
    async fn fetch_title_details(&self, id: &str) -> moss_metadata::Result<TitleDetails>;
}

#[async_trait]
impl DetailsProvider for moss_metadata::Service {
    async fn fetch_title_details(&self, id: &str) -> moss_metadata::Result<TitleDetails> {
        moss_metadata::Service::fetch_title_details(self, id).await
    }
}

/// The answers to details requests, by row id. They are reused as long as the
/// answers to online searches are.
#[derive(Default)]
pub(super) struct Cache(Mutex<HashMap<String, (Arc<TitleDetails>, Timestamp)>>);

impl Cache {
    fn get(&self, id: &str, now: Timestamp) -> Option<Arc<TitleDetails>> {
        let mut entries = self.0.lock().ok()?;
        entries.retain(|_, (_, at)| now.0 - at.0 <= ONLINE_CACHE_TTL);
        entries.get(id).map(|(details, _)| Arc::clone(details))
    }

    fn put(&self, id: &str, details: &Arc<TitleDetails>, now: Timestamp) {
        if let Ok(mut entries) = self.0.lock() {
            entries.insert(id.to_string(), (Arc::clone(details), now));
        }
    }
}

impl Online {
    /// The details of the film or series row `id`, from its provider or the
    /// cache. The online search policy applies; the per-user limit is counted
    /// apart from searches, so opening titles never blocks a search.
    pub async fn details(
        &self,
        user: &identity::User,
        id: &str,
    ) -> Result<Arc<TitleDetails>, OnlineError> {
        let policy = self.policy_for(user)?;
        let provider = self.details.as_ref().ok_or(OnlineError::NoProviders)?;
        if let Some(details) = self.details_cache.get(id, (self.now)()) {
            return Ok(details);
        }
        self.take_details(user, &policy)?;
        match provider.fetch_title_details(id).await {
            Ok(details) => {
                let details = Arc::new(details);
                self.details_cache.put(id, &details, (self.now)());
                Ok(details)
            }
            Err(e) if e.is_not_configured() => Err(OnlineError::NoProviders),
            Err(e) => {
                tracing::warn!(title = id, error = %e, "search: cannot fetch a title's details");
                Err(OnlineError::AllFailed)
            }
        }
    }
}
