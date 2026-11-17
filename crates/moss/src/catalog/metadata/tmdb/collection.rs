//! A collection's overview. Port of
//! `internal/catalog/metadata/tmdb/collection.go`.

use std::collections::BTreeMap;

use crate::catalog::metadata::{Error, Result};

use super::Client;

#[derive(Debug, Default, serde::Deserialize)]
struct CollectionDetails {
    #[serde(default)]
    overview: String,
}

impl Client {
    /// The overview of TMDB collection `id`. Every movie of a film series names
    /// the same collection, so the answer is kept for the life of the client.
    /// Callers treat an error as "no overview".
    pub(crate) async fn collection_overview(&self, id: i64) -> Result<String> {
        if let Ok(guard) = self.overviews.lock() {
            if let Some(overview) = guard.get(&id) {
                return Ok(overview.clone());
            }
        }
        let mut values = BTreeMap::new();
        values.insert("language".to_string(), self.language().to_string());
        let body = self.get(&format!("/collection/{id}"), values).await?;
        let parsed: CollectionDetails = serde_json::from_slice(&body)
            .map_err(|e| Error::Message(format!("tmdb: decode collection {id}: {e}")))?;
        if let Ok(mut guard) = self.overviews.lock() {
            guard.insert(id, parsed.overview.clone());
        }
        Ok(parsed.overview)
    }
}
