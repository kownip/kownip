//! The download queue and history:
//!
//! - `GET /api/v1/admin/download-queue`: the open grabs, each with what its client
//!   says about it now (one call per client).
//! - `GET /api/v1/admin/grabs?state=..&limit=..&cursor=..`: grabs, newest
//!   first, a page at a time (the history is the finished states).
//! - `DELETE /api/v1/admin/grabs/{id}?blocklist=..&delete_data=..`: remove
//!   an open grab from its client.

use std::collections::HashMap;

use axum::extract::Request;
use axum::response::Response;
use base64::Engine as _;
use http::StatusCode;
use serde::Serialize;
use serde_json::json;

use super::grabs::{grab_view, GrabView};
use super::{client_problem, id_param, no_content, Handler};
use crate::acquisition::grab::{state, GrabRecord};
use crate::download::{self, DownloadItem, ItemStatus};
use crate::platform::api::{self, ErrorCode, Expected, Failure, Got, Invalid, Query};
use crate::timestamp::Timestamp;

/// Grabs per history page when no limit is given.
const DEFAULT_LIMIT: i64 = 50;
/// The largest history page.
const MAX_LIMIT: i64 = 500;

/// What the client says about a grab now.
#[derive(Serialize)]
struct Live<'a> {
    status: ItemStatus,
    total_bytes: Option<u64>,
    remaining_bytes: Option<u64>,
    eta_seconds: Option<u64>,
    message: Option<&'a str>,
    seeding: bool,
}

/// One open grab with its client's view of it.
#[derive(Serialize)]
struct QueueEntry<'a> {
    #[serde(flatten)]
    grab: GrabView<'a>,
    /// `None` when the client could not be asked or does not list it.
    live: Option<Live<'a>>,
    /// Why the client could not be asked.
    client_error: Option<String>,
}

fn live(i: &DownloadItem) -> Live<'_> {
    Live {
        status: i.status,
        total_bytes: i.total_bytes,
        remaining_bytes: i.remaining_bytes,
        eta_seconds: i.eta.map(|d| d.as_secs()),
        message: i.message.as_deref(),
        seeding: i.seeding,
    }
}

fn limit_error(got: Got) -> Failure {
    Invalid::new("limit", Expected::Integer, got)
        .range(1, MAX_LIMIT)
        .error(
            ErrorCode::InvalidLimit,
            format!("limit must be between 1 and {MAX_LIMIT}"),
        )
        .into()
}

/// The cursor after `g`: its `created_at` and id.
fn cursor_of(g: &GrabRecord) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(format!("{}:{}", g.created_at.0, g.id))
}

fn parse_cursor(raw: &str) -> Result<(Timestamp, String), Failure> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(raw)
        .map_err(|_| api::invalid_cursor())?;
    let text = String::from_utf8(bytes).map_err(|_| api::invalid_cursor())?;
    let (at, id) = text.split_once(':').ok_or_else(api::invalid_cursor)?;
    let at: i64 = at.parse().map_err(|_| api::invalid_cursor())?;
    Ok((Timestamp(at), id.to_string()))
}

/// A truthy flag: `true` or `1`.
fn flag(query: &Query, name: &str) -> bool {
    matches!(query.get(name), Some("true" | "1"))
}

impl Handler {
    pub(super) async fn list_grabs(&self, request: Request) -> Result<Response, Failure> {
        let query = Query::parse(request.uri().query().unwrap_or_default())?;
        let mut states: Vec<&str> = Vec::new();
        for raw in query.all("state") {
            for s in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let Some(known) = state::ALL.iter().find(|k| **k == s) else {
                    return Err(Invalid::new("state", Expected::OneOf, Got::Unknown)
                        .allowed(state::ALL)
                        .error(
                            ErrorCode::InvalidState,
                            format!("state must be one of {}", state::ALL.join(", ")),
                        )
                        .into());
                };
                if !states.contains(known) {
                    states.push(known);
                }
            }
        }
        let limit = match query.get("limit").filter(|l| !l.is_empty()) {
            None => DEFAULT_LIMIT,
            Some(raw) => {
                let n: i64 = raw.parse().map_err(|_| limit_error(Got::NotANumber))?;
                if !(1..=MAX_LIMIT).contains(&n) {
                    return Err(limit_error(Got::OutOfRange));
                }
                n
            }
        };
        let after = match query.get("cursor").filter(|c| !c.is_empty()) {
            Some(raw) => Some(parse_cursor(raw)?),
            None => None,
        };
        let mut page = self
            .grab_store
            .page(
                &states,
                after.as_ref().map(|(at, id)| (*at, id.as_str())),
                limit + 1,
            )
            .await
            .map_err(Failure::internal)?;
        let next_cursor = if page.len() as i64 > limit {
            page.truncate(limit as usize);
            page.last().map(cursor_of)
        } else {
            None
        };
        let items: Vec<GrabView> = page.iter().map(grab_view).collect();
        Ok(api::write_json(
            StatusCode::OK,
            &json!({ "items": items, "next_cursor": next_cursor }),
        ))
    }

    pub(super) async fn queue(&self, _request: Request) -> Result<Response, Failure> {
        let open = self.grab_store.open().await.map_err(Failure::internal)?;
        // Ask each client once.
        let mut answers: HashMap<String, Result<Vec<DownloadItem>, String>> = HashMap::new();
        for client_id in open.iter().filter_map(|g| g.client_id.as_deref()) {
            if answers.contains_key(client_id) {
                continue;
            }
            let answer = match self.store.get_client(client_id).await {
                Ok(stored) => {
                    let adapter = download::build(
                        stored.settings.client_kind(),
                        stored.settings.connection(&stored.secret),
                        self.client_http.clone(),
                    );
                    adapter
                        .items()
                        .await
                        .map_err(|e| client_problem(&e).message)
                }
                Err(super::store::Error::NotFound) => Err("the download client was deleted".into()),
                Err(e) => return Err(Failure::internal(e)),
            };
            answers.insert(client_id.to_string(), answer);
        }
        // Newest first, as the history.
        let entries: Vec<QueueEntry> = open
            .iter()
            .rev()
            .map(|g| {
                let answer = g.client_id.as_deref().and_then(|c| answers.get(c));
                let (live, client_error) = match answer {
                    Some(Ok(items)) => (
                        items
                            .iter()
                            .find(|i| i.id.eq_ignore_ascii_case(&g.client_item_id))
                            .map(live),
                        None,
                    ),
                    Some(Err(e)) => (None, Some(e.clone())),
                    None => (None, Some("the grab has no download client".into())),
                };
                QueueEntry {
                    grab: grab_view(g),
                    live,
                    client_error,
                }
            })
            .collect();
        Ok(api::write_json(
            StatusCode::OK,
            &json!({ "items": entries }),
        ))
    }

    pub(super) async fn delete_grab(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let query = Query::parse(request.uri().query().unwrap_or_default())?;
        let block = flag(&query, "blocklist");
        let delete_data = flag(&query, "delete_data");
        let grab = self
            .grab_store
            .get(&id)
            .await
            .map_err(Failure::internal)?
            .ok_or_else(|| Failure::from(api::not_found("grab", &id, "grab not found")))?;
        if !state::OPEN.contains(&grab.state.as_str()) {
            return Err(api::conflict(
                ErrorCode::GrabClosed,
                "the download is over; only an open download can be removed",
            )
            .with_details(json!({ "state": grab.state }))
            .into());
        }
        // A client that is gone has nothing left to remove.
        if let Some(client_id) = grab.client_id.as_deref() {
            match self.store.get_client(client_id).await {
                Ok(stored) => {
                    let adapter = download::build(
                        stored.settings.client_kind(),
                        stored.settings.connection(&stored.secret),
                        self.client_http.clone(),
                    );
                    adapter
                        .remove(&grab.client_item_id, delete_data)
                        .await
                        .map_err(|e| {
                            let problem = client_problem(&e);
                            Failure::from(
                                api::Error::new(ErrorCode::DownloadClientError, problem.message)
                                    .with_details(json!({ "reason": problem.code })),
                            )
                        })?;
                }
                Err(super::store::Error::NotFound) => {}
                Err(e) => return Err(Failure::internal(e)),
            }
        }
        let now = Timestamp::now();
        if block {
            self.blocklist
                .add(
                    &grab.release_title,
                    grab.info_hash.as_deref(),
                    grab.protocol,
                    grab.indexer_id.as_deref(),
                    Some(&grab.id),
                    "removed by an administrator",
                    now,
                )
                .await
                .map_err(Failure::internal)?;
        }
        self.grab_store
            .set_state(
                &grab.id,
                state::REMOVED,
                Some("removed by an administrator"),
                now,
            )
            .await
            .map_err(Failure::internal)?;
        if block {
            crate::catalog::history::download_failed(
                self.grab_store.db(),
                &grab,
                "removed by an administrator",
                true,
            )
            .await;
        }
        if let Some(events) = &self.events {
            events.removed(&grab.id, block).await;
        }
        Ok(no_content())
    }
}
