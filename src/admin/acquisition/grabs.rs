//! `POST /api/v1/admin/grabs` (send a release to a client) and `GET
//! /api/v1/admin/grabs` (the newest grabs).

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{client_problem, Handler};
use crate::acquisition::grab::{protocol_key, GrabError, GrabRecord, GrabRequest};
use crate::acquisition::import::Target;
use crate::platform::api::{self, ErrorCode, Expected, Failure, Got, Invalid};
use crate::release::Protocol;
use crate::timestamp::Timestamp;

/// The most grabs the list shows.
const LIST_LIMIT: i64 = 200;

/// The body of a grab: a release as `searchReleases` listed it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GrabBody {
    #[serde(default)]
    indexer_id: Option<String>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    guid: String,
    #[serde(default)]
    protocol: String,
    #[serde(default)]
    download_url: Option<String>,
    #[serde(default)]
    magnet_url: Option<String>,
    #[serde(default)]
    info_hash: Option<String>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    quality: Option<String>,
    /// What the release is for, so a finished download can be imported.
    #[serde(default)]
    target: Option<serde_json::Value>,
}

/// A grab as the routes show it.
#[derive(Serialize)]
pub(super) struct GrabView<'a> {
    id: &'a str,
    client_id: Option<&'a str>,
    client_name: &'a str,
    client_item_id: &'a str,
    protocol: &'static str,
    indexer_id: Option<&'a str>,
    release_title: &'a str,
    guid: &'a str,
    info_hash: Option<&'a str>,
    size: Option<u64>,
    quality: Option<&'a str>,
    target: Option<&'a serde_json::Value>,
    state: &'a str,
    message: Option<&'a str>,
    created_at: Timestamp,
    updated_at: Timestamp,
}

pub(super) fn grab_view(g: &GrabRecord) -> GrabView<'_> {
    GrabView {
        id: &g.id,
        client_id: g.client_id.as_deref(),
        client_name: &g.client_name,
        client_item_id: &g.client_item_id,
        protocol: protocol_key(g.protocol),
        indexer_id: g.indexer_id.as_deref(),
        release_title: &g.release_title,
        guid: &g.guid,
        info_hash: g.info_hash.as_deref(),
        size: g.size,
        quality: g.quality.as_deref(),
        target: g.target.as_ref(),
        state: &g.state,
        message: g.message.as_deref(),
        created_at: g.created_at,
        updated_at: g.updated_at,
    }
}

fn invalid(field: &'static str, got: Got, message: &str) -> Failure {
    Invalid::new(field, Expected::String, got)
        .error(ErrorCode::InvalidGrab, message)
        .into()
}

fn opt(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

impl GrabBody {
    fn check(self) -> Result<GrabRequest, Failure> {
        let title = self.title.trim().to_string();
        if title.is_empty() {
            return Err(invalid("title", Got::Missing, "title is required"));
        }
        if title.chars().count() > 500 {
            return Err(invalid(
                "title",
                Got::TooLong,
                "title has at most 500 characters",
            ));
        }
        let protocol = match self.protocol.trim() {
            "usenet" => Protocol::Usenet,
            "torrent" => Protocol::Torrent,
            other => {
                let got = if other.is_empty() {
                    Got::Missing
                } else {
                    Got::Unknown
                };
                return Err(Invalid::new("protocol", Expected::OneOf, got)
                    .allowed(["usenet", "torrent"])
                    .error(ErrorCode::InvalidGrab, "protocol must be usenet or torrent")
                    .into());
            }
        };
        let download_url = opt(self.download_url);
        let magnet_url = opt(self.magnet_url);
        if download_url.is_none() && magnet_url.is_none() {
            return Err(invalid(
                "download_url",
                Got::Missing,
                "a grab needs a download_url or a magnet_url",
            ));
        }
        if let Some(url) = &download_url {
            if !(url.starts_with("http://")
                || url.starts_with("https://")
                || url.starts_with("magnet:"))
            {
                return Err(invalid(
                    "download_url",
                    Got::Malformed,
                    "download_url must be http, https or magnet",
                ));
            }
        }
        if let Some(m) = &magnet_url {
            if !m.starts_with("magnet:") || protocol != Protocol::Torrent {
                return Err(invalid(
                    "magnet_url",
                    Got::Malformed,
                    "magnet_url must be a magnet link of a torrent",
                ));
            }
        }
        let target = match self.target {
            None | Some(serde_json::Value::Null) => None,
            Some(raw) => {
                let target: Target = serde_json::from_value(raw).map_err(|e| {
                    Failure::from(
                        Invalid::new("target", Expected::Object, Got::Invalid)
                            .error(ErrorCode::InvalidGrab, format!("target is not valid: {e}")),
                    )
                })?;
                if target.library_id().trim().is_empty() {
                    return Err(invalid("target", Got::Missing, "target needs a library_id"));
                }
                Some(serde_json::to_value(&target).expect("a target is JSON"))
            }
        };
        let guid = opt(Some(self.guid))
            .or_else(|| download_url.clone())
            .or_else(|| magnet_url.clone())
            .unwrap_or_default();
        Ok(GrabRequest {
            indexer_id: opt(self.indexer_id),
            title,
            guid,
            protocol,
            download_url,
            magnet_url,
            info_hash: opt(self.info_hash).map(|h| h.to_ascii_lowercase()),
            size: self.size,
            quality: opt(self.quality),
            target,
        })
    }
}

impl Handler {
    pub(super) async fn create_grab(&self, request: Request) -> Result<Response, Failure> {
        let body: GrabBody = api::decode_json(request).await?;
        let req = body.check()?;
        match self.grabber.grab(&req).await {
            Ok(record) => Ok(api::write_json(StatusCode::CREATED, &grab_view(&record))),
            Err(GrabError::NoClient(p)) => Err(api::conflict(
                ErrorCode::NoDownloadClient,
                format!(
                    "no enabled download client takes {} releases",
                    protocol_key(p)
                ),
            )
            .with_details(json!({ "protocol": protocol_key(p) }))
            .into()),
            Err(e @ GrabError::Limited { until, .. }) => {
                Err(api::conflict(ErrorCode::IndexerLimitReached, e.to_string())
                    .with_details(json!({ "until": until }))
                    .into())
            }
            Err(e @ GrabError::PinnedClient(_)) => Err(api::conflict(
                ErrorCode::NoDownloadClient,
                e.to_string(),
            )
            .with_details(
                json!({ "protocol": protocol_key(req.protocol), "reason": "indexer_client" }),
            )
            .into()),
            Err(GrabError::BadRelease(m)) => Err(invalid("download_url", Got::Invalid, &m)),
            Err(e @ GrabError::Fetch(_)) => {
                Err(api::Error::new(ErrorCode::IndexerError, e.to_string())
                    .with_details(json!({ "reason": "fetch" }))
                    .into())
            }
            Err(GrabError::Client(e)) => {
                let problem = client_problem(&e);
                Err(
                    api::Error::new(ErrorCode::DownloadClientError, problem.message.clone())
                        .with_details(json!({ "reason": problem.code }))
                        .into(),
                )
            }
            Err(e @ GrabError::Store(_)) => Err(Failure::internal(e)),
        }
    }

    pub(super) async fn list_grabs(&self, _request: Request) -> Result<Response, Failure> {
        let grabs = self
            .grab_store
            .list(LIST_LIMIT)
            .await
            .map_err(Failure::internal)?;
        let items: Vec<GrabView> = grabs.iter().map(grab_view).collect();
        Ok(api::write_json(StatusCode::OK, &json!({ "items": items })))
    }
}
