//! The held releases: found, and waiting before an automatic download. The
//! download queue lists them (`held` in `queue.rs`).
//!
//! - `POST /api/v1/admin/held-releases/{id}/grab`: download the best one now.
//! - `DELETE /api/v1/admin/held-releases/{id}?blocklist=..`: let it go.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

use super::grabs::{grab_failure, grab_view};
use super::{no_content, Handler};
use moss_acquisition::holds::{Hold, HoldError, HoldReason, Holds};
use moss_acquisition::search::MatchedFormat;
use moss_download::indexer::page_url;
use moss_platform::api::{self, Expected, Failure, Got, Invalid, Query};
use moss_platform::timestamp::Timestamp;

/// A hold as the queue shows it: its best release, and what it waits for. The
/// release's links are left out (they may carry an indexer's key).
#[derive(Serialize)]
pub(super) struct HeldView<'a> {
    id: &'a str,
    target: &'a serde_json::Value,
    release_title: &'a str,
    protocol: &'a str,
    indexer_id: &'a str,
    indexer_name: &'a str,
    size: Option<u64>,
    quality: &'a str,
    quality_name: Option<&'static str>,
    custom_formats: &'a [MatchedFormat],
    languages: &'a [String],
    info_url: Option<String>,
    /// How many releases wait; the best one is shown.
    releases: usize,
    due_at: Timestamp,
    reason: HoldReason,
    message: Option<&'a str>,
    request_id: Option<&'a str>,
    by_hand: bool,
    created_at: Timestamp,
    updated_at: Timestamp,
}

/// `None` for a hold without a release.
pub(super) fn view(hold: &Hold) -> Option<HeldView<'_>> {
    let best = hold.releases.first()?;
    Some(HeldView {
        id: &hold.id,
        target: &hold.target,
        release_title: &best.release.title,
        protocol: &best.protocol,
        indexer_id: &best.indexer_id,
        indexer_name: &best.indexer_name,
        size: best.release.size,
        quality: &best.quality,
        quality_name: moss_release::Quality::name_of_key(&best.quality),
        custom_formats: &best.custom_formats,
        languages: &best.languages,
        info_url: best.release.info_url.as_deref().and_then(page_url),
        releases: hold.releases.len(),
        due_at: hold.due_at,
        reason: hold.reason,
        message: hold.message.as_deref(),
        request_id: hold.request_id.as_deref(),
        by_hand: hold.by_hand,
        created_at: hold.created_at,
        updated_at: hold.updated_at,
    })
}

fn failure(id: &str, e: HoldError) -> Failure {
    match e {
        HoldError::NotFound => api::not_found("held_release", id, "no such waiting release").into(),
        HoldError::Gone => api::conflict(
            crate::codes::HELD_RELEASE_GONE,
            "the waiting release can no longer be downloaded",
        )
        .into(),
        HoldError::Grab(e, protocol) => grab_failure(e, protocol),
        e @ HoldError::Store(_) => Failure::internal(e),
    }
}

/// The holds; without requests (acquisition is off) there are none.
fn holds<'a>(h: &'a Handler, id: &str) -> Result<&'a Holds, Failure> {
    h.holds
        .as_ref()
        .ok_or_else(|| failure(id, HoldError::NotFound))
}

pub(super) async fn grab_held(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    let grab = holds(&h, &id)?
        .grab_now(&id)
        .await
        .map_err(|e| failure(&id, e))?;
    let names = h.store.client_names().await.map_err(Failure::internal)?;
    Ok(api::write_json(
        StatusCode::CREATED,
        &grab_view(&grab, &names),
    ))
}

pub(super) async fn delete_held(
    State(h): State<Arc<Handler>>,
    Path(id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let query = Query::parse(request.uri().query().unwrap_or_default())?;
    let block = match query.get("blocklist") {
        None | Some("false") => false,
        Some("true") => true,
        Some(_) => {
            return Err(Invalid::new("blocklist", Expected::OneOf, Got::Unknown)
                .allowed(["true", "false"])
                .error(
                    crate::codes::INVALID_REMOVAL,
                    "blocklist must be true or false",
                )
                .into())
        }
    };
    holds(&h, &id)?
        .remove(&id, block)
        .await
        .map_err(|e| failure(&id, e))?;
    Ok(no_content())
}
