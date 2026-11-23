//! `GET /api/v1/admin/blocklist` and `DELETE /api/v1/admin/blocklist/{id}`.

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;
use serde_json::json;

use super::{id_param, no_content, Handler};
use crate::acquisition::blocklist::BlockEntry;
use crate::platform::api::{self, Failure};
use crate::timestamp::Timestamp;

#[derive(Serialize)]
struct EntryView<'a> {
    id: &'a str,
    release_title: &'a str,
    info_hash: Option<&'a str>,
    protocol: &'a str,
    indexer_id: Option<&'a str>,
    grab_id: Option<&'a str>,
    reason: &'a str,
    created_at: Timestamp,
}

fn view(e: &BlockEntry) -> EntryView<'_> {
    EntryView {
        id: &e.id,
        release_title: &e.release_title,
        info_hash: e.info_hash.as_deref(),
        protocol: &e.protocol,
        indexer_id: e.indexer_id.as_deref(),
        grab_id: e.grab_id.as_deref(),
        reason: &e.reason,
        created_at: e.created_at,
    }
}

impl Handler {
    pub(super) async fn list_blocklist(&self, _request: Request) -> Result<Response, Failure> {
        let entries = self.blocklist.list().await.map_err(Failure::internal)?;
        let items: Vec<EntryView> = entries.iter().map(view).collect();
        Ok(api::write_json(StatusCode::OK, &json!({ "items": items })))
    }

    pub(super) async fn delete_blocked(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        if !self
            .blocklist
            .remove(&id)
            .await
            .map_err(Failure::internal)?
        {
            return Err(api::not_found("blocklist entry", &id, "blocklist entry not found").into());
        }
        Ok(no_content())
    }
}
