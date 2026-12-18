//! `GET /api/v1/admin/blocklist`, `DELETE /api/v1/admin/blocklist/{id}` and
//! `POST /api/v1/admin/blocklist/delete`.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{no_content, Handler};
use moss_acquisition::blocklist::BlockEntry;
use moss_platform::api::{self, Expected, Failure, Got, Invalid};
use moss_platform::timestamp::Timestamp;

#[derive(Serialize)]
struct EntryView<'a> {
    id: &'a str,
    release_title: &'a str,
    info_hash: Option<&'a str>,
    protocol: &'a str,
    indexer_id: Option<&'a str>,
    info_url: Option<&'a str>,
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
        info_url: e.info_url.as_deref(),
        grab_id: e.grab_id.as_deref(),
        reason: &e.reason,
        created_at: e.created_at,
    }
}

pub(super) async fn list_blocklist(State(h): State<Arc<Handler>>) -> Result<Response, Failure> {
    let entries = h.blocklist.list().await.map_err(Failure::internal)?;
    let items: Vec<EntryView> = entries.iter().map(view).collect();
    Ok(api::write_json(StatusCode::OK, &json!({ "items": items })))
}

pub(super) async fn delete_blocked(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    if !h.blocklist.remove(&id).await.map_err(Failure::internal)? {
        return Err(api::not_found("blocklist entry", &id, "blocklist entry not found").into());
    }
    Ok(no_content())
}

/// The most entries one bulk delete may name.
const MAX_DELETE: usize = 500;

/// `POST /api/v1/admin/blocklist/delete`: removes the listed entries; an id
/// with no entry is skipped.
pub(super) async fn delete_blocked_many(
    State(h): State<Arc<Handler>>,
    request: Request,
) -> Result<Response, Failure> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Body {
        #[serde(default)]
        ids: Vec<String>,
    }
    let body: Body = api::decode_json(request).await?;
    let refuse = |got: Got| -> Failure {
        Invalid::new("ids", Expected::List, got)
            .range(1, MAX_DELETE)
            .error(
                moss_acquisition::codes::INVALID_REQUEST,
                format!("ids must hold 1 to {MAX_DELETE} blocklist entry ids"),
            )
            .into()
    };
    if body.ids.len() > MAX_DELETE {
        return Err(refuse(Got::TooLong));
    }
    let mut ids: Vec<String> = Vec::with_capacity(body.ids.len());
    for id in body.ids {
        let id = id.trim().to_string();
        if !id.is_empty() && !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return Err(refuse(Got::Missing));
    }
    let deleted = h
        .blocklist
        .remove_many(&ids)
        .await
        .map_err(Failure::internal)?;
    Ok(api::write_json(
        StatusCode::OK,
        &json!({ "deleted": deleted }),
    ))
}
