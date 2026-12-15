//! `GET /api/v1/admin/insights/titles/{kind}/{id}` and
//! `GET /api/v1/admin/insights/people/{user_id}`.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use serde::Serialize;

use moss_platform::api::{self, Expected, Failure, Got, Invalid};
use moss_platform::timestamp::Timestamp;

use super::super::compute::{self, Play, Sort, TitleKey};
use super::super::store::Episode;
use super::{
    internal, load, name_of, ok, pct, title_stats, titles_of, Handler, RangeJson, TitleRefJson,
    TitleStatJson, CLIENTS, TOP,
};

/// The most viewers a title lists.
pub const VIEWERS: usize = 100;
/// The most episodes a show lists.
pub const EPISODES: usize = 500;

#[derive(Serialize)]
struct PlaysPointJson {
    start: String,
    plays: i64,
    watch_ms: i64,
}

fn plays_series(loaded: &super::Loaded, plays: &[Play]) -> Vec<PlaysPointJson> {
    compute::plays_per_bucket(plays, &loaded.starts, loaded.range.from, loaded.range.to)
        .into_iter()
        .enumerate()
        .map(|(i, (plays, watch_ms))| PlaysPointJson {
            start: loaded.start(i),
            plays,
            watch_ms,
        })
        .collect()
}

#[derive(Serialize, Clone)]
struct EpisodeRefJson {
    id: String,
    season: i64,
    number: i64,
    title: String,
}

fn episode_ref(id: &str, episode: &Episode) -> EpisodeRefJson {
    EpisodeRefJson {
        id: id.to_string(),
        season: episode.season,
        number: episode.number,
        title: episode.title.clone(),
    }
}

// --- one title ---------------------------------------------------------------------

#[derive(Serialize)]
struct TitleJson {
    range: RangeJson,
    title: TitleRefJson,
    summary: TitleSummaryJson,
    series: Vec<PlaysPointJson>,
    viewers: Vec<ViewerJson>,
    episodes: Vec<EpisodeStatJson>,
}

#[derive(Serialize)]
struct TitleSummaryJson {
    plays: i64,
    watch_ms: i64,
    viewers: i64,
    completed: i64,
    completed_pct: f64,
    direct_pct: f64,
}

#[derive(Serialize)]
struct ViewerJson {
    user_id: String,
    name: String,
    plays: i64,
    watch_ms: i64,
    last_seen_at: Timestamp,
    furthest_position_ms: i64,
    duration_ms: i64,
    last_episode: Option<EpisodeRefJson>,
}

#[derive(Serialize)]
struct EpisodeStatJson {
    episode: EpisodeRefJson,
    plays: i64,
    watch_ms: i64,
    viewers: i64,
    completed: i64,
}

pub(super) async fn title(
    State(h): State<Arc<Handler>>,
    Path((kind, id)): Path<(String, String)>,
    request: Request,
) -> Result<Response, Failure> {
    let kind = match kind.as_str() {
        "movie" => "movie",
        "series" => "series",
        _ => {
            return Err(Invalid::new("kind", Expected::OneOf, Got::Unknown)
                .allowed(["movie", "series"])
                .error(api::codes::INVALID_KIND, "kind must be movie or series")
                .into())
        }
    };
    let (loaded, _) = load(&h, request, None).await?;
    let key = TitleKey {
        kind,
        id: id.clone(),
    };
    let found = titles_of(&h.store, [key.clone()]).await?;
    let Some(found) = found.get(&key) else {
        return Err(api::not_found("title", &id, "title not found").into());
    };

    let plays = compute::plays_of(&compute::plays(&loaded.rows, &loaded.filter), &key);
    let all_sessions = compute::sessions(&loaded.rows, &loaded.filter);
    let sessions = compute::sessions_of(&all_sessions, &key);
    let viewers = compute::viewers(&plays, &sessions, VIEWERS);
    let stat = compute::stats(&plays, |_| Some(()))
        .remove(&())
        .unwrap_or_default();
    let direct = plays.iter().filter(|p| p.direct).count() as i64;

    let mut episode_stats = if kind == "series" {
        compute::stats(&plays, |play| Some(play.owner_id.clone()))
    } else {
        Default::default()
    };
    let mut ids: Vec<String> = episode_stats.keys().cloned().collect();
    ids.extend(viewers.iter().filter_map(|v| v.last_episode.clone()));
    ids.sort();
    ids.dedup();
    let episodes = h.store.episodes(&ids).await.map_err(internal)?;
    let names = h.store.user_names().await.map_err(internal)?;

    let mut listed: Vec<(&String, &Episode)> = episode_stats
        .keys()
        .filter_map(|id| episodes.get(id).map(|episode| (id, episode)))
        .collect();
    listed.sort_by(|(ia, a), (ib, b)| (a.season, a.number, ia).cmp(&(b.season, b.number, ib)));
    listed.truncate(EPISODES);
    let episode_rows: Vec<EpisodeStatJson> = listed
        .into_iter()
        .map(|(id, episode)| {
            let stat = &episode_stats[id];
            EpisodeStatJson {
                episode: episode_ref(id, episode),
                plays: stat.plays,
                watch_ms: stat.watch_ms,
                viewers: stat.viewers,
                completed: stat.completed,
            }
        })
        .collect();
    episode_stats.clear();

    let body = TitleJson {
        title: found.into(),
        summary: TitleSummaryJson {
            plays: stat.plays,
            watch_ms: stat.watch_ms,
            viewers: stat.viewers,
            completed: stat.completed,
            completed_pct: pct(stat.completed, stat.plays),
            direct_pct: pct(direct, stat.plays),
        },
        series: plays_series(&loaded, &plays),
        viewers: viewers
            .into_iter()
            .map(|v| ViewerJson {
                name: name_of(&names, &v.user_id),
                last_episode: v
                    .last_episode
                    .as_ref()
                    .and_then(|id| episodes.get(id).map(|e| episode_ref(id, e))),
                user_id: v.user_id,
                plays: v.plays,
                watch_ms: v.watch_ms,
                last_seen_at: v.last_seen_at,
                furthest_position_ms: v.furthest_position_ms,
                duration_ms: v.duration_ms,
            })
            .collect(),
        episodes: episode_rows,
        range: loaded.json,
    };
    ok(&body)
}

// --- one person ----------------------------------------------------------------------

#[derive(Serialize)]
struct PersonJson {
    range: RangeJson,
    user: PersonUserJson,
    summary: PersonSummaryJson,
    series: Vec<PlaysPointJson>,
    top_titles: Vec<TitleStatJson>,
    clients: Vec<PersonClientJson>,
}

#[derive(Serialize)]
struct PersonUserJson {
    id: String,
    name: String,
    live: bool,
}

#[derive(Serialize)]
struct PersonSummaryJson {
    plays: i64,
    watch_ms: i64,
    completed: i64,
    completed_pct: f64,
    direct_pct: f64,
    sessions: i64,
    titles: i64,
    last_seen_at: Option<Timestamp>,
}

#[derive(Serialize)]
struct PersonClientJson {
    name: String,
    sessions: i64,
    direct_pct: f64,
}

pub(super) async fn person(
    State(h): State<Arc<Handler>>,
    Path(user_id): Path<String>,
    request: Request,
) -> Result<Response, Failure> {
    let (loaded, _) = load(&h, request, Some(user_id.clone())).await?;
    if !h.store.user_exists(&user_id).await.map_err(internal)? {
        return Err(api::not_found("user", &user_id, "user not found").into());
    }
    let names = h.store.user_names().await.map_err(internal)?;
    let plays = compute::plays(&loaded.rows, &loaded.filter);
    let sessions = compute::sessions(&loaded.rows, &loaded.filter);
    let stat = compute::stats(&plays, |_| Some(()))
        .remove(&())
        .unwrap_or_default();
    let direct = plays.iter().filter(|p| p.direct).count() as i64;
    let by_title = compute::stats(&plays, Play::title);
    let titles = titles_of(&h.store, by_title.keys().cloned()).await?;
    let clients: HashMap<String, compute::Split> = compute::split(&sessions, compute::client_label);
    let live = (h.live)((h.now)());

    let body = PersonJson {
        user: PersonUserJson {
            name: name_of(&names, &user_id),
            live: live.contains(&user_id),
            id: user_id,
        },
        summary: PersonSummaryJson {
            plays: stat.plays,
            watch_ms: stat.watch_ms,
            completed: stat.completed,
            completed_pct: pct(stat.completed, stat.plays),
            direct_pct: pct(direct, stat.plays),
            sessions: sessions.len() as i64,
            titles: by_title.len() as i64,
            last_seen_at: sessions.iter().map(|row| row.last_seen_at).max(),
        },
        series: plays_series(&loaded, &plays),
        top_titles: {
            let mut top = title_stats(compute::ranked(&by_title, Sort::Watch), &titles);
            top.truncate(TOP);
            top
        },
        clients: compute::by_sessions(clients, CLIENTS)
            .into_iter()
            .map(|(name, split)| PersonClientJson {
                direct_pct: pct(split.sessions - split.transcode, split.sessions),
                name,
                sessions: split.sessions,
            })
            .collect(),
        range: loaded.json,
    };
    ok(&body)
}
