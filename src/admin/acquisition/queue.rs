//! The download queue and history:
//!
//! - `GET /api/v1/admin/download-queue`: the open grabs and those whose import
//!   failed, each with what its client
//!   says about it now (one call per client).
//! - `GET /api/v1/admin/grabs?state=..&limit=..&cursor=..`: grabs, newest
//!   first, a page at a time (the history is the finished states).
//! - `GET /api/v1/admin/grabs/{id}`: one grab, in any state.
//! - `DELETE /api/v1/admin/grabs/{id}?blocklist=..&delete_data=..`: remove
//!   an open grab from its client.
//! - `POST /api/v1/admin/grabs/{id}/pause`, `.../resume`: pause or resume
//!   an open grab in its client.
//! - `POST /api/v1/admin/grabs/{id}/import`: retry the import of a grab
//!   whose import failed.

use axum::extract::Request;
use axum::response::Response;
use base64::Engine as _;
use http::StatusCode;
use serde::Serialize;
use serde_json::json;

use super::grabs::{grab_view, GrabView};
use super::{client_problem, id_param, no_content, Handler};
use crate::acquisition::activity::{Activity, Live};
use crate::acquisition::grab::{state, GrabRecord};
use crate::download::{self, ClientKind};
use crate::platform::api::{self, ErrorCode, Expected, Failure, Got, Invalid, Query};
use crate::timestamp::Timestamp;

/// Grabs per history page when no limit is given.
const DEFAULT_LIMIT: i64 = 50;
/// The largest history page.
const MAX_LIMIT: i64 = 500;

/// One open grab (or one whose import failed) with its client's view of it.
#[derive(Serialize)]
struct QueueEntry<'a> {
    #[serde(flatten)]
    grab: GrabView<'a>,
    /// `None` when the client could not be asked or does not list it.
    live: Option<Live<'a>>,
    /// Why the client could not be asked.
    client_error: Option<String>,
    /// Whether the grab can be paused and resumed.
    can_pause: bool,
}

/// Pause or resume.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Switch {
    Pause,
    Resume,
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
        let request_id = query
            .get("request")
            .map(str::trim)
            .filter(|r| !r.is_empty());
        let mut page = self
            .grab_store
            .page(
                &states,
                request_id,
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
        let open = self.grab_store.active().await.map_err(Failure::internal)?;
        let activity = Activity::ask(&self.store, &self.client_http, &open)
            .await
            .map_err(Failure::internal)?;
        // Newest first, as the history.
        let entries: Vec<QueueEntry> = open
            .iter()
            .rev()
            .map(|g| {
                let look = activity.look(g);
                QueueEntry {
                    grab: grab_view(g),
                    live: look.live,
                    client_error: look.client_error,
                    // Only an open download can be paused (`switch_grab`).
                    can_pause: look.can_pause && state::OPEN.contains(&g.state.as_str()),
                }
            })
            .collect();
        Ok(api::write_json(
            StatusCode::OK,
            &json!({ "items": entries }),
        ))
    }

    pub(super) async fn pause_grab(&self, request: Request) -> Result<Response, Failure> {
        self.switch_grab(request, Switch::Pause).await
    }

    /// Sets a grab whose import failed back to `completed`; the poller
    /// imports it on its next pass.
    pub(super) async fn retry_grab_import(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let grab = self
            .grab_store
            .get(&id)
            .await
            .map_err(Failure::internal)?
            .ok_or_else(|| Failure::from(api::not_found("grab", &id, "grab not found")))?;
        if grab.state != state::IMPORT_FAILED {
            return Err(api::conflict(
                ErrorCode::GrabClosed,
                "only a download whose import failed can be retried",
            )
            .with_details(json!({ "state": grab.state }))
            .into());
        }
        self.grab_store
            .set_state(&grab.id, state::COMPLETED, None, Timestamp::now())
            .await
            .map_err(Failure::internal)?;
        let grab = self
            .grab_store
            .get(&id)
            .await
            .map_err(Failure::internal)?
            .ok_or_else(|| Failure::from(api::not_found("grab", &id, "grab not found")))?;
        Ok(api::write_json(StatusCode::ACCEPTED, &grab_view(&grab)))
    }

    pub(super) async fn resume_grab(&self, request: Request) -> Result<Response, Failure> {
        self.switch_grab(request, Switch::Resume).await
    }

    /// Pauses or resumes an open grab in its client. The poller sees the
    /// new client state on its next pass.
    async fn switch_grab(&self, request: Request, switch: Switch) -> Result<Response, Failure> {
        let id = id_param(&request);
        let grab = self
            .grab_store
            .get(&id)
            .await
            .map_err(Failure::internal)?
            .ok_or_else(|| Failure::from(api::not_found("grab", &id, "grab not found")))?;
        let verb = match switch {
            Switch::Pause => "paused",
            Switch::Resume => "resumed",
        };
        if !state::OPEN.contains(&grab.state.as_str()) {
            return Err(api::conflict(
                ErrorCode::GrabClosed,
                format!("the download is over; only an open download can be {verb}"),
            )
            .with_details(json!({ "state": grab.state }))
            .into());
        }
        let unsupported = |reason: &str| -> Failure {
            api::conflict(
                ErrorCode::PauseUnsupported,
                format!("the download cannot be {verb}: {reason}"),
            )
            .into()
        };
        let stored = match grab.client_id.as_deref() {
            None => return Err(unsupported("the download client was deleted")),
            Some(client_id) => match self.store.get_client(client_id).await {
                Ok(stored) => stored,
                Err(super::store::Error::NotFound) => {
                    return Err(unsupported("the download client was deleted"))
                }
                Err(e) => return Err(Failure::internal(e)),
            },
        };
        let kind: ClientKind = stored.settings.client_kind();
        if !kind.can_pause() {
            return Err(unsupported(&format!(
                "a {} client cannot pause",
                kind.key()
            )));
        }
        let adapter = download::build(
            kind,
            stored.settings.connection(&stored.secret),
            self.client_http.clone(),
        );
        let done = match switch {
            Switch::Pause => adapter.pause(&grab.client_item_id).await,
            Switch::Resume => adapter.resume(&grab.client_item_id).await,
        };
        done.map_err(|e| match e {
            download::Error::Unsupported(what) => unsupported(&format!("{what} is not supported")),
            e => {
                let problem = client_problem(&e);
                Failure::from(
                    api::Error::new(ErrorCode::DownloadClientError, problem.message)
                        .with_details(json!({ "reason": problem.code })),
                )
            }
        })?;
        Ok(no_content())
    }

    /// One grab, in any state (a link to a download names it by its id).
    pub(super) async fn get_grab(&self, request: Request) -> Result<Response, Failure> {
        let id = id_param(&request);
        let grab = self
            .grab_store
            .get(&id)
            .await
            .map_err(Failure::internal)?
            .ok_or_else(|| Failure::from(api::not_found("grab", &id, "grab not found")))?;
        Ok(api::write_json(StatusCode::OK, &grab_view(&grab)))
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
        if !state::ACTIVE.contains(&grab.state.as_str()) {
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
