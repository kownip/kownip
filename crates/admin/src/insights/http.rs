//! `GET /api/v1/admin/insights/{playback,titles,library,people,devices,bandwidth,problems}`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::response::Response;
use chrono_tz::Tz;
use http::StatusCode;
use serde::Serialize;

use moss_platform::api::{self, Expected, Failure, Got, Invalid, Level, Query};
use moss_platform::db::Db;
use moss_platform::timestamp::Timestamp;
use moss_playback::history::logic::MODE_TRANSCODE;
use moss_playback::history::Row;

use super::buckets::{self, Bucket, RANGE_MAX_MS};
use super::compute::{self, Filter, Play, Sort, Stat, TitleKey};
use super::store::{Store, Title};
use crate::metricshistory::daily::{utc_day, DayRecord};

/// The range a request gets without `from`: this long before `to`.
pub const DEFAULT_SPAN_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// The longest top list.
pub const TOP: usize = 10;
/// The most genres listed.
pub const GENRES: usize = 12;
/// The most clients listed.
pub const CLIENTS: usize = 20;
/// The plays a title needs to be listed as unfinished.
pub const UNFINISHED_MIN_PLAYS: i64 = 3;

mod detail;
mod history;

/// The users with an open playback session at an instant.
pub type LiveFn = Arc<dyn Fn(Timestamp) -> HashSet<String> + Send + Sync>;

/// Serves the insights.
pub struct Handler {
    store: Store,
    live: LiveFn,
    now: Box<dyn Fn() -> Timestamp + Send + Sync>,
}

impl Handler {
    /// Builds the handler over the main database and the live sessions.
    pub fn new(db: Db, live: LiveFn) -> Handler {
        Handler {
            store: Store::new(db),
            live,
            now: Box::new(Timestamp::now),
        }
    }

    /// Replaces the clock; the tests pin it.
    pub fn with_now(mut self, now: impl Fn() -> Timestamp + Send + Sync + 'static) -> Handler {
        self.now = Box::new(now);
        self
    }

    /// Registers the endpoints on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        api::routes(mux, Arc::new(self))
            .add(
                "GET /api/v1/admin/insights/playback",
                Level::Admin,
                playback,
            )
            .add("GET /api/v1/admin/insights/titles", Level::Admin, titles)
            .add("GET /api/v1/admin/insights/library", Level::Admin, library)
            .add("GET /api/v1/admin/insights/people", Level::Admin, people)
            .add(
                "GET /api/v1/admin/insights/people/{user_id}",
                Level::Admin,
                detail::person,
            )
            .add(
                "GET /api/v1/admin/insights/titles/{kind}/{id}",
                Level::Admin,
                detail::title,
            )
            .add(
                "GET /api/v1/admin/insights/history",
                Level::Admin,
                history::list,
            )
            .add("GET /api/v1/admin/insights/devices", Level::Admin, devices)
            .add(
                "GET /api/v1/admin/insights/bandwidth",
                Level::Admin,
                bandwidth,
            )
            .add(
                "GET /api/v1/admin/insights/problems",
                Level::Admin,
                problems,
            );
    }
}

// --- the range ------------------------------------------------------------------

/// A request's range, zone and filters, as the server uses them.
#[derive(Debug, Clone)]
pub struct Range {
    /// The start, inclusive.
    pub from: Timestamp,
    /// The end, exclusive; at most now.
    pub to: Timestamp,
    /// The zone buckets are cut in.
    pub tz: Tz,
    /// The bucket size.
    pub bucket: Bucket,
    /// Only this library.
    pub library_id: Option<String>,
    /// Only this user.
    pub user_id: Option<String>,
}

impl Range {
    fn filter(&self) -> Filter {
        Filter {
            from: self.from,
            to: self.to,
            library_id: self.library_id.clone(),
            user_id: self.user_id.clone(),
        }
    }
}

/// Reads `from`, `to`, `tz`, `library_id` and `user_id`. `to` defaults to
/// and is cut to `now`; `from` defaults to [`DEFAULT_SPAN_MS`] before `to`.
/// A time that is not RFC 3339 or a zone that is not known is
/// `invalid_time`; `from` not before `to`, or a range over
/// [`RANGE_MAX_MS`], is `invalid_window`.
pub fn parse_range(query: &Query, now: Timestamp) -> Result<Range, Failure> {
    let value = |name: &str| query.get(name).filter(|v| !v.trim().is_empty());
    let time = |name: &'static str| -> Result<Option<Timestamp>, Failure> {
        let Some(raw) = value(name) else {
            return Ok(None);
        };
        chrono::DateTime::parse_from_rfc3339(raw.trim())
            .map(|t| Some(Timestamp(t.timestamp_millis())))
            .map_err(|_| {
                Invalid::new(name, Expected::Time, Got::Malformed)
                    .error(
                        crate::codes::INVALID_TIME,
                        format!("{name} is not an RFC 3339 time"),
                    )
                    .into()
            })
    };
    let to = time("to")?.map_or(now, |to| to.min(now));
    let from = time("from")?.unwrap_or(Timestamp(to.0.saturating_sub(DEFAULT_SPAN_MS)));
    let tz_name = value("tz").unwrap_or("UTC").trim();
    let tz: Tz = tz_name.parse().map_err(|_| -> Failure {
        Invalid::new("tz", Expected::String, Got::Unknown)
            .error(
                crate::codes::INVALID_TIME,
                "tz is not an IANA time zone such as Europe/Berlin",
            )
            .into()
    })?;
    if from >= to {
        return Err(Invalid::new("from", Expected::Time, Got::Invalid)
            .error(
                crate::codes::INVALID_WINDOW,
                "from must be before to (and before now)",
            )
            .into());
    }
    let span = to.0 - from.0;
    if span > RANGE_MAX_MS {
        return Err(Invalid::new("from", Expected::Time, Got::OutOfRange)
            .error(
                crate::codes::INVALID_WINDOW,
                "the range from from to to is longer than 3660 days",
            )
            .into());
    }
    Ok(Range {
        from,
        to,
        tz,
        bucket: buckets::bucket_for(span),
        library_id: value("library_id").map(str::to_string),
        user_id: value("user_id").map(str::to_string),
    })
}

/// What every endpoint reads first.
struct Loaded {
    range: Range,
    json: RangeJson,
    filter: Filter,
    starts: Vec<Timestamp>,
    rows: Vec<Row>,
}

impl Loaded {
    /// The bucket starts as the answer writes them.
    fn start(&self, i: usize) -> String {
        buckets::format_local(self.starts[i], self.range.tz)
    }

    /// The UTC days of the range, first and last.
    fn utc_days(&self) -> (String, String) {
        (
            utc_day(self.range.from),
            utc_day(Timestamp(self.range.to.0 - 1)),
        )
    }
}

/// Reads the range and the history rows. Takes the request so no borrow of
/// it lives across a read. `user` replaces the `user_id` of the query (the
/// person endpoint names its user in the path).
async fn load(
    h: &Handler,
    request: Request,
    user: Option<String>,
) -> Result<(Loaded, Query), Failure> {
    let query = Query::parse(request.uri().query().unwrap_or_default())?;
    drop(request);
    let mut range = parse_range(&query, (h.now)())?;
    if user.is_some() {
        range.user_id = user;
    }
    let rows = h
        .store
        .history(range.from, range.to, range.user_id.as_deref())
        .await
        .map_err(internal)?;
    let since = h.store.history_since().await.map_err(internal)?;
    let json = RangeJson {
        from: range.from,
        to: range.to,
        tz: range.tz.name().to_string(),
        bucket: range.bucket.as_str(),
        history_since: since,
    };
    Ok((
        Loaded {
            starts: buckets::starts(range.from, range.to, range.tz, range.bucket),
            filter: range.filter(),
            json,
            range,
            rows,
        },
        query,
    ))
}

fn internal(error: impl std::fmt::Display) -> Failure {
    Failure::internal(api::Error::new(
        api::codes::INTERNAL,
        format!("insights: {error}"),
    ))
}

fn ok(body: &impl Serialize) -> Result<Response, Failure> {
    Ok(api::write_json(StatusCode::OK, body))
}

#[derive(Serialize)]
struct RangeJson {
    from: Timestamp,
    to: Timestamp,
    tz: String,
    bucket: &'static str,
    history_since: Option<Timestamp>,
}

#[derive(Serialize, Clone)]
struct TitleRefJson {
    kind: &'static str,
    id: String,
    title: String,
    year: i64,
}

impl From<&Title> for TitleRefJson {
    fn from(title: &Title) -> TitleRefJson {
        TitleRefJson {
            kind: title.kind,
            id: title.id.clone(),
            title: title.title.clone(),
            year: title.year,
        }
    }
}

#[derive(Serialize)]
struct CountJson {
    name: String,
    count: i64,
}

fn counts(list: Vec<(String, i64)>) -> Vec<CountJson> {
    list.into_iter()
        .map(|(name, count)| CountJson { name, count })
        .collect()
}

#[derive(Serialize)]
struct DayJson {
    day: String,
    peak_streams: i64,
    peak_transcodes: i64,
    peak_bytes_per_s: i64,
    bytes: i64,
}

impl From<&DayRecord> for DayJson {
    fn from(day: &DayRecord) -> DayJson {
        DayJson {
            day: day.day.clone(),
            peak_streams: day.peak_streams,
            peak_transcodes: day.peak_transcodes,
            peak_bytes_per_s: day.peak_bytes_per_s,
            bytes: day.bytes,
        }
    }
}

/// The movies and shows the plays name, by key; a title that no longer
/// exists is absent.
async fn titles_of(
    store: &Store,
    keys: impl IntoIterator<Item = TitleKey>,
) -> Result<HashMap<TitleKey, Title>, Failure> {
    let mut movies = Vec::new();
    let mut series = Vec::new();
    for key in keys {
        match key.kind {
            "movie" => movies.push(key.id),
            _ => series.push(key.id),
        }
    }
    movies.sort();
    movies.dedup();
    series.sort();
    series.dedup();
    let mut out = HashMap::new();
    for (kind, found) in [
        ("movie", store.movies(&movies).await.map_err(internal)?),
        ("series", store.series(&series).await.map_err(internal)?),
    ] {
        for (id, title) in found {
            out.insert(TitleKey { kind, id }, title);
        }
    }
    Ok(out)
}

fn name_of(names: &HashMap<String, String>, id: &str) -> String {
    names.get(id).cloned().unwrap_or_else(|| id.to_string())
}

// --- playback --------------------------------------------------------------------

#[derive(Serialize)]
struct PlaybackJson {
    range: RangeJson,
    summary: PlaybackSummaryJson,
    series: Vec<PlaybackPointJson>,
    hours: Vec<i64>,
    by_hour: Vec<i64>,
    by_weekday: Vec<i64>,
    peaks: Vec<DayJson>,
}

#[derive(Serialize)]
struct PlaybackSummaryJson {
    plays: i64,
    movie_plays: i64,
    episode_plays: i64,
    watch_ms: i64,
    completed: i64,
    peak_streams: i64,
    peak_at: Option<Timestamp>,
}

#[derive(Serialize)]
struct PlaybackPointJson {
    start: String,
    movie_plays: i64,
    episode_plays: i64,
    movie_watch_ms: i64,
    episode_watch_ms: i64,
    direct_plays: i64,
    transcode_plays: i64,
    direct_watch_ms: i64,
    transcode_watch_ms: i64,
    people: i64,
}

async fn playback(State(h): State<Arc<Handler>>, request: Request) -> Result<Response, Failure> {
    let (loaded, _) = load(&h, request, None).await?;
    let plays = compute::plays(&loaded.rows, &loaded.filter);
    let points =
        compute::playback_series(&plays, &loaded.starts, loaded.range.from, loaded.range.to);
    let (first, last) = loaded.utc_days();
    let days = h.store.days(&first, &last).await.map_err(internal)?;
    // The highest day; the earlier one on a tie.
    let peak =
        days.iter()
            .filter(|day| day.peak_streams > 0)
            .fold(None::<&DayRecord>, |best, day| match best {
                Some(best) if best.peak_streams >= day.peak_streams => Some(best),
                _ => Some(day),
            });
    let movie_plays = plays.iter().filter(|p| p.owner_kind == "movie").count() as i64;
    let hours = compute::hours(&plays, loaded.range.tz);
    let body = PlaybackJson {
        summary: PlaybackSummaryJson {
            plays: plays.len() as i64,
            movie_plays,
            episode_plays: plays.len() as i64 - movie_plays,
            watch_ms: plays.iter().map(|p| p.watch_ms).sum(),
            completed: plays.iter().filter(|p| p.completed).count() as i64,
            peak_streams: peak.map_or(0, |day| day.peak_streams),
            peak_at: peak.map(|day| day.peak_at),
        },
        series: points
            .into_iter()
            .enumerate()
            .map(|(i, p)| PlaybackPointJson {
                start: loaded.start(i),
                movie_plays: p.movie_plays,
                episode_plays: p.episode_plays,
                movie_watch_ms: p.movie_watch_ms,
                episode_watch_ms: p.episode_watch_ms,
                direct_plays: p.direct_plays,
                transcode_plays: p.transcode_plays,
                direct_watch_ms: p.direct_watch_ms,
                transcode_watch_ms: p.transcode_watch_ms,
                people: p.people,
            })
            .collect(),
        by_hour: compute::by_hour(&hours),
        by_weekday: compute::by_weekday(&hours),
        hours,
        peaks: days.iter().map(DayJson::from).collect(),
        range: loaded.json,
    };
    ok(&body)
}

// --- titles ----------------------------------------------------------------------

#[derive(Serialize)]
struct TitlesJson {
    range: RangeJson,
    sort: &'static str,
    movies: Vec<TitleStatJson>,
    shows: Vec<TitleStatJson>,
    libraries: Vec<LibraryStatJson>,
    unfinished: Vec<TitleStatJson>,
}

#[derive(Serialize)]
struct TitleStatJson {
    title: TitleRefJson,
    plays: i64,
    watch_ms: i64,
    viewers: i64,
    completed: i64,
}

#[derive(Serialize)]
struct LibraryStatJson {
    id: String,
    name: String,
    plays: i64,
    watch_ms: i64,
    viewers: i64,
}

/// The first [`TOP`] of `ranked` whose title still exists.
fn title_stats(
    ranked: Vec<(TitleKey, Stat)>,
    titles: &HashMap<TitleKey, Title>,
) -> Vec<TitleStatJson> {
    ranked
        .into_iter()
        .filter_map(|(key, stat)| {
            titles.get(&key).map(|title| TitleStatJson {
                title: title.into(),
                plays: stat.plays,
                watch_ms: stat.watch_ms,
                viewers: stat.viewers,
                completed: stat.completed,
            })
        })
        .take(TOP)
        .collect()
}

async fn titles(State(h): State<Arc<Handler>>, request: Request) -> Result<Response, Failure> {
    let (loaded, query) = load(&h, request, None).await?;
    let sort = match query.get("sort").filter(|s| !s.is_empty()) {
        None => Sort::Plays,
        Some(raw) => Sort::parse(raw).ok_or_else(|| -> Failure {
            Invalid::new("sort", Expected::OneOf, Got::Unknown)
                .allowed(["plays", "watch", "viewers"])
                .error(
                    moss_catalog::codes::INVALID_SORT,
                    "sort must be one of plays, watch, viewers",
                )
                .into()
        })?,
    };
    let plays = compute::plays(&loaded.rows, &loaded.filter);
    let of_kind =
        |kind: &'static str| move |play: &Play| play.title().filter(|key| key.kind == kind);
    let movie_stats = compute::stats(&plays, of_kind("movie"));
    let show_stats = compute::stats(&plays, of_kind("series"));
    let all_stats = compute::stats(&plays, Play::title);
    let library_stats = compute::stats(&plays, |play| Some(play.library_id.clone()));
    let names: HashMap<String, String> = h
        .store
        .libraries()
        .await
        .map_err(internal)?
        .into_iter()
        .collect();
    let titles = titles_of(&h.store, all_stats.keys().cloned()).await?;
    let body = TitlesJson {
        sort: sort.as_str(),
        movies: title_stats(compute::ranked(&movie_stats, sort), &titles),
        shows: title_stats(compute::ranked(&show_stats, sort), &titles),
        libraries: compute::ranked(&library_stats, sort)
            .into_iter()
            .filter_map(|(id, stat)| {
                names.get(&id).map(|name| LibraryStatJson {
                    name: name.clone(),
                    id,
                    plays: stat.plays,
                    watch_ms: stat.watch_ms,
                    viewers: stat.viewers,
                })
            })
            .take(TOP)
            .collect(),
        unfinished: title_stats(
            compute::unfinished(&all_stats, UNFINISHED_MIN_PLAYS),
            &titles,
        ),
        range: loaded.json,
    };
    ok(&body)
}

// --- library -------------------------------------------------------------------

#[derive(Serialize)]
struct LibraryJson {
    range: RangeJson,
    summary: LibrarySummaryJson,
    added: Vec<AddedJson>,
    coverage: Vec<CoverageJson>,
    unplayed: Vec<UnplayedJson>,
    first_play: Vec<CountJson>,
    genres: Vec<CountJson>,
    ratings: Vec<CountJson>,
    decades: Vec<CountJson>,
}

#[derive(Serialize)]
struct LibrarySummaryJson {
    titles_played: i64,
    added: i64,
    added_played: i64,
    median_first_play_ms: Option<i64>,
    never_started: i64,
}

#[derive(Serialize)]
struct AddedJson {
    start: String,
    movies: i64,
    shows: i64,
    episodes: i64,
    bytes: i64,
}

#[derive(Serialize)]
struct CoverageJson {
    id: String,
    name: String,
    titles: i64,
    played: i64,
}

#[derive(Serialize)]
struct UnplayedJson {
    title: TitleRefJson,
    added_at: Timestamp,
}

async fn library(State(h): State<Arc<Handler>>, request: Request) -> Result<Response, Failure> {
    let (loaded, _) = load(&h, request, None).await?;
    let (from, to) = (loaded.range.from, loaded.range.to);
    let library_id = loaded.range.library_id.as_deref();
    let user_id = loaded.range.user_id.as_deref();
    let plays = compute::plays(&loaded.rows, &loaded.filter);

    let added = h
        .store
        .added(from, to, library_id)
        .await
        .map_err(internal)?;
    let starts = &loaded.starts;
    let movies = compute::per_bucket(
        added.movies.iter().map(|(_, at)| (*at, 0)),
        starts,
        from,
        to,
    );
    let shows = compute::per_bucket(
        added.series.iter().map(|(_, at)| (*at, 0)),
        starts,
        from,
        to,
    );
    let episodes = compute::per_bucket(added.episodes.iter().map(|at| (*at, 0)), starts, from, to);
    let files = compute::per_bucket(added.files.iter().copied(), starts, from, to);
    let added_keys: Vec<(TitleKey, Timestamp)> = added
        .movies
        .iter()
        .map(|(id, at)| {
            (
                TitleKey {
                    kind: "movie",
                    id: id.clone(),
                },
                *at,
            )
        })
        .chain(added.series.iter().map(|(id, at)| {
            (
                TitleKey {
                    kind: "series",
                    id: id.clone(),
                },
                *at,
            )
        }))
        .collect();
    let delays = compute::first_play_delays(&added_keys, &plays);
    let (added_played, median) = compute::first_plays(&added_keys, &plays);

    let played: BTreeMap<String, HashSet<TitleKey>> =
        plays.iter().fold(BTreeMap::new(), |mut acc, play| {
            if let Some(key) = play.title() {
                acc.entry(play.library_id.clone()).or_default().insert(key);
            }
            acc
        });
    let titles_played: HashSet<TitleKey> = plays.iter().filter_map(Play::title).collect();
    let counts = h.store.title_counts().await.map_err(internal)?;
    let coverage = h
        .store
        .libraries()
        .await
        .map_err(internal)?
        .into_iter()
        .filter(|(id, _)| library_id.is_none_or(|wanted| wanted == id))
        .map(|(id, name)| CoverageJson {
            titles: counts.get(&id).copied().unwrap_or(0),
            played: played.get(&id).map_or(0, |set| set.len() as i64),
            id,
            name,
        })
        .collect();

    let titles = titles_of(&h.store, titles_played.iter().cloned()).await?;
    let mut genres: HashMap<String, i64> = HashMap::new();
    let mut ratings: HashMap<String, i64> = HashMap::new();
    let mut years: Vec<i64> = Vec::new();
    for play in &plays {
        let Some(title) = play.title().and_then(|key| titles.get(&key)) else {
            continue;
        };
        for genre in &title.genres {
            *genres.entry(genre.clone()).or_default() += 1;
        }
        *ratings
            .entry(or_unknown(&title.content_rating, compute::NOT_RATED))
            .or_default() += 1;
        years.push(title.year);
    }
    let unplayed = h
        .store
        .unplayed(library_id, user_id, TOP as i64)
        .await
        .map_err(internal)?;
    let never_started = h
        .store
        .never_started(library_id, user_id)
        .await
        .map_err(internal)?;

    let body = LibraryJson {
        summary: LibrarySummaryJson {
            titles_played: titles_played.len() as i64,
            added: added_keys.len() as i64,
            added_played,
            median_first_play_ms: median,
            never_started,
        },
        added: (0..starts.len())
            .map(|i| AddedJson {
                start: loaded.start(i),
                movies: movies[i].0,
                shows: shows[i].0,
                episodes: episodes[i].0,
                bytes: files[i].1,
            })
            .collect(),
        coverage,
        unplayed: unplayed
            .iter()
            .map(|(title, added_at)| UnplayedJson {
                title: title.into(),
                added_at: *added_at,
            })
            .collect(),
        first_play: compute::FIRST_PLAY_LABELS
            .iter()
            .zip(compute::first_play_split(&delays))
            .map(|(name, count)| CountJson {
                name: name.to_string(),
                count,
            })
            .collect(),
        genres: counts_list(genres, GENRES),
        ratings: counts_list(ratings, GENRES),
        decades: compute::decades(years)
            .into_iter()
            .map(|(decade, count)| CountJson {
                name: format!("{decade}s"),
                count,
            })
            .collect(),
        range: loaded.json,
    };
    ok(&body)
}

fn counts_list(map: HashMap<String, i64>, limit: usize) -> Vec<CountJson> {
    counts(compute::counted(map, limit))
}

// --- people ------------------------------------------------------------------------

#[derive(Serialize)]
struct PeopleJson {
    range: RangeJson,
    summary: PeopleSummaryJson,
    total: i64,
    users: Vec<PersonJson>,
}

#[derive(Serialize)]
struct PeopleSummaryJson {
    active_users: i64,
    plays: i64,
    watch_ms: i64,
}

#[derive(Serialize)]
struct PersonJson {
    id: String,
    name: String,
    plays: i64,
    watch_ms: i64,
    direct_pct: f64,
    completed_pct: f64,
    last_seen_at: Timestamp,
    live: bool,
    top_title: Option<TitleRefJson>,
}

fn pct(part: i64, whole: i64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        100.0 * part as f64 / whole as f64
    }
}

/// The people list's default and largest page.
pub const PEOPLE_DEFAULT: usize = 100;
/// The most users a page of the people list holds.
pub const PEOPLE_MAX: usize = 500;
/// The longest `q` of the people list.
pub const Q_MAX: usize = 200;

/// Reads an integer query value in `[min, max]`; `default` when absent or
/// empty. A value that is not a whole number or is out of range is
/// `invalid_limit`.
fn int_param(
    query: &Query,
    name: &'static str,
    default: usize,
    min: usize,
    max: usize,
) -> Result<usize, Failure> {
    let Some(raw) = query.get(name).filter(|v| !v.trim().is_empty()) else {
        return Ok(default);
    };
    let invalid = |got| -> Failure {
        Invalid::new(name, Expected::Integer, got)
            .range(min, max)
            .error(
                api::codes::INVALID_LIMIT,
                format!("{name} must be between {min} and {max}"),
            )
            .into()
    };
    let n: i64 = raw.trim().parse().map_err(|_| invalid(Got::NotANumber))?;
    usize::try_from(n)
        .ok()
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| invalid(Got::OutOfRange))
}

async fn people(State(h): State<Arc<Handler>>, request: Request) -> Result<Response, Failure> {
    let (loaded, query) = load(&h, request, None).await?;
    let sort = match query.get("sort").filter(|s| !s.is_empty()) {
        None => compute::PeopleSort::Watch,
        Some(raw) => compute::PeopleSort::parse(raw).ok_or_else(|| -> Failure {
            Invalid::new("sort", Expected::OneOf, Got::Unknown)
                .allowed(["watch", "plays", "last_seen", "name"])
                .error(
                    moss_catalog::codes::INVALID_SORT,
                    "sort must be one of watch, plays, last_seen, name",
                )
                .into()
        })?,
    };
    let q = query.get("q").unwrap_or_default().trim();
    if q.chars().count() > Q_MAX {
        return Err(Invalid::new("q", Expected::String, Got::TooLong)
            .max(Q_MAX)
            .error(api::codes::INVALID_QUERY, "q is longer than 200 characters")
            .into());
    }
    let limit = int_param(&query, "limit", PEOPLE_DEFAULT, 1, PEOPLE_MAX)?;
    let offset = int_param(&query, "offset", 0, 0, usize::MAX >> 1)?;

    let plays = compute::plays(&loaded.rows, &loaded.filter);
    let sessions = compute::sessions(&loaded.rows, &loaded.filter);
    let per_user = compute::stats(&plays, |play| Some(play.user_id.clone()));
    let names = h.store.user_names().await.map_err(internal)?;
    let keys: Vec<compute::PersonKey> = per_user
        .iter()
        .map(|(id, stat)| compute::PersonKey {
            id: id.clone(),
            name: name_of(&names, id),
            plays: stat.plays,
            watch_ms: stat.watch_ms,
            last_seen_at: sessions
                .iter()
                .filter(|row| row.user_id == *id)
                .map(|row| row.last_seen_at)
                .max()
                .unwrap_or_default(),
        })
        .collect();
    let ordered = compute::people_order(&keys, q, sort);
    let total = ordered.len() as i64;
    let shown = compute::page(ordered, offset, limit);

    let live = (h.live)((h.now)());
    let titles = titles_of(&h.store, plays.iter().filter_map(Play::title)).await?;
    let mut users: Vec<PersonJson> = Vec::with_capacity(shown.len());
    for key in shown {
        let stat = &per_user[&key.id];
        let mine: Vec<Play> = plays
            .iter()
            .filter(|p| p.user_id == key.id)
            .cloned()
            .collect();
        let direct = mine.iter().filter(|p| p.direct).count() as i64;
        let by_title = compute::ranked(&compute::stats(&mine, Play::title), Sort::Watch);
        let top_title = by_title
            .iter()
            .find_map(|(key, _)| titles.get(key))
            .map(TitleRefJson::from);
        users.push(PersonJson {
            live: live.contains(&key.id),
            id: key.id,
            name: key.name,
            plays: stat.plays,
            watch_ms: stat.watch_ms,
            direct_pct: pct(direct, stat.plays),
            completed_pct: pct(stat.completed, stat.plays),
            last_seen_at: key.last_seen_at,
            top_title,
        });
    }
    let body = PeopleJson {
        summary: PeopleSummaryJson {
            active_users: per_user.len() as i64,
            plays: plays.len() as i64,
            watch_ms: plays.iter().map(|p| p.watch_ms).sum(),
        },
        total,
        users,
        range: loaded.json,
    };
    ok(&body)
}

// --- devices -------------------------------------------------------------------

#[derive(Serialize)]
struct DevicesJson {
    range: RangeJson,
    summary: DevicesSummaryJson,
    clients: Vec<ClientJson>,
    reasons: Vec<CountJson>,
    resolutions: Vec<SplitJson>,
    codecs: Vec<SplitJson>,
}

#[derive(Serialize)]
struct DevicesSummaryJson {
    sessions: i64,
    direct: i64,
    transcode: i64,
}

#[derive(Serialize)]
struct ClientJson {
    name: String,
    sessions: i64,
    transcode: i64,
    last_seen_at: Timestamp,
}

#[derive(Serialize)]
struct SplitJson {
    name: String,
    sessions: i64,
    transcode: i64,
}

fn or_unknown(text: &str, unknown: &str) -> String {
    if text.is_empty() {
        unknown.to_string()
    } else {
        text.to_string()
    }
}

async fn devices(State(h): State<Arc<Handler>>, request: Request) -> Result<Response, Failure> {
    let (loaded, _) = load(&h, request, None).await?;
    let sessions = compute::sessions(&loaded.rows, &loaded.filter);
    let transcode = sessions
        .iter()
        .filter(|row| row.mode == MODE_TRANSCODE)
        .count() as i64;
    let clients = compute::by_sessions(
        compute::split(&sessions, |row| {
            or_unknown(&row.client_name, compute::UNKNOWN_CLIENT)
        }),
        CLIENTS,
    );
    let mut reasons: HashMap<String, i64> = HashMap::new();
    for row in sessions.iter().filter(|row| row.mode == MODE_TRANSCODE) {
        *reasons
            .entry(or_unknown(&row.transcode_reason, compute::UNKNOWN))
            .or_default() += 1;
    }
    let mut resolutions = compute::split(&sessions, |row| {
        compute::resolution(row.video_width, row.video_height).to_string()
    });
    let codecs = compute::by_sessions(
        compute::split(&sessions, |row| {
            or_unknown(&row.video_codec, compute::UNKNOWN)
        }),
        usize::MAX,
    );
    let split_json = |(name, split): (String, compute::Split)| SplitJson {
        name,
        sessions: split.sessions,
        transcode: split.transcode,
    };
    let body = DevicesJson {
        summary: DevicesSummaryJson {
            sessions: sessions.len() as i64,
            direct: sessions.len() as i64 - transcode,
            transcode,
        },
        clients: clients
            .into_iter()
            .map(|(name, split)| ClientJson {
                name,
                sessions: split.sessions,
                transcode: split.transcode,
                last_seen_at: split.last_seen_at,
            })
            .collect(),
        reasons: counts_list(reasons, usize::MAX),
        resolutions: compute::RESOLUTIONS
            .iter()
            .filter_map(|name| resolutions.remove(*name).map(|s| (name.to_string(), s)))
            .map(split_json)
            .collect(),
        codecs: codecs.into_iter().map(split_json).collect(),
        range: loaded.json,
    };
    ok(&body)
}

// --- bandwidth -----------------------------------------------------------------

#[derive(Serialize)]
struct BandwidthJson {
    range: RangeJson,
    summary: BandwidthSummaryJson,
    days: Vec<DayJson>,
    users: Vec<UserBytesJson>,
}

#[derive(Serialize)]
struct BandwidthSummaryJson {
    bytes: i64,
    daily_avg_bytes: i64,
    peak_bytes_per_s: i64,
    peak_day: Option<String>,
}

#[derive(Serialize)]
struct UserBytesJson {
    id: String,
    name: String,
    bytes: i64,
}

async fn bandwidth(State(h): State<Arc<Handler>>, request: Request) -> Result<Response, Failure> {
    let (loaded, _) = load(&h, request, None).await?;
    let (first, last) = loaded.utc_days();
    let days = h.store.days(&first, &last).await.map_err(internal)?;
    let bytes: i64 = days.iter().map(|day| day.bytes).sum();
    // The fastest day; the earlier one on a tie.
    let peak =
        days.iter()
            .filter(|day| day.peak_bytes_per_s > 0)
            .fold(None::<&DayRecord>, |best, day| match best {
                Some(best) if best.peak_bytes_per_s >= day.peak_bytes_per_s => Some(best),
                _ => Some(day),
            });
    let mut per_user: HashMap<String, i64> = HashMap::new();
    for row in compute::sessions(&loaded.rows, &loaded.filter) {
        if row.bytes > 0 {
            *per_user.entry(row.user_id.clone()).or_default() += row.bytes;
        }
    }
    let names = h.store.user_names().await.map_err(internal)?;
    let body = BandwidthJson {
        summary: BandwidthSummaryJson {
            bytes,
            daily_avg_bytes: if days.is_empty() {
                0
            } else {
                bytes / days.len() as i64
            },
            peak_bytes_per_s: peak.map_or(0, |day| day.peak_bytes_per_s),
            peak_day: peak.map(|day| day.day.clone()),
        },
        days: days.iter().map(DayJson::from).collect(),
        users: compute::counted(per_user, TOP)
            .into_iter()
            .map(|(id, bytes)| UserBytesJson {
                name: name_of(&names, &id),
                id,
                bytes,
            })
            .collect(),
        range: loaded.json,
    };
    ok(&body)
}

// --- problems --------------------------------------------------------------------

#[derive(Serialize)]
struct ProblemsJson {
    range: RangeJson,
    summary: ProblemsSummaryJson,
    series: Vec<ProblemsPointJson>,
    codes: Vec<CountJson>,
    recent: Vec<IssueJson>,
    failed_starts: Vec<FailedStartJson>,
}

#[derive(Serialize)]
struct ProblemsSummaryJson {
    reported: i64,
    open: i64,
    failed_starts: i64,
    sessions: i64,
}

#[derive(Serialize)]
struct ProblemsPointJson {
    start: String,
    reported: i64,
    failed_starts: i64,
}

#[derive(Serialize)]
struct IssueJson {
    id: String,
    code: String,
    title: String,
    reporter: String,
    status: String,
    created_at: Timestamp,
}

#[derive(Serialize)]
struct FailedStartJson {
    user: String,
    title: String,
    client_name: String,
    mode: String,
    started_at: Timestamp,
}

/// The label a failed start names its title by: "Show S1E2" for an episode,
/// "Title (Year)" for a movie, "Title" without a year. A title that no longer
/// exists is "Unknown title".
fn session_title(
    row: &Row,
    movies: &HashMap<String, Title>,
    episodes: &HashMap<String, super::store::Episode>,
) -> String {
    if row.owner_kind == "movie" {
        return match movies.get(&row.owner_id) {
            Some(movie) if movie.year > 0 => format!("{} ({})", movie.title, movie.year),
            Some(movie) => movie.title.clone(),
            None => "Unknown title".to_string(),
        };
    }
    match episodes.get(&row.owner_id) {
        Some(e) => format!("{} S{}E{}", e.series_title, e.season, e.number),
        None => "Unknown title".to_string(),
    }
}

async fn problems(State(h): State<Arc<Handler>>, request: Request) -> Result<Response, Failure> {
    let (loaded, _) = load(&h, request, None).await?;
    let (from, to) = (loaded.range.from, loaded.range.to);
    let issues = h
        .store
        .issues(from, to, loaded.range.user_id.as_deref())
        .await
        .map_err(internal)?;
    let sessions = compute::sessions(&loaded.rows, &loaded.filter);
    let mut failed: Vec<&Row> = sessions
        .iter()
        .copied()
        .filter(|row| compute::failed_start(row))
        .collect();
    let reported = compute::per_bucket(
        issues.iter().map(|issue| (issue.created_at, 0)),
        &loaded.starts,
        from,
        to,
    );
    let failed_per = compute::per_bucket(
        failed.iter().map(|row| (row.started_at, 0)),
        &loaded.starts,
        from,
        to,
    );
    let mut codes: HashMap<String, i64> = HashMap::new();
    for issue in &issues {
        *codes.entry(issue.code.clone()).or_default() += 1;
    }
    let failed_count = failed.len() as i64;
    failed.sort_by(|a, b| {
        b.started_at
            .cmp(&a.started_at)
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    failed.truncate(TOP);
    let movie_ids: Vec<String> = failed
        .iter()
        .filter(|row| row.owner_kind == "movie")
        .map(|row| row.owner_id.clone())
        .collect();
    let episode_ids: Vec<String> = failed
        .iter()
        .filter(|row| row.owner_kind != "movie")
        .map(|row| row.owner_id.clone())
        .collect();
    let movies = h.store.movies(&movie_ids).await.map_err(internal)?;
    let episodes = h.store.episodes(&episode_ids).await.map_err(internal)?;
    let names = h.store.user_names().await.map_err(internal)?;
    let body = ProblemsJson {
        summary: ProblemsSummaryJson {
            reported: issues.len() as i64,
            open: issues.iter().filter(|i| i.status == "open").count() as i64,
            failed_starts: failed_count,
            sessions: sessions.len() as i64,
        },
        series: (0..loaded.starts.len())
            .map(|i| ProblemsPointJson {
                start: loaded.start(i),
                reported: reported[i].0,
                failed_starts: failed_per[i].0,
            })
            .collect(),
        codes: counts_list(codes, usize::MAX),
        recent: issues
            .iter()
            .take(TOP)
            .map(|issue| IssueJson {
                id: issue.id.clone(),
                code: issue.code.clone(),
                title: issue.title.clone(),
                reporter: issue.reporter.clone(),
                status: issue.status.clone(),
                created_at: issue.created_at,
            })
            .collect(),
        failed_starts: failed
            .iter()
            .map(|row| FailedStartJson {
                user: name_of(&names, &row.user_id),
                title: session_title(row, &movies, &episodes),
                client_name: row.client_name.clone(),
                mode: row.mode.clone(),
                started_at: row.started_at,
            })
            .collect(),
        range: loaded.json,
    };
    ok(&body)
}
