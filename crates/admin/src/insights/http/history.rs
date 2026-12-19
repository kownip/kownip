//! `GET /api/v1/admin/insights/history`: the sessions of the range, newest
//! first.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::response::Response;
use base64::Engine;
use serde::Serialize;

use moss_platform::api::{self, Expected, Failure, Got, Invalid, Query};
use moss_platform::timestamp::Timestamp;
use moss_playback::history::logic::{MODE_DIRECT, MODE_REMUX, MODE_TRANSCODE};

use super::super::compute::{self, HistoryCursor, HistoryFilter, TitleKey};
use super::{
    int_param, internal, load, name_of, ok, titles_of, Handler, RangeJson, TitleRefJson, Q_MAX,
};

/// The sessions a page holds when `limit` is absent.
pub const DEFAULT_LIMIT: usize = 50;
/// The most sessions a page holds.
pub const MAX_LIMIT: usize = 200;

#[derive(Serialize)]
struct HistoryJson {
    range: RangeJson,
    items: Vec<SessionJson>,
    next_cursor: Option<String>,
    total: usize,
}

#[derive(Serialize)]
struct EpisodeJson {
    id: String,
    season: i64,
    number: i64,
    title: String,
}

#[derive(Serialize)]
struct SessionJson {
    session_id: String,
    user_id: String,
    user_name: String,
    title: Option<TitleRefJson>,
    episode: Option<EpisodeJson>,
    client_name: String,
    mode: String,
    play_method: &'static str,
    transcode_reason: String,
    end_reason: String,
    client_version: String,
    started_at: Timestamp,
    last_seen_at: Timestamp,
    ended_at: Option<Timestamp>,
    watch_ms: i64,
    completed: bool,
    bytes: i64,
}

/// The cursor after a session: its start and id.
pub fn encode_cursor((at, id): &HistoryCursor) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(format!("{}:{id}", at.0))
}

/// Reads a cursor [`encode_cursor`] made.
pub fn decode_cursor(raw: &str) -> Result<HistoryCursor, Failure> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(raw)
        .map_err(|_| api::invalid_cursor())?;
    let text = String::from_utf8(bytes).map_err(|_| api::invalid_cursor())?;
    let (at, id) = text.split_once(':').ok_or_else(api::invalid_cursor)?;
    let at: i64 = at.parse().map_err(|_| api::invalid_cursor())?;
    Ok((Timestamp(at), id.to_string()))
}

fn invalid_kind(field: &'static str, got: Got, allowed: &[&'static str]) -> Failure {
    Invalid::new(field, Expected::OneOf, got)
        .allowed(allowed.iter().copied())
        .error(
            api::codes::INVALID_KIND,
            format!("{field} is not one of {}", allowed.join(", ")),
        )
        .into()
}

/// The history list's own filters.
fn parse_filter(query: &Query) -> Result<HistoryFilter, Failure> {
    let value = |name: &str| query.get(name).filter(|v| !v.trim().is_empty());
    let title = match (value("title_kind"), value("title_id")) {
        (None, None) => None,
        (Some(kind), Some(id)) => {
            let kind = match kind.trim() {
                "movie" => "movie",
                "series" => "series",
                _ => {
                    return Err(invalid_kind(
                        "title_kind",
                        Got::Unknown,
                        &["movie", "series"],
                    ))
                }
            };
            Some(TitleKey {
                kind,
                id: id.trim().to_string(),
            })
        }
        (None, Some(_)) => {
            return Err(invalid_kind(
                "title_kind",
                Got::Missing,
                &["movie", "series"],
            ))
        }
        (Some(_), None) => {
            return Err(Invalid::new("title_id", Expected::String, Got::Missing)
                .error(api::codes::INVALID_QUERY, "title_kind needs title_id")
                .into())
        }
    };
    let mode = match value("mode").map(str::trim) {
        None => None,
        Some(mode @ (MODE_DIRECT | MODE_REMUX | MODE_TRANSCODE)) => Some(mode.to_string()),
        Some(_) => {
            return Err(invalid_kind(
                "mode",
                Got::Unknown,
                &["direct", "remux", "transcode"],
            ))
        }
    };
    let method = match value("play_method").map(str::trim) {
        None => None,
        Some(
            m @ (compute::METHOD_DIRECT_PLAY
            | compute::METHOD_DIRECT_STREAM
            | compute::METHOD_TRANSCODE),
        ) => Some(m.to_string()),
        Some(_) => {
            return Err(invalid_kind(
                "play_method",
                Got::Unknown,
                &["direct_play", "direct_stream", "transcode"],
            ))
        }
    };
    let client = match value("client_name") {
        Some(name) if name.chars().count() > Q_MAX => {
            return Err(Invalid::new("client_name", Expected::String, Got::TooLong)
                .max(Q_MAX)
                .error(
                    api::codes::INVALID_QUERY,
                    "client_name is longer than 200 characters",
                )
                .into())
        }
        other => other.map(str::to_string),
    };
    let failed_start = match value("failed_start").map(str::trim) {
        None => None,
        Some("true" | "1") => Some(true),
        Some("false" | "0") => Some(false),
        Some(_) => {
            return Err(Invalid::new("failed_start", Expected::OneOf, Got::Unknown)
                .allowed(["true", "false"])
                .error(
                    api::codes::INVALID_QUERY,
                    "failed_start must be true or false",
                )
                .into())
        }
    };
    Ok(HistoryFilter {
        title,
        client,
        mode,
        method,
        failed_start,
    })
}

pub(super) async fn list(
    State(h): State<Arc<Handler>>,
    request: Request,
) -> Result<Response, Failure> {
    let (loaded, query) = load(&h, request, None).await?;
    let filter = parse_filter(&query)?;
    let limit = int_param(&query, "limit", DEFAULT_LIMIT, 1, MAX_LIMIT)?;
    let after = match query.get("cursor").filter(|v| !v.is_empty()) {
        Some(raw) => Some(decode_cursor(raw)?),
        None => None,
    };
    let skip = moss_catalog::browse::parse_offset(&query, after.is_some())?;
    let sessions = compute::sessions(&loaded.rows, &loaded.filter);
    let compute::HistoryPage {
        rows: page,
        more,
        total,
    } = compute::history_page(
        &sessions,
        &filter,
        after.as_ref(),
        usize::try_from(skip).unwrap_or(usize::MAX),
        limit,
    );

    let keys: Vec<TitleKey> = page
        .iter()
        .filter_map(|row| compute::row_title(row))
        .collect();
    let titles = titles_of(&h.store, keys).await?;
    let episode_ids: Vec<String> = page
        .iter()
        .filter(|row| row.owner_kind != "movie")
        .map(|row| row.owner_id.clone())
        .collect();
    let episodes = h.store.episodes(&episode_ids).await.map_err(internal)?;
    let names = h.store.user_names().await.map_err(internal)?;

    let items = page
        .iter()
        .map(|row| SessionJson {
            session_id: row.session_id.clone(),
            user_id: row.user_id.clone(),
            user_name: name_of(&names, &row.user_id),
            title: compute::row_title(row)
                .and_then(|key| titles.get(&key))
                .map(TitleRefJson::from),
            episode: (row.owner_kind != "movie")
                .then(|| episodes.get(&row.owner_id))
                .flatten()
                .map(|e| EpisodeJson {
                    id: row.owner_id.clone(),
                    season: e.season,
                    number: e.number,
                    title: e.title.clone(),
                }),
            client_name: row.client_name.clone(),
            mode: row.mode.clone(),
            play_method: compute::method(row),
            transcode_reason: row.transcode_reason.clone(),
            end_reason: row.end_reason.clone(),
            client_version: row.client_version.clone(),
            started_at: row.started_at,
            last_seen_at: row.last_seen_at,
            ended_at: row.ended_at,
            watch_ms: row.watch_ms,
            completed: row.completed,
            bytes: row.bytes,
        })
        .collect();
    let next_cursor = match (more, page.last()) {
        (true, Some(last)) => Some(encode_cursor(&compute::history_key(last))),
        _ => None,
    };
    ok(&HistoryJson {
        range: loaded.json,
        items,
        next_cursor,
        total,
    })
}
