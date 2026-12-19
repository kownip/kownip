//! The calendar of a user: the series they follow, and when the episodes air.
//!
//! An air date is the text the metadata provider gave. Nothing checks it when
//! it is stored, so it can be blank, or a date with more text after it. Only
//! one that starts with a date (`YYYY-MM-DD`) counts here, and only the date
//! is sent.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};
use chrono::NaiveDate;
use serde::Serialize;

use super::browse::{
    episode_still_url, episode_thumb_url, not_found, series_backdrop_url, series_poster_url,
};
use super::*;
use moss_platform::api::{self, Expected, Failure, Got, Invalid, Level, Query};
use moss_platform::changes::Change;
use moss_platform::db::DbRef;
use moss_platform::identity::{self, CurrentUser, User};

type R<T> = std::result::Result<T, Failure>;

/// The longest range of `listCalendar`, in days from `from` to `to`.
const MAX_RANGE_DAYS: i64 = 100;
/// The most series `listCalendarSuggestions` gives.
const MAX_SUGGESTIONS: i64 = 20;

/// What [`scan_episode`] reads, from `series s`, `episodes e`, `seasons se`
/// and `watch_progress w`.
const EPISODE_COLS: &str =
    "e.id AS episode_id, e.series_id, s.title AS series_title, se.number AS season_number, \
     e.number, e.title AS episode_title, e.overview, SUBSTR(e.air_date, 1, 10) AS air_date, \
     e.runtime_s, e.has_file, COALESCE(w.watched, FALSE) AS watched";

/// An air date that starts with a date.
const DATED: &str = "air_date LIKE '____-__-__%'";

/// One episode in the calendar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct CalendarEpisode {
    id: String,
    series_id: String,
    series_title: String,
    season_number: i64,
    number: i64,
    title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    overview: String,
    air_date: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime_s: Option<i64>,
    available: bool,
    watched: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    poster_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    backdrop_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    still_url: Option<String>,
}

/// One series with its next episode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct CalendarSeries {
    id: String,
    title: String,
    library_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    year: Option<i64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    poster_url: Option<String>,
    next_episode: Option<CalendarEpisode>,
}

#[derive(Serialize)]
struct Items<T> {
    items: Vec<T>,
}

/// Which series [`Store::calendar_series_on`] lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listed {
    /// Those in the user's calendar, with or without a next episode.
    Added,
    /// Those not in it that have a next episode, at most [`MAX_SUGGESTIONS`].
    Suggested,
}

impl Store {
    /// The episodes of the user's calendar series in `scope` that air from
    /// `from` to `to`, both included. The URLs are not set.
    async fn calendar_episodes_on(
        &self,
        db: &mut DbRef<'_>,
        user_id: &str,
        scope: &TitleScope,
        from: NaiveDate,
        to: NaiveDate,
    ) -> Result<Vec<CalendarEpisode>> {
        let Some((visible, libraries)) = visible_sql(scope) else {
            return Ok(Vec::new());
        };
        // The end is compared as "before the next day", so a stored date with
        // more text after it still falls on its day.
        let end = to.succ_opt().unwrap_or(to);
        let sql = format!(
            "SELECT {EPISODE_COLS} FROM calendar_series c \
             JOIN series s ON s.id = c.series_id \
             JOIN episodes e ON e.series_id = c.series_id \
             JOIN seasons se ON se.id = e.season_id \
             LEFT JOIN watch_progress w \
                 ON w.user_id = c.user_id AND w.owner_kind = ? AND w.owner_id = e.id \
             WHERE c.user_id = ? AND e.air_date >= ? AND e.air_date < ? AND e.{DATED}{visible} \
             ORDER BY air_date, s.{}, s.id, se.number, e.number",
            self.sort_col()
        );
        let mut query = db
            .query(&sql)
            .bind(OWNER_EPISODE)
            .bind(user_id)
            .bind(from.to_string())
            .bind(end.to_string());
        for library in libraries {
            query = query.bind(library.as_str());
        }
        let rows = query.fetch_all_on(db).await?;
        rows.iter().map(scan_episode).collect()
    }

    /// The series of `listed` in `scope`, the nearest next episode on or after
    /// `from` first, then those with none by title. The URLs are not set.
    async fn calendar_series_on(
        &self,
        db: &mut DbRef<'_>,
        user_id: &str,
        scope: &TitleScope,
        from: NaiveDate,
        listed: Listed,
    ) -> Result<Vec<CalendarSeries>> {
        let Some((visible, libraries)) = visible_sql(scope) else {
            return Ok(Vec::new());
        };
        let (join, in_calendar, limit) = match listed {
            Listed::Added => ("LEFT JOIN", "EXISTS", String::new()),
            Listed::Suggested => ("JOIN", "NOT EXISTS", format!(" LIMIT {MAX_SUGGESTIONS}")),
        };
        let sql = format!(
            "SELECT s.id, s.title, s.library_id, s.year, s.status, {EPISODE_COLS} FROM series s \
             {join} episodes e ON e.id = (\
                 SELECT n.id FROM episodes n JOIN seasons ns ON ns.id = n.season_id \
                 WHERE n.series_id = s.id AND n.air_date >= ? AND n.{DATED} AND ns.number > 0 \
                 ORDER BY SUBSTR(n.air_date, 1, 10), ns.number, n.number LIMIT 1) \
             LEFT JOIN seasons se ON se.id = e.season_id \
             LEFT JOIN watch_progress w \
                 ON w.user_id = ? AND w.owner_kind = ? AND w.owner_id = e.id \
             WHERE {in_calendar} (SELECT 1 FROM calendar_series c \
                 WHERE c.user_id = ? AND c.series_id = s.id){visible} \
             ORDER BY CASE WHEN e.id IS NULL THEN 1 ELSE 0 END, air_date, s.{}, s.id{limit}",
            self.sort_col()
        );
        let mut query = db
            .query(&sql)
            .bind(from.to_string())
            .bind(user_id)
            .bind(OWNER_EPISODE)
            .bind(user_id);
        for library in libraries {
            query = query.bind(library.as_str());
        }
        let rows = query.fetch_all_on(db).await?;
        rows.iter()
            .map(|row| {
                let next = row.get::<Option<String>>("episode_id")?;
                Ok(CalendarSeries {
                    id: row.get("id")?,
                    title: row.get("title")?,
                    library_id: row.get("library_id")?,
                    year: known(row, "year")?,
                    status: nullable(row, "status")?,
                    poster_url: None,
                    next_episode: next.map(|_| scan_episode(row)).transpose()?,
                })
            })
            .collect()
    }

    /// Adds the series to the user's calendar. One that is in it already, or
    /// that does not exist, changes nothing.
    pub async fn add_calendar_series(&self, user_id: &str, series_id: &str) -> Result<()> {
        let added = self
            .db
            .query(
                "INSERT INTO calendar_series (user_id, series_id, added_at) \
                 SELECT CAST(? AS TEXT), id, CAST(? AS BIGINT) FROM series WHERE id = ? \
                 ON CONFLICT (user_id, series_id) DO NOTHING",
            )
            .bind(user_id)
            .bind(self.now())
            .bind(series_id)
            .execute(&self.db)
            .await?;
        self.calendar_changed(added, user_id, series_id);
        Ok(())
    }

    /// Removes the series from the user's calendar, if it is in it.
    pub async fn remove_calendar_series(&self, user_id: &str, series_id: &str) -> Result<()> {
        let removed = self
            .db
            .query("DELETE FROM calendar_series WHERE user_id = ? AND series_id = ?")
            .bind(user_id)
            .bind(series_id)
            .execute(&self.db)
            .await?;
        self.calendar_changed(removed, user_id, series_id);
        Ok(())
    }

    fn calendar_changed(&self, rows: u64, user_id: &str, series_id: &str) {
        if rows > 0 {
            self.db.announce(vec![Change::calendar(user_id, series_id)]);
        }
    }
}

/// The condition that keeps `series s` to `scope`, and the libraries to bind
/// for it; `None` when the scope holds no library.
fn visible_sql(scope: &TitleScope) -> Option<(String, &[String])> {
    if scope.all {
        return Some((String::new(), &[]));
    }
    if scope.libraries.is_empty() {
        return None;
    }
    let marks = placeholders(scope.libraries.len());
    Some((format!(" AND s.library_id IN ({marks})"), &scope.libraries))
}

fn scan_episode(row: &db::Row) -> Result<CalendarEpisode> {
    Ok(CalendarEpisode {
        id: row.get("episode_id")?,
        series_id: row.get("series_id")?,
        series_title: row.get("series_title")?,
        season_number: row.get("season_number")?,
        number: row.get("number")?,
        title: row.get("episode_title")?,
        overview: nullable(row, "overview")?,
        air_date: row.get("air_date")?,
        runtime_s: known(row, "runtime_s")?,
        available: row.get("has_file")?,
        watched: row.get("watched")?,
        poster_url: None,
        backdrop_url: None,
        still_url: None,
    })
}

/// The number in `column`; `None` when it is not set (NULL or 0).
fn known(row: &db::Row, column: &str) -> Result<Option<i64>> {
    Ok(row.get::<Option<i64>>(column)?.filter(|n| *n != 0))
}

/// Serves the calendar of the signed-in user.
pub struct Handler {
    store: Arc<Store>,
    access: Option<Arc<dyn identity::Access>>,
}

impl Handler {
    /// A handler over `store`, for the libraries `access` allows.
    pub fn new(store: Arc<Store>, access: Option<Arc<dyn identity::Access>>) -> Handler {
        Handler { store, access }
    }

    /// Registers the calendar routes.
    pub fn routes(self: &Arc<Self>, mux: &mut api::Mux) {
        api::routes(mux, Arc::clone(self))
            .add("GET /api/v1/me/calendar", Level::User, list_episodes)
            .add("GET /api/v1/me/calendar/series", Level::User, list_series)
            .add(
                "PUT /api/v1/me/calendar/series/{id}",
                Level::User,
                add_series,
            )
            .add(
                "DELETE /api/v1/me/calendar/series/{id}",
                Level::User,
                remove_series,
            )
            .add(
                "GET /api/v1/me/calendar/suggestions",
                Level::User,
                list_suggestions,
            );
    }

    async fn scope_on(&self, db: &mut DbRef<'_>, user: &User) -> R<TitleScope> {
        let (all, libraries) =
            identity::visible_libraries_on(Some(db), Some(user), self.access.as_deref())
                .await
                .map_err(Failure::Internal)?;
        Ok(TitleScope { all, libraries })
    }

    async fn series_response(&self, user: &User, from: NaiveDate, listed: Listed) -> R<Response> {
        let mut conn = self.store.db().acquire().await.map_err(Failure::internal)?;
        let mut db = DbRef::Conn(&mut conn);
        let scope = self.scope_on(&mut db, user).await?;
        let mut items = self
            .store
            .calendar_series_on(&mut db, &user.id, &scope, from, listed)
            .await
            .map_err(Failure::internal)?;
        let art = Art::read(
            &self.store,
            &mut db,
            items.iter().map(|s| s.id.as_str()),
            items.iter().filter_map(|s| s.next_episode.as_ref()),
        )
        .await?;
        for series in &mut items {
            series.poster_url = art.poster(&series.id);
            if let Some(episode) = &mut series.next_episode {
                art.set(episode);
            }
        }
        Ok(api::write_json(StatusCode::OK, &Items { items }))
    }
}

/// The image kinds of the rows of one answer.
struct Art(HashMap<(String, String), HashSet<String>>);

impl Art {
    async fn read<'a>(
        store: &Store,
        db: &mut DbRef<'_>,
        series: impl Iterator<Item = &'a str>,
        episodes: impl Iterator<Item = &'a CalendarEpisode>,
    ) -> R<Art> {
        let mut owners: BTreeSet<(&str, &str)> = series.map(|id| (OWNER_SERIES, id)).collect();
        for episode in episodes {
            owners.insert((OWNER_SERIES, &episode.series_id));
            owners.insert((OWNER_EPISODE, &episode.id));
        }
        let owners: Vec<(&str, &str)> = owners.into_iter().collect();
        let mut kinds = HashMap::new();
        for batch in owners.chunks(FILE_BATCH) {
            kinds.extend(
                store
                    .art_kinds_on(db, batch)
                    .await
                    .map_err(Failure::internal)?,
            );
        }
        Ok(Art(kinds))
    }

    fn has(&self, owner_kind: &str, id: &str, image: &str) -> bool {
        self.0
            .get(&(owner_kind.to_string(), id.to_string()))
            .is_some_and(|kinds| kinds.contains(image))
    }

    fn poster(&self, series_id: &str) -> Option<String> {
        self.has(OWNER_SERIES, series_id, IMAGE_POSTER)
            .then(|| series_poster_url(series_id))
    }

    fn set(&self, episode: &mut CalendarEpisode) {
        let (id, series) = (&episode.id, &episode.series_id);
        episode.poster_url = self.poster(series);
        episode.backdrop_url = self
            .has(OWNER_SERIES, series, IMAGE_BACKDROP)
            .then(|| series_backdrop_url(series));
        episode.still_url = if self.has(OWNER_EPISODE, id, IMAGE_STILL) {
            Some(episode_still_url(id))
        } else if self.has(OWNER_EPISODE, id, IMAGE_THUMB) {
            Some(episode_thumb_url(id))
        } else {
            None
        };
    }
}

/// GET `/api/v1/me/calendar`.
async fn list_episodes(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    request: Request,
) -> R<Response> {
    let query = query_of(&request)?;
    let from = date(&query, "from")?;
    let to = date(&query, "to")?;
    if to < from {
        return Err(bad_date("to", Got::Invalid, "to is before from"));
    }
    if (to - from).num_days() > MAX_RANGE_DAYS {
        return Err(bad_date(
            "to",
            Got::Invalid,
            format!("to is more than {MAX_RANGE_DAYS} days after from"),
        ));
    }
    let mut conn = h.store.db().acquire().await.map_err(Failure::internal)?;
    let mut db = DbRef::Conn(&mut conn);
    let scope = h.scope_on(&mut db, &user).await?;
    let mut items = h
        .store
        .calendar_episodes_on(&mut db, &user.id, &scope, from, to)
        .await
        .map_err(Failure::internal)?;
    let art = Art::read(&h.store, &mut db, std::iter::empty(), items.iter()).await?;
    for episode in &mut items {
        art.set(episode);
    }
    Ok(api::write_json(StatusCode::OK, &Items { items }))
}

/// GET `/api/v1/me/calendar/series`.
async fn list_series(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    request: Request,
) -> R<Response> {
    let from = date(&query_of(&request)?, "from")?;
    h.series_response(&user, from, Listed::Added).await
}

/// GET `/api/v1/me/calendar/suggestions`.
async fn list_suggestions(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    request: Request,
) -> R<Response> {
    let from = date(&query_of(&request)?, "from")?;
    h.series_response(&user, from, Listed::Suggested).await
}

/// PUT `/api/v1/me/calendar/series/{id}`.
async fn add_series(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
) -> R<Response> {
    let library = match h.store.owner_library_id(OWNER_SERIES, &id).await {
        Ok(library) => library,
        Err(Error::NotFound) => return Err(not_found("series", &id)),
        Err(e) => return Err(Failure::internal(e)),
    };
    if !identity::can_see(Some(&user), h.access.as_deref(), &library)
        .await
        .map_err(Failure::Internal)?
    {
        return Err(not_found("series", &id));
    }
    h.store
        .add_calendar_series(&user.id, &id)
        .await
        .map_err(Failure::internal)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// DELETE `/api/v1/me/calendar/series/{id}`.
async fn remove_series(
    State(h): State<Arc<Handler>>,
    CurrentUser(user): CurrentUser,
    Path(id): Path<String>,
) -> R<Response> {
    h.store
        .remove_calendar_series(&user.id, &id)
        .await
        .map_err(Failure::internal)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn query_of(request: &Request) -> R<Query> {
    Query::parse(request.uri().query().unwrap_or(""))
}

/// The date in query parameter `name`, written `YYYY-MM-DD`.
fn date(query: &Query, name: &'static str) -> R<NaiveDate> {
    let raw = query.get(name).unwrap_or_default();
    if raw.trim().is_empty() {
        return Err(bad_date(name, Got::Missing, format!("{name} is required")));
    }
    NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .ok()
        // chrono also takes `2026-1-5` and `+2026-01-05`.
        .filter(|date| date.to_string() == raw)
        .ok_or_else(|| {
            bad_date(
                name,
                Got::Malformed,
                format!("{name} is not a date such as 2026-01-31"),
            )
        })
}

fn bad_date(field: &'static str, got: Got, message: impl Into<String>) -> Failure {
    Invalid::new(field, Expected::Date, got)
        .error(crate::codes::INVALID_DATE, message)
        .into()
}
