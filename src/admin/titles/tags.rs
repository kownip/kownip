//! `GET /api/v1/admin/tags`: every tag in use on a title, an indexer or a
//! download client, with a count for each, sorted by name.

use std::collections::BTreeMap;

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;
use serde_json::json;

use super::Handler;
use crate::platform::api::{self, Failure};

/// One tag and where it is used.
#[derive(Debug, Default, Serialize, PartialEq, Eq)]
struct TagUse {
    name: String,
    /// Films and series with the tag.
    titles: u64,
    indexers: u64,
    download_clients: u64,
}

impl Handler {
    pub(super) async fn list_tags(&self, _request: Request) -> Result<Response, Failure> {
        let mut uses: BTreeMap<String, TagUse> = BTreeMap::new();
        fn entry<'a>(uses: &'a mut BTreeMap<String, TagUse>, tag: &str) -> &'a mut TagUse {
            uses.entry(tag.to_string()).or_insert_with(|| TagUse {
                name: tag.to_string(),
                ..TagUse::default()
            })
        }
        let rows = self
            .store
            .db()
            .query("SELECT tag, COUNT(*) AS n FROM title_tags GROUP BY tag")
            .fetch_all(self.store.db())
            .await
            .map_err(Failure::internal)?;
        for row in &rows {
            let tag: String = row.get("tag").map_err(Failure::internal)?;
            let n: i64 = row.get("n").map_err(Failure::internal)?;
            entry(&mut uses, &tag).titles = u64::try_from(n).unwrap_or_default();
        }
        for indexer in self
            .defaults
            .list_indexers()
            .await
            .map_err(Failure::internal)?
        {
            for tag in &indexer.row.settings.tags {
                entry(&mut uses, tag).indexers += 1;
            }
        }
        for client in self
            .defaults
            .list_clients()
            .await
            .map_err(Failure::internal)?
        {
            for tag in &client.settings.tags {
                entry(&mut uses, tag).download_clients += 1;
            }
        }
        let items: Vec<TagUse> = uses.into_values().collect();
        Ok(api::write_json(StatusCode::OK, &json!({ "items": items })))
    }
}
