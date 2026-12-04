//! The Go tests of `internal/catalog` and of `catalog/{browse, collections,
//! libraries}`, ported. One module per Go package:
//!
//! - [`store`][]: `internal/catalog` (the store's SQL and the title lists)
//! - [`browse`][]: `internal/catalog/browse` (the read endpoints and images)
//! - [`collections`][]: `internal/catalog/collections`
//! - [`libraries`][]: `internal/catalog/libraries`
//!
//! Everything they share lives here: fixtures that build a library, a title and
//! a file, raw SQL for rows a later step writes, and an in-process HTTP harness
//! that drives the axum router the way `httptest` drove Go's mux.

mod art_migration;
mod browse;
mod collections;
mod import;
mod libraries;
mod metadata_store;
mod regroup;
mod step5_store;
mod store;
mod titles_equality;

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;
use http::Method;
use http_body_util::BodyExt as _;
use tower::ServiceExt as _;

use super::*;
use crate::platform::api;
use crate::platform::db::{self, dbtest};
use crate::timestamp::Timestamp;

// --- stores ------------------------------------------------------------

/// A store on a fresh test database, with the system clock, as Go's
/// `newTestStore`.
pub(crate) async fn store() -> (Arc<Store>, dbtest::TestDb) {
    let db = dbtest::open_test_db().await;
    (Arc::new(Store::new(db.db().clone())), db)
}

/// A store whose clock moves one second per read, as Go's `clockStore`: rows
/// created in order have distinct `added_at` values, so `added_desc` is the
/// order they were created in without sleeping.
pub(crate) async fn clock_store() -> (Arc<Store>, dbtest::TestDb) {
    let db = dbtest::open_test_db().await;
    let mut store = Store::new(db.db().clone());
    install_tick_clock(&mut store);
    (Arc::new(store), db)
}

// --- fixtures ----------------------------------------------------------

/// A movies library named `Films`.
pub(crate) async fn library(store: &Store) -> Library {
    library_named(store, "Films", KIND_MOVIES).await
}

pub(crate) async fn library_named(store: &Store, name: &str, kind: &str) -> Library {
    let mut library = Library {
        name: name.to_string(),
        kind: kind.to_string(),
        root_path: format!("/media/{}", name.to_lowercase().replace(' ', "-")),
        ..Library::default()
    };
    store.create_library(&mut library).await.expect("library");
    library
}

pub(crate) async fn show_library(store: &Store) -> Library {
    library_named(store, "Shows", KIND_SHOWS).await
}

pub(crate) async fn movie(store: &Store, library: &Library, title: &str, year: i64) -> Movie {
    let mut movie = Movie {
        library_id: library.id.clone(),
        title: title.to_string(),
        sort_title: title.to_string(),
        year,
        ..Movie::default()
    };
    store.create_movie(&mut movie).await.expect("movie");
    movie
}

pub(crate) async fn series(store: &Store, library: &Library, title: &str, year: i64) -> Series {
    let mut series = Series {
        library_id: library.id.clone(),
        title: title.to_string(),
        sort_title: title.to_string(),
        year,
        ..Series::default()
    };
    store.create_series(&mut series).await.expect("series");
    series
}

pub(crate) async fn season(store: &Store, series: &Series, number: i64) -> Season {
    let mut season = Season {
        series_id: series.id.clone(),
        number,
        ..Season::default()
    };
    store.create_season(&mut season).await.expect("season");
    season
}

pub(crate) async fn episode(store: &Store, season: &Season, number: i64, title: &str) -> Episode {
    let mut episode = Episode {
        season_id: season.id.clone(),
        series_id: season.series_id.clone(),
        number,
        title: title.to_string(),
        ..Episode::default()
    };
    store.save_episode(&mut episode).await.expect("episode");
    episode
}

/// One video file of `owner`, unprobed unless `probed` is set.
pub(crate) async fn file_of(
    store: &Store,
    owner_kind: &str,
    owner_id: &str,
    library: &Library,
    rel: &str,
    probed: bool,
) -> VideoFile {
    let mut file = VideoFile {
        owner_kind: owner_kind.to_string(),
        owner_id: owner_id.to_string(),
        library_id: library.id.clone(),
        rel_path: rel.to_string(),
        size: 100,
        mtime: Timestamp(1_000),
        version: "v1".to_string(),
        probed_at: if probed {
            Timestamp(2_000)
        } else {
            Timestamp(0)
        },
        ..VideoFile::default()
    };
    store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("file");
    file
}

/// A movie's file.
pub(crate) async fn file(store: &Store, library: &Library, movie: &Movie, rel: &str) -> VideoFile {
    file_of(store, OWNER_MOVIE, &movie.id, library, rel, false).await
}

pub(crate) async fn probed_file(
    store: &Store,
    library: &Library,
    movie: &Movie,
    rel: &str,
) -> VideoFile {
    file_of(store, OWNER_MOVIE, &movie.id, library, rel, true).await
}

pub(crate) async fn episode_file(
    store: &Store,
    library: &Library,
    episode: &Episode,
    rel: &str,
) -> VideoFile {
    file_of(store, OWNER_EPISODE, &episode.id, library, rel, false).await
}

/// A series with one season, one probed episode and a live file, so a title
/// list shows it.
pub(crate) async fn playable_series(store: &Store, library: &Library, title: &str) -> Series {
    let series = series(store, library, title, 0).await;
    let season = season(store, &series, 1).await;
    let episode = episode(store, &season, 1, "Pilot").await;
    file_of(
        store,
        OWNER_EPISODE,
        &episode.id,
        library,
        &format!("{}.mkv", series.id),
        true,
    )
    .await;
    series
}

// --- rows a later step writes ------------------------------------------

/// Records one image of `kind` for an owner, replacing whatever that kind held,
/// as the metadata step's `ReplaceImages` does. The tests here only read them.
pub(crate) async fn insert_image(
    db: &dbtest::TestDb,
    owner_kind: &str,
    owner_id: &str,
    kind: &str,
    path: &str,
) -> String {
    db.query("DELETE FROM images WHERE owner_kind = ? AND owner_id = ? AND kind = ?")
        .bind(owner_kind)
        .bind(owner_id)
        .bind(kind)
        .execute(db.db())
        .await
        .expect("replace image");
    let id = format!("img-{owner_id}-{kind}");
    db.query(
        "INSERT INTO images (id, owner_kind, owner_id, kind, file_path, source_url, created_at) \
         VALUES (?, ?, ?, ?, ?, NULL, ?)",
    )
    .bind(id.clone())
    .bind(owner_kind)
    .bind(owner_id)
    .bind(kind)
    .bind(path)
    .bind(Timestamp::now().0)
    .execute(db.db())
    .await
    .expect("image");
    id
}

pub(crate) async fn insert_external_id(
    db: &dbtest::TestDb,
    owner_kind: &str,
    owner_id: &str,
    provider: &str,
    external_id: &str,
) {
    db.query(
        "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES (?, ?, ?, ?)",
    )
    .bind(owner_kind)
    .bind(owner_id)
    .bind(provider)
    .bind(external_id)
    .execute(db.db())
    .await
    .expect("external id");
}

pub(crate) async fn insert_movie_provider_data(
    db: &dbtest::TestDb,
    movie_id: &str,
    provider: &str,
    at: i64,
    payload: &str,
) {
    db.query(
        "INSERT INTO movie_provider_data (movie_id, provider, fetched_at, payload) VALUES (?, ?, ?, ?)",
    )
    .bind(movie_id)
    .bind(provider)
    .bind(at)
    .bind(payload)
    .execute(db.db())
    .await
    .expect("provider data");
}

pub(crate) async fn insert_watch_progress(db: &dbtest::TestDb, owner_kind: &str, owner_id: &str) {
    db.query(
        "INSERT INTO watch_progress \
         (user_id, owner_kind, owner_id, position_ms, duration_ms, watched, updated_at) \
         VALUES ('local', ?, ?, 1000, 5000, FALSE, 1)",
    )
    .bind(owner_kind)
    .bind(owner_id)
    .execute(db.db())
    .await
    .expect("watch progress");
}

/// A collection row plus the movies that belong to it.
pub(crate) async fn insert_collection(
    db: &dbtest::TestDb,
    id: &str,
    library_id: &str,
    provider_id: &str,
    name: &str,
    overview: &str,
) {
    db.query(
        "INSERT INTO collections (id, library_id, provider, provider_id, name, overview, created_at) \
         VALUES (?, ?, 'tmdb', ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(library_id)
    .bind(provider_id)
    .bind(name)
    .bind(overview)
    .bind(Timestamp::now().0)
    .execute(db.db())
    .await
    .expect("collection");
}

pub(crate) async fn link_collection(db: &dbtest::TestDb, movie_id: &str, collection_id: &str) {
    // The metadata step writes both columns: the link and the provider's name.
    db.query(
        "UPDATE movies SET collection_id = ?, \
         collection_name = (SELECT name FROM collections WHERE id = ?) WHERE id = ?",
    )
    .bind(collection_id)
    .bind(collection_id)
    .bind(movie_id)
    .execute(db.db())
    .await
    .expect("link");
}

/// Updates a movie's provider-derived fields the way the metadata step does.
pub(crate) async fn set_movie_fields(
    db: &dbtest::TestDb,
    movie_id: &str,
    release_date: &str,
    rating: Option<f64>,
    genres: &[&str],
    matched: bool,
) {
    let genres = serde_json::to_string(genres).expect("genres");
    let ratings = rating
        .map(|value| format!(r#"[{{"source":"tmdb","value":{value},"votes":10}}]"#))
        .unwrap_or_default();
    db.query(
        "UPDATE movies SET release_date = ?, ratings = ?, rating = ?, genres = ?, match_status = ? \
         WHERE id = ?",
    )
    .bind(if release_date.is_empty() {
        None
    } else {
        Some(release_date.to_string())
    })
    .bind(ratings)
    .bind(rating)
    .bind(genres)
    .bind(if matched { MATCH_MATCHED } else { MATCH_UNMATCHED })
    .bind(movie_id)
    .execute(db.db())
    .await
    .expect("movie fields");
}

/// Updates a series' provider-derived fields.
pub(crate) async fn set_series_fields(
    db: &dbtest::TestDb,
    series_id: &str,
    first_air_date: &str,
    rating: Option<f64>,
    genres: &[&str],
    matched: bool,
) {
    let genres = serde_json::to_string(genres).expect("genres");
    let ratings = rating
        .map(|value| format!(r#"[{{"source":"tmdb","value":{value},"votes":10}}]"#))
        .unwrap_or_default();
    db.query(
        "UPDATE series SET first_air_date = ?, ratings = ?, rating = ?, genres = ?, match_status = ? \
         WHERE id = ?",
    )
    .bind(if first_air_date.is_empty() {
        None
    } else {
        Some(first_air_date.to_string())
    })
    .bind(ratings)
    .bind(rating)
    .bind(genres)
    .bind(if matched { MATCH_MATCHED } else { MATCH_UNMATCHED })
    .bind(series_id)
    .execute(db.db())
    .await
    .expect("series fields");
}

// --- raw reads ---------------------------------------------------------

/// Sets a movie's match status, as the metadata step does.
pub(crate) async fn set_match_status(db: &dbtest::TestDb, movie_id: &str, status: &str) {
    db.query("UPDATE movies SET match_status = ? WHERE id = ?")
        .bind(status)
        .bind(movie_id)
        .execute(db.db())
        .await
        .expect("match status");
}

/// Sets a series' match status.
pub(crate) async fn set_series_match_status(db: &dbtest::TestDb, series_id: &str, status: &str) {
    db.query("UPDATE series SET match_status = ? WHERE id = ?")
        .bind(status)
        .bind(series_id)
        .execute(db.db())
        .await
        .expect("series match status");
}

/// Sets an episode's match status.
pub(crate) async fn set_episode_match_status(db: &dbtest::TestDb, id: &str, status: &str) {
    db.query("UPDATE episodes SET match_status = ? WHERE id = ?")
        .bind(status)
        .bind(id)
        .execute(db.db())
        .await
        .expect("episode match status");
}

pub(crate) async fn count(db: &dbtest::TestDb, sql: &str, args: &[db::Value]) -> i64 {
    let mut query = db.query(sql);
    for arg in args {
        query = query.bind(arg.clone());
    }
    let row = query
        .fetch_all(db.db())
        .await
        .expect("count")
        .into_iter()
        .next()
        .expect("one row");
    row.get::<i64>("n").expect("count value")
}

// --- HTTP harness ------------------------------------------------------

/// The HTTP surface the catalog routes offer, driven in process.
pub(crate) struct Env {
    pub(crate) store: Arc<Store>,
    pub(crate) db: dbtest::TestDb,
    pub(crate) data_dir: std::path::PathBuf,
    _dir: tempfile::TempDir,
    router: axum::routing::Router,
}

/// Serves the catalog routes over a fresh database and data directory.
pub(crate) async fn env() -> Env {
    env_with(None).await
}

/// Gives `store` a clock that moves one second per read, so rows created in
/// order sort by `added_at` without the tests sleeping.
fn install_tick_clock(store: &mut Store) {
    let ticks = Arc::new(AtomicI64::new(0));
    store.set_clock(Some(Arc::new(move || {
        1_700_000_000_000 + ticks.fetch_add(1, Ordering::SeqCst) * 1000
    })));
}

/// The three `Deps` the catalog routes need: a store, a database and a data
/// directory, named as Go's `env` did.
pub(crate) async fn browse_store() -> (Arc<Store>, dbtest::TestDb) {
    let db = dbtest::open_test_db().await;
    let mut store = Store::new(db.db().clone());
    install_tick_clock(&mut store);
    (Arc::new(store), db)
}

/// Serves the catalog routes with `access` deciding what a user may see. Go's
/// `titlesEnv` did the same with `X-User` naming the signed-in user.
pub(crate) async fn env_with(access: Option<Arc<dyn crate::platform::identity::Access>>) -> Env {
    let (store, db) = browse_store().await;
    let dir = tempfile::tempdir().expect("tempdir");
    // Nested so `../../outside.jpg` resolves next to the data directory, as in
    // the Go fixture.
    let data_dir = dir.path().join("x").join("data");
    std::fs::create_dir_all(&data_dir).expect("data dir");
    let mut mux = api::Mux::new();
    super::routes(
        &mut mux,
        Arc::clone(&store),
        access,
        &data_dir.to_string_lossy(),
    );
    let router = with_users(mux.router());
    Env {
        store,
        db,
        data_dir,
        _dir: dir,
        router,
    }
}

/// Puts the identity the `X-User` header names into the request extensions, as
/// the Go tests did with a context, and marks `X-Admin: 1` as an administrator.
/// The route gate reads it before any handler runs.
pub(crate) fn with_users(router: axum::routing::Router) -> axum::routing::Router {
    router.layer(axum::middleware::from_fn(
        |mut request: Request, next: Next| async move {
            if let Some(user) = request
                .headers()
                .get("X-User")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string)
            {
                let admin = request
                    .headers()
                    .get("X-Admin")
                    .map(|value| value == "1")
                    .unwrap_or(false);
                crate::platform::identity::with_user(
                    request.extensions_mut(),
                    crate::platform::identity::User {
                        id: user.clone(),
                        username: user.clone(),
                        display_name: user,
                        is_admin: admin,
                    },
                );
            }
            let response: Response = next.run(request).await;
            response
        },
    ))
}

impl Env {
    /// Writes a file below the data directory.
    pub(crate) fn write_file(&self, rel: &str, content: &[u8]) {
        let path = self.data_dir.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, content).expect("write");
    }

    pub(crate) async fn call(
        &self,
        method: Method,
        target: &str,
        user: Option<&str>,
        admin: bool,
        body: Option<&str>,
    ) -> Reply {
        let mut builder = Request::builder().method(method).uri(target);
        if let Some(user) = user {
            builder = builder.header("X-User", user);
            if admin {
                builder = builder.header("X-Admin", "1");
            }
        }
        if body.is_some() {
            builder = builder.header(http::header::CONTENT_TYPE, "application/json");
        }
        let mut request = builder
            .body(Body::from(body.unwrap_or_default().to_string()))
            .expect("request");
        // Go's `httptest.NewServer` connects over loopback, so every request
        // through this harness has a loopback peer.
        request
            .extensions_mut()
            .insert(axum::extract::connect_info::ConnectInfo(
                "127.0.0.1:5555".parse::<std::net::SocketAddr>().unwrap(),
            ));
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("response");
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec();
        Reply {
            status,
            headers,
            body,
        }
    }

    /// A request from a remote peer, for the loopback-only endpoints.
    pub(crate) async fn call_remote(
        &self,
        method: Method,
        target: &str,
        user: Option<&str>,
        body: Option<serde_json::Value>,
    ) -> Reply {
        let text = body.map(|value| value.to_string());
        let mut request = Request::builder()
            .method(method)
            .uri(target)
            .header("X-User", user.unwrap_or_default())
            .header("X-Admin", "1")
            .body(Body::from(text.unwrap_or_default()))
            .expect("request");
        request
            .extensions_mut()
            .insert(axum::extract::connect_info::ConnectInfo(
                "203.0.113.9:1234".parse::<std::net::SocketAddr>().unwrap(),
            ));
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("response");
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes()
            .to_vec();
        Reply {
            status,
            headers,
            body,
        }
    }

    /// A GET as the harness's signed-in user. The routes are `Level::User`, so
    /// every request the Go tests sent without an `X-User` still needs an
    /// identity here; `call` with `user: None` is the unauthenticated case.
    pub(crate) async fn get(&self, target: &str) -> Reply {
        self.call(Method::GET, target, Some("harness"), false, None)
            .await
    }

    pub(crate) async fn get_as(&self, user: &str, target: &str) -> Reply {
        self.call(Method::GET, target, Some(user), false, None)
            .await
    }

    pub(crate) async fn get_as_admin(&self, target: &str) -> Reply {
        self.call(Method::GET, target, Some("root"), true, None)
            .await
    }

    pub(crate) async fn request(
        &self,
        method: Method,
        target: &str,
        user: Option<&str>,
        body: Option<serde_json::Value>,
    ) -> Reply {
        let text = body.map(|value| value.to_string());
        self.call(method, target, user, false, text.as_deref())
            .await
    }
}

/// One response, with the accessors the Go tests used.
pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) headers: http::HeaderMap,
    pub(crate) body: Vec<u8>,
}

impl Reply {
    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    /// The body as JSON; `null` when it is empty or not JSON.
    pub(crate) fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }

    pub(crate) fn header(&self, name: http::header::HeaderName) -> String {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_string()
    }

    /// `error.code`, or `""`.
    pub(crate) fn error_code(&self) -> String {
        self.json()
            .get("error")
            .and_then(|error| error.get("code"))
            .and_then(|code| code.as_str())
            .unwrap_or("")
            .to_string()
    }

    /// The `title` of every item of a list response, in order.
    pub(crate) fn titles(&self) -> Vec<String> {
        self.json()
            .get("items")
            .and_then(|items| items.as_array())
            .map(|items| {
                items
                    .iter()
                    .map(|item| {
                        item.get("title")
                            .and_then(|title| title.as_str())
                            .unwrap_or_default()
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn item_count(&self) -> usize {
        self.json()
            .get("items")
            .and_then(|items| items.as_array())
            .map(|items| items.len())
            .unwrap_or(0)
    }

    pub(crate) fn next_cursor(&self) -> Option<String> {
        self.json()
            .get("next_cursor")
            .and_then(|cursor| cursor.as_str())
            .map(str::to_string)
    }
}
