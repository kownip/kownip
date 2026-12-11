//! `internal/catalog/browse` tests, ported one for one. The Go tests drove the
//! handlers through `httptest`; these drive the same routes in process.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use http::Method;

use super::*;
use moss_platform::identity;
use moss_platform::timestamp::Timestamp;

/// Lists the libraries each user may see, as Go's `fixedAccess`.
#[derive(Clone, Default)]
struct FixedAccess(Arc<Mutex<HashMap<String, Vec<String>>>>);

impl FixedAccess {
    fn set(&self, user: &str, libraries: Vec<String>) {
        self.0
            .lock()
            .expect("access lock")
            .insert(user.to_string(), libraries);
    }
}

#[async_trait::async_trait]
impl identity::Access for FixedAccess {
    async fn libraries(&self, user_id: &str) -> std::result::Result<Vec<String>, identity::Error> {
        Ok(self
            .0
            .lock()
            .expect("access lock")
            .get(user_id)
            .cloned()
            .unwrap_or_default())
    }
}

fn base64_url(raw: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

/// Percent-encodes a query value the way Go's `url.Values.Encode` does, so a
/// literal '%' reaches the handler as data and not as a broken escape.
fn encode(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// A movies library named "Films" with a root no response may leak.
async fn films(store: &Store) -> Library {
    let mut library = Library {
        name: "Films".to_string(),
        kind: KIND_MOVIES.to_string(),
        root_path: "/secret/library/root".to_string(),
        ..Library::default()
    };
    store.create_library(&mut library).await.expect("library");
    library
}

async fn shows(store: &Store) -> Library {
    let mut library = Library {
        name: "Shows".to_string(),
        kind: KIND_SHOWS.to_string(),
        root_path: "/secret/shows/root".to_string(),
        ..Library::default()
    };
    store.create_library(&mut library).await.expect("library");
    library
}

/// Adds the users the tests sign in as; shortcuts belong to a user row.
async fn insert_user(db: &moss_platform::db::dbtest::TestDb, id: &str) {
    let now = Timestamp::now().0;
    db.query(
        "INSERT INTO users (id, username, display_name, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(id)
    .bind(id)
    .bind(now)
    .bind(now)
    .execute(db.db())
    .await
    .expect("user");
}

// --- titles ------------------------------------------------------------

/// Alpha, Bravo and Charlie (movies) and Delta (a series), added in that order:
/// Alpha and Bravo to films A, Charlie to films B, Delta to shows.
async fn seed_titles(env: &Env) -> (Library, Library, Library) {
    let films = films(&env.store).await;
    let films_b = library_named(&env.store, "Films B", KIND_MOVIES).await;
    let shows = shows(&env.store).await;
    let add_movie = |store: Arc<Store>, library: Library, title: &'static str| async move {
        let movie = super::movie(&store, &library, title, 0).await;
        super::file(&store, &library, &movie, &format!("{title}.mkv")).await;
    };
    add_movie(Arc::clone(&env.store), films.clone(), "Alpha").await;
    add_movie(Arc::clone(&env.store), films.clone(), "Bravo").await;
    add_movie(Arc::clone(&env.store), films_b.clone(), "Charlie").await;
    playable_series(&env.store, &shows, "Delta").await;
    (films, films_b, shows)
}

#[tokio::test]
async fn titles_across_libraries_default_to_newest_added() {
    let env = env().await;
    let (films, films_b, shows) = seed_titles(&env).await;

    let reply = env.get("/api/v1/titles").await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.titles(), vec!["Delta", "Charlie", "Bravo", "Alpha"]);
    assert_eq!(reply.json()["has_more"], false);
    assert!(reply.json()["next_cursor"].is_null());
    let items = reply.json()["items"].clone();
    let items = items.as_array().expect("items");
    assert_eq!(items[0]["kind"], "series");
    assert_eq!(items[0]["library_id"], shows.id);
    assert_eq!(items[1]["library_id"], films_b.id);
    assert_eq!(items[3]["library_id"], films.id);
}

#[tokio::test]
async fn titles_pages_with_has_more() {
    let env = env().await;
    seed_titles(&env).await;

    let reply = env.get("/api/v1/titles?limit=2&sort=title").await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.titles(), vec!["Alpha", "Bravo"]);
    assert_eq!(reply.json()["has_more"], true);
    let cursor = reply.next_cursor().expect("cursor");

    let reply = env
        .get(&format!(
            "/api/v1/titles?limit=2&sort=title&cursor={cursor}"
        ))
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.titles(), vec!["Charlie", "Delta"]);
    assert_eq!(reply.json()["has_more"], false);
    assert!(reply.json()["next_cursor"].is_null());
}

/// Both episode sorts are accepted on both lists, and their cursors page.
#[tokio::test]
async fn titles_accept_the_episode_sorts() {
    let env = env().await;
    let (_, _, shows) = seed_titles(&env).await;

    let reply = env
        .get("/api/v1/titles?limit=2&sort=episode_added_desc")
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.titles(), vec!["Delta", "Charlie"]);
    let cursor = reply.next_cursor().expect("cursor");
    let reply = env
        .get(&format!(
            "/api/v1/titles?limit=2&sort=episode_added_desc&cursor={cursor}"
        ))
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.titles(), vec!["Bravo", "Alpha"]);

    let reply = env
        .get(&format!(
            "/api/v1/libraries/{}/titles?sort=episode_aired_desc",
            shows.id
        ))
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.titles(), vec!["Delta"]);
}

#[tokio::test]
async fn titles_sort_and_filter_errors() {
    let env = env().await;
    let (films, _, _) = seed_titles(&env).await;

    let cases = [
        ("/api/v1/titles?sort=popularity", "invalid_sort"),
        ("/api/v1/titles?kind=album", "invalid_kind"),
        ("/api/v1/titles?year=20x5", "invalid_year"),
        ("/api/v1/titles?library_id=", "invalid_library_id"),
        ("/api/v1/titles?limit=0", "invalid_limit"),
        ("/api/v1/titles?cursor=%%%", "invalid_query_string"),
        ("/api/v1/titles?cursor=bogus", "invalid_cursor"),
        ("/api/v1/titles?requested=bogus", "invalid_query"),
    ];
    for (target, code) in cases {
        let reply = env.get(target).await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, code),
            "{target}: {}",
            reply.text()
        );
    }
    let reply = env
        .get(&format!(
            "/api/v1/libraries/{}/titles?sort=popularity",
            films.id
        ))
        .await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (400, "invalid_sort")
    );

    // A cursor made for one sort does not page another.
    let first = env.get("/api/v1/titles?limit=1&sort=title").await;
    let cursor = first.next_cursor().expect("cursor");
    let reply = env
        .get(&format!("/api/v1/titles?sort=added_desc&cursor={cursor}"))
        .await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (400, "invalid_cursor"),
        "{}",
        reply.text()
    );
}

#[tokio::test]
async fn titles_filters_narrow_the_sorted_list() {
    let env = env().await;
    let (films, films_b, shows) = seed_titles(&env).await;

    let cases: Vec<(String, Vec<&str>)> = vec![
        (
            "/api/v1/titles?kind=movie&sort=title".to_string(),
            vec!["Alpha", "Bravo", "Charlie"],
        ),
        ("/api/v1/titles?kind=series".to_string(), vec!["Delta"]),
        (
            format!("/api/v1/titles?library_id={}&sort=title", films.id),
            vec!["Alpha", "Bravo"],
        ),
        (
            format!(
                "/api/v1/titles?library_id={}&library_id={}&sort=title",
                films.id, films_b.id
            ),
            vec!["Alpha", "Bravo", "Charlie"],
        ),
        (
            format!("/api/v1/titles?library_id={}&kind=movie", shows.id),
            vec![],
        ),
        ("/api/v1/titles?year=2099".to_string(), vec![]),
    ];
    for (target, want) in cases {
        let reply = env.get(&target).await;
        assert_eq!(reply.status, 200, "{target}: {}", reply.text());
        assert_eq!(reply.titles(), want, "{target}");
    }
}

#[tokio::test]
async fn titles_access_is_applied_before_the_page() {
    let access = FixedAccess::default();
    let env = env_with(Some(Arc::new(access.clone()))).await;
    let (films, films_b, shows) = seed_titles(&env).await;
    access.set("u1", vec![films.id.clone()]);
    access.set("u2", vec![shows.id.clone(), films_b.id.clone()]);

    // u1 sees films A only, so a page of one never hands back a hidden title.
    let mut seen: Vec<String> = Vec::new();
    let mut target = "/api/v1/titles?limit=1&sort=title".to_string();
    for _ in 0..5 {
        let reply = env.get_as("u1", &target).await;
        assert_eq!(reply.status, 200, "{}", reply.text());
        seen.extend(reply.titles());
        if reply.json()["has_more"] != true {
            break;
        }
        let cursor = reply.next_cursor().expect("cursor");
        target = format!("/api/v1/titles?limit=1&sort=title&cursor={cursor}");
    }
    assert_eq!(seen, vec!["Alpha", "Bravo"]);

    // A filter for a library the user cannot see matches nothing.
    let reply = env
        .get_as("u1", &format!("/api/v1/titles?library_id={}", films_b.id))
        .await;
    assert!(reply.titles().is_empty(), "u1 filtered to films B");

    // Two libraries the user can see, one of them the filter.
    let reply = env
        .get_as(
            "u2",
            &format!(
                "/api/v1/titles?sort=title&library_id={}&library_id={}",
                shows.id, films.id
            ),
        )
        .await;
    assert_eq!(reply.titles(), vec!["Delta"]);
    // No signed-in user is refused before the handler (Go's handler answered an
    // empty list; the route gate answers 401, which is what the real server
    // does for a user route).
    let reply = env
        .call(Method::GET, "/api/v1/titles", None, false, None)
        .await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (401, "unauthenticated")
    );
    // A library list for a hidden library answers as if it did not exist.
    let reply = env
        .get_as("u1", &format!("/api/v1/libraries/{}/titles", films_b.id))
        .await;
    assert_eq!(reply.status, 404);
}

#[tokio::test]
async fn library_titles_take_the_sort_parameter() {
    let env = env().await;
    let (films, _, shows) = seed_titles(&env).await;

    let reply = env
        .get(&format!("/api/v1/libraries/{}/titles", films.id))
        .await;
    assert_eq!(reply.titles(), vec!["Alpha", "Bravo"], "default sort");
    let reply = env
        .get(&format!(
            "/api/v1/libraries/{}/titles?sort=added_desc",
            films.id
        ))
        .await;
    assert_eq!(reply.titles(), vec!["Bravo", "Alpha"]);
    let reply = env
        .get(&format!(
            "/api/v1/libraries/{}/titles?sort=added_desc",
            shows.id
        ))
        .await;
    assert_eq!(reply.titles(), vec!["Delta"]);
    // The per-library list has has_more too.
    let reply = env
        .get(&format!(
            "/api/v1/libraries/{}/titles?limit=1&sort=added_desc",
            films.id
        ))
        .await;
    assert_eq!(reply.json()["has_more"], true);
    assert!(reply.next_cursor().is_some());
}

// --- movies list -------------------------------------------------------

#[tokio::test]
async fn list_movies_pagination() {
    let env = env().await;
    let library = films(&env.store).await;

    let titles = [
        r#"Le "Fabuleux" Destin d'Amélie"#,
        r#"Le "Fabuleux" Destin d'Amélie"#,
        "Alien",
        "Arrival",
        "Brazil",
        "Dune",
        "Up",
        "Zodiac",
    ];
    let mut keys: Vec<(String, String, String)> = Vec::new();
    for (i, title) in titles.iter().enumerate() {
        let movie = super::movie(&env.store, &library, title, 0).await;
        super::file(
            &env.store,
            &library,
            &movie,
            &format!("film-{}.mkv", (b'a' + i as u8) as char),
        )
        .await;
        keys.push((
            movie.sort_title.clone(),
            movie.id.clone(),
            movie.title.clone(),
        ));
    }
    keys.sort();

    let mut got = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..titles.len() {
        let target = match &cursor {
            None => format!("/api/v1/libraries/{}/titles?limit=2", library.id),
            Some(cursor) => format!(
                "/api/v1/libraries/{}/titles?limit=2&cursor={cursor}",
                library.id
            ),
        };
        let reply = env.get(&target).await;
        assert_eq!(reply.status, 200, "{}", reply.text());
        let items = reply.json()["items"].clone();
        for item in items.as_array().expect("items") {
            got.push(item["title"].as_str().expect("title").to_string());
            assert!(
                item["genres"].is_array(),
                "genres is null: {}",
                reply.text()
            );
        }
        match reply.next_cursor() {
            None => break,
            Some(next) => cursor = Some(next),
        }
    }
    let want: Vec<String> = keys.into_iter().map(|(_, _, title)| title).collect();
    assert_eq!(got, want);
}

#[tokio::test]
async fn list_movies_item_shape() {
    let env = env().await;
    let library = films(&env.store).await;

    let mut full = Movie {
        library_id: library.id.clone(),
        title: "Dune".to_string(),
        sort_title: "dune".to_string(),
        year: 2021,
        runtime_s: 9300,
        content_rating: "PG-13".to_string(),
        genres: vec!["Science Fiction".to_string()],
        ..Movie::default()
    };
    env.store.create_movie(&mut full).await.expect("movie");
    let mut file = super::file(&env.store, &library, &full, "dune.mkv").await;
    file.probed_at = Timestamp(2_000);
    env.store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("probed");
    insert_image(
        &env.db,
        OWNER_MOVIE,
        &full.id,
        IMAGE_POSTER,
        "images/dune/poster.jpg",
    )
    .await;
    let sparse = super::movie(&env.store, &library, "Sparse", 0).await;
    super::file(&env.store, &library, &sparse, "sparse.mkv").await;

    let reply = env
        .get(&format!("/api/v1/libraries/{}/titles", library.id))
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let items = reply.json()["items"].clone();
    let items = items.as_array().expect("items");
    assert_eq!(items.len(), 2);
    let by_title: HashMap<&str, &serde_json::Value> = items
        .iter()
        .map(|item| (item["title"].as_str().unwrap_or_default(), item))
        .collect();
    let got = by_title["Dune"];
    assert_eq!(got["id"], full.id);
    assert_eq!(got["year"], 2021);
    assert_eq!(got["runtime_s"], 9300);
    assert_eq!(got["content_rating"], "PG-13");
    assert_eq!(got["playable"], true);
    assert_eq!(
        got["poster_url"],
        format!("/images/movies/{}/poster", full.id)
    );
    assert_eq!(got["genres"].as_array().expect("genres").len(), 1);
    assert!(got["added_at"].as_str().is_some_and(|s| !s.is_empty()));

    // Absent values are omitted, not sent as zeros.
    let sparse = by_title["Sparse"];
    for key in ["year", "runtime_s", "content_rating", "poster_url"] {
        assert!(
            sparse.get(key).is_none(),
            "sparse item sends {key:?}: {}",
            reply.text()
        );
    }
    assert_eq!(sparse["genres"], serde_json::json!([]));
    assert_eq!(sparse["playable"], false);
}

#[tokio::test]
async fn list_movies_limit() {
    let env = env().await;
    let library = films(&env.store).await;
    let movie = super::movie(&env.store, &library, "Only", 0).await;
    super::file(&env.store, &library, &movie, "only.mkv").await;

    let cases = [
        ("", 200, ""),
        ("1", 200, ""),
        ("200", 200, ""),
        ("0", 400, "invalid_limit"),
        ("-1", 400, "invalid_limit"),
        ("201", 400, "invalid_limit"),
        ("abc", 400, "invalid_limit"),
    ];
    for (limit, status, code) in cases {
        let target = if limit.is_empty() {
            format!("/api/v1/libraries/{}/titles", library.id)
        } else {
            format!("/api/v1/libraries/{}/titles?limit={limit}", library.id)
        };
        let reply = env.get(&target).await;
        assert_eq!(reply.status, status, "limit {limit:?}: {}", reply.text());
        if !code.is_empty() {
            assert_eq!(reply.error_code(), code, "limit {limit:?}");
        }
    }
}

#[tokio::test]
async fn list_movies_invalid_cursor() {
    let env = env().await;
    let library = films(&env.store).await;
    for cursor in [
        "%%%",
        &base64_url("not json"),
        &base64_url("[1,2]"),
        &base64_url(r#"{"sort_title":1}"#),
    ] {
        let reply = env
            .get(&format!(
                "/api/v1/libraries/{}/titles?cursor={}",
                library.id,
                encode(cursor)
            ))
            .await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, "invalid_cursor"),
            "cursor {cursor:?}: {}",
            reply.text()
        );
    }
}

#[tokio::test]
async fn list_movies_search() {
    let env = env().await;
    let library = films(&env.store).await;
    for title in ["The Dark Knight", "Arrival", "100% Wolf", "1000 Places"] {
        let movie = super::movie(&env.store, &library, title, 0).await;
        super::file(&env.store, &library, &movie, &format!("{}.mkv", movie.id)).await;
    }

    let cases: [(&str, Vec<&str>); 5] = [
        ("dark", vec!["The Dark Knight"]),
        ("DARK", vec!["The Dark Knight"]),
        ("100%", vec!["100% Wolf"]),
        ("arr", vec!["Arrival"]),
        ("nothing", vec![]),
    ];
    for (query, want) in cases {
        let reply = env
            .get(&format!(
                "/api/v1/libraries/{}/titles?q={}",
                library.id,
                encode(query)
            ))
            .await;
        assert_eq!(reply.status, 200, "q={query}: {}", reply.text());
        let mut got = reply.titles();
        got.sort();
        let mut want: Vec<String> = want.into_iter().map(str::to_string).collect();
        want.sort();
        assert_eq!(got, want, "q={query}");
    }

    let long = "x".repeat(201);
    let reply = env
        .get(&format!("/api/v1/libraries/{}/titles?q={long}", library.id))
        .await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (400, "invalid_query")
    );
    let ok = "x".repeat(200);
    let reply = env
        .get(&format!("/api/v1/libraries/{}/titles?q={ok}", library.id))
        .await;
    assert_eq!(reply.status, 200, "a 200-character q");
}

#[tokio::test]
async fn list_movies_empty_and_unknown_library() {
    let env = env().await;
    let library = films(&env.store).await;

    let reply = env
        .get(&format!("/api/v1/libraries/{}/titles", library.id))
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.item_count(), 0);
    assert!(reply.next_cursor().is_none());
    let text = reply.text();
    assert!(text.contains(r#""items":[]"#), "{text}");
    assert!(text.contains(r#""next_cursor":null"#), "{text}");

    let reply = env.get("/api/v1/libraries/no-such-library/titles").await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (404, "not_found")
    );
}

#[tokio::test]
async fn list_movies_malformed_query_string() {
    // A raw, malformed query string must be refused, not ignored (Go's
    // URL.Query() would drop it and serve the unfiltered first page).
    let env = env().await;
    let library = films(&env.store).await;
    let movie = super::movie(&env.store, &library, "Dune", 0).await;
    super::file(&env.store, &library, &movie, "Dune.mkv").await;
    for query in ["cursor=%%%", "limit=1&q=%zz", "q=%"] {
        let reply = env
            .get(&format!("/api/v1/libraries/{}/titles?{query}", library.id))
            .await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, "invalid_query_string"),
            "?{query}: {}",
            reply.text()
        );
    }
}

// --- movie detail ------------------------------------------------------

#[tokio::test]
async fn movie_detail() {
    let env = env().await;
    let library = films(&env.store).await;
    let mut movie = Movie {
        library_id: library.id.clone(),
        title: "Dune".to_string(),
        sort_title: "dune".to_string(),
        year: 2021,
        original_title: "Dune: Part One".to_string(),
        original_language: "en".to_string(),
        release_date: "2021-10-22".to_string(),
        runtime_s: 9300,
        status: "Released".to_string(),
        overview: "Spice.".to_string(),
        tagline: "Long live the fighters.".to_string(),
        homepage: "https://example.com/dune".to_string(),
        content_rating: "PG-13".to_string(),
        adult: true,
        ratings: r#"[{"source":"tmdb","value":8.1,"votes":1234}]"#.to_string(),
        genres: vec!["Science Fiction".to_string()],
        keywords: vec!["spice".to_string()],
        production_companies: vec!["Legendary".to_string()],
        production_countries: vec!["US".to_string()],
        spoken_languages: vec!["en".to_string()],
        collection_name: "Dune Collection".to_string(),
        metadata_updated_at: Timestamp(1_700_000_000_000),
        ..Movie::default()
    };
    env.store.create_movie(&mut movie).await.expect("movie");
    set_match_status(&env.db, &movie.id, MATCH_MANUAL).await;
    insert_external_id(&env.db, OWNER_MOVIE, &movie.id, "tmdb", "438631").await;
    insert_external_id(&env.db, OWNER_MOVIE, &movie.id, "imdb", "tt1160419").await;

    env.write_file(&format!("images/{}/poster.jpg", movie.id), b"poster");
    env.write_file(&format!("images/{}/backdrop.png", movie.id), b"backdrop");
    insert_image(
        &env.db,
        OWNER_MOVIE,
        &movie.id,
        IMAGE_POSTER,
        &format!("images/{}/poster.jpg", movie.id),
    )
    .await;
    insert_image(
        &env.db,
        OWNER_MOVIE,
        &movie.id,
        IMAGE_BACKDROP,
        &format!("images/{}/backdrop.png", movie.id),
    )
    .await;
    env.write_file(&format!("images/{}/logo.png", movie.id), b"logo");
    insert_image(
        &env.db,
        OWNER_MOVIE,
        &movie.id,
        IMAGE_LOGO,
        &format!("images/{}/logo.png", movie.id),
    )
    .await;

    let mut live = VideoFile {
        owner_kind: OWNER_MOVIE.to_string(),
        owner_id: movie.id.clone(),
        library_id: library.id.clone(),
        rel_path: "secret/dune-4k.mkv".to_string(),
        size: 12345,
        mtime: Timestamp(1_000),
        version: "v1".to_string(),
        edition: "4K".to_string(),
        container: "matroska".to_string(),
        duration_ms: 9_000_000,
        probed_at: Timestamp(2_000),
        ..VideoFile::default()
    };
    let mut tracks = vec![
        Track {
            r#type: "video".to_string(),
            number: 1,
            codec: "hevc".to_string(),
            default: true,
            width: 3840,
            height: 2160,
            ..Track::default()
        },
        Track {
            r#type: "audio".to_string(),
            number: 2,
            codec: "eac3".to_string(),
            language: "eng".to_string(),
            title: "Surround".to_string(),
            channels: 6,
            ..Track::default()
        },
    ];
    env.store
        .save_video_file(&mut live, &mut tracks)
        .await
        .expect("file");
    let mut old = VideoFile {
        owner_kind: OWNER_MOVIE.to_string(),
        owner_id: movie.id.clone(),
        library_id: library.id.clone(),
        rel_path: "secret/dune-1080p.mkv".to_string(),
        size: 999,
        mtime: Timestamp(1_000),
        version: "v1".to_string(),
        ..VideoFile::default()
    };
    env.store
        .save_video_file(&mut old, &mut [])
        .await
        .expect("old file");
    env.store
        .mark_file_removed(&old.id, Timestamp(3_000))
        .await
        .expect("remove");

    let reply = env.get(&format!("/api/v1/movies/{}", movie.id)).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let got = reply.json();
    assert_eq!(got["id"], movie.id);
    assert_eq!(got["library_id"], library.id);
    assert_eq!(got["title"], "Dune");
    assert_eq!(got["original_title"], "Dune: Part One");
    assert_eq!(got["original_language"], "en");
    assert_eq!(got["year"], 2021);
    assert_eq!(got["release_date"], "2021-10-22");
    assert_eq!(got["runtime_s"], 9300);
    assert_eq!(got["status"], "Released");
    assert_eq!(got["overview"], "Spice.");
    assert_eq!(got["tagline"], "Long live the fighters.");
    assert_eq!(got["homepage"], "https://example.com/dune");
    assert_eq!(got["content_rating"], "PG-13");
    assert_eq!(got["adult"], true);
    assert_eq!(got["collection_name"], "Dune Collection");
    assert_eq!(got["match_status"], MATCH_MANUAL);
    assert_eq!(
        got["ratings"],
        serde_json::json!([{"source":"tmdb","value":8.1,"votes":1234}])
    );
    for list in [
        "genres",
        "keywords",
        "production_companies",
        "production_countries",
        "spoken_languages",
    ] {
        assert_eq!(got[list].as_array().expect(list).len(), 1, "{list}");
    }
    assert_eq!(got["external_ids"]["tmdb"], "438631");
    assert_eq!(got["external_ids"]["imdb"], "tt1160419");
    assert_eq!(got["external_ids"].as_object().expect("ids").len(), 2);
    assert_eq!(
        got["poster_url"],
        format!("/images/movies/{}/poster", movie.id)
    );
    assert_eq!(
        got["backdrop_url"],
        format!("/images/movies/{}/backdrop", movie.id)
    );
    assert_eq!(got["logo_url"], format!("/images/movies/{}/logo", movie.id));
    let logo = env.get(&format!("/images/movies/{}/logo", movie.id)).await;
    assert_eq!((logo.status, logo.text().as_str()), (200, "logo"));
    assert_eq!(got["metadata_updated_at"], "2023-11-14T22:13:20Z");
    assert!(got["added_at"].as_str().is_some_and(|s| !s.is_empty()));

    let files = got["files"].as_array().expect("files");
    assert_eq!(files.len(), 1, "want the live file only");
    let file = &files[0];
    assert_eq!(file["id"], live.id);
    assert_eq!(file["edition"], "4K");
    assert_eq!(file["container"], "matroska");
    assert_eq!(file["duration_ms"], 9_000_000);
    assert_eq!(file["size"], 12345);
    assert_eq!(file["playable"], true);
    let tracks = file["tracks"].as_array().expect("tracks");
    assert_eq!(tracks.len(), 2);
    let by_type: HashMap<&str, &serde_json::Value> = tracks
        .iter()
        .map(|track| (track["type"].as_str().unwrap_or_default(), track))
        .collect();
    let video = by_type["video"];
    assert_eq!(video["number"], 1);
    assert_eq!(video["codec"], "hevc");
    assert_eq!(video["default"], true);
    assert_eq!(video["width"], 3840);
    assert_eq!(video["height"], 2160);
    let audio = by_type["audio"];
    assert_eq!(audio["number"], 2);
    assert_eq!(audio["codec"], "eac3");
    assert_eq!(audio["language"], "eng");
    assert_eq!(audio["title"], "Surround");
    assert_eq!(audio["channels"], 6);
    assert_eq!(audio["default"], false);
    assert_eq!(audio["forced"], false);

    // Every documented field is present; lists are [] and no path leaks.
    for key in [
        "id",
        "library_id",
        "title",
        "original_title",
        "original_language",
        "year",
        "release_date",
        "runtime_s",
        "status",
        "overview",
        "tagline",
        "homepage",
        "content_rating",
        "adult",
        "ratings",
        "genres",
        "keywords",
        "production_companies",
        "production_countries",
        "spoken_languages",
        "collection_name",
        "match_status",
        "external_ids",
        "poster_url",
        "backdrop_url",
        "added_at",
        "metadata_updated_at",
        "files",
    ] {
        assert!(got.get(key).is_some(), "detail is missing {key:?}");
    }
    for key in [
        "ratings",
        "genres",
        "keywords",
        "production_companies",
        "production_countries",
        "spoken_languages",
        "files",
    ] {
        assert!(!got[key].is_null(), "{key} is null");
    }
    let text = reply.text();
    for leak in [
        "rel_path",
        "secret/dune",
        library.root_path.as_str(),
        r#""version""#,
        r#""media_info""#,
        r#""mtime"#,
    ] {
        assert!(!text.contains(leak), "detail leaks {leak:?}: {text}");
    }
    // Boolean track flags are always present, even when false.
    for track in tracks {
        for key in ["type", "number", "default", "forced"] {
            assert!(track.get(key).is_some(), "track is missing {key:?}");
        }
    }
}

#[tokio::test]
async fn movie_detail_empty_lists_and_omitted_fields() {
    let env = env().await;
    let library = films(&env.store).await;
    let movie = super::movie(&env.store, &library, "Bare", 0).await;

    let reply = env.get(&format!("/api/v1/movies/{}", movie.id)).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let text = reply.text();
    for list in [
        "ratings",
        "genres",
        "keywords",
        "production_companies",
        "production_countries",
        "spoken_languages",
        "files",
    ] {
        assert!(
            text.contains(&format!(r#""{list}":[]"#)),
            "{list} is not []: {text}"
        );
    }
    assert!(
        text.contains(r#""external_ids":{}"#),
        "external_ids: {text}"
    );
    for omitted in ["poster_url", "backdrop_url", "metadata_updated_at"] {
        assert!(
            !text.contains(&format!(r#""{omitted}""#)),
            "{omitted} is present: {text}"
        );
    }
}

#[tokio::test]
async fn movie_detail_not_found() {
    let env = env().await;
    let reply = env.get("/api/v1/movies/no-such-movie").await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (404, "not_found")
    );
}

// --- images ------------------------------------------------------------

#[tokio::test]
async fn serve_image() {
    let env = env().await;
    let outside = env
        .data_dir
        .parent()
        .and_then(|x| x.parent())
        .expect("data dir parent")
        .join("outside.jpg");
    std::fs::write(&outside, b"outside").expect("outside file");

    // Bytes and headers.
    let library = films(&env.store).await;
    let movie = super::movie(&env.store, &library, "Poster", 0).await;
    env.write_file(&format!("images/{}/poster.jpg", movie.id), b"poster bytes");
    let image_id = insert_image(
        &env.db,
        OWNER_MOVIE,
        &movie.id,
        IMAGE_POSTER,
        &format!("images/{}/poster.jpg", movie.id),
    )
    .await;
    let target = format!("/images/movies/{}/poster", movie.id);
    let reply = env.get(&target).await;
    assert_eq!((reply.status, reply.text().as_str()), (200, "poster bytes"));
    assert_eq!(reply.header(http::header::CONTENT_TYPE), "image/jpeg");
    assert_eq!(reply.header(http::header::ETAG), format!("\"{image_id}\""));
    assert_eq!(
        reply.header(http::header::CACHE_CONTROL),
        "private, max-age=3600"
    );

    let conditional = env.get(&target).await;
    assert_eq!(conditional.status, 200);
    let etag = conditional.header(http::header::ETAG);
    let request = http::Request::builder()
        .method(Method::GET)
        .uri(&target)
        .header("X-User", "harness")
        .header(http::header::IF_NONE_MATCH, etag)
        .body(axum::body::Body::empty())
        .expect("request");
    let response = env.router.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), 304);
    assert!(response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .is_empty());

    let head = env
        .call(Method::HEAD, &target, Some("harness"), false, None)
        .await;
    assert_eq!(head.status, 200, "HEAD");
    assert!(head.body.is_empty(), "HEAD carries no body");

    // Content types.
    let library = films(&env.store).await;
    for (extension, want) in [
        (".jpg", "image/jpeg"),
        (".jpeg", "image/jpeg"),
        (".png", "image/png"),
        (".webp", "image/webp"),
    ] {
        let movie = super::movie(&env.store, &library, &format!("Type {extension}"), 0).await;
        let rel = format!("images/{}/poster{extension}", movie.id);
        env.write_file(&rel, b"bytes");
        insert_image(&env.db, OWNER_MOVIE, &movie.id, IMAGE_POSTER, &rel).await;
        let reply = env
            .get(&format!("/images/movies/{}/poster", movie.id))
            .await;
        assert_eq!(
            (
                reply.status,
                reply.header(http::header::CONTENT_TYPE).as_str()
            ),
            (200, want),
            "{extension}"
        );
    }

    // Absent backdrop.
    let library = films(&env.store).await;
    let movie = super::movie(&env.store, &library, "No Backdrop", 0).await;
    let reply = env
        .get(&format!("/images/movies/{}/backdrop", movie.id))
        .await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (404, "not_found")
    );

    // Unsafe and missing paths.
    let library = films(&env.store).await;
    // ../../outside.jpg exists, but is outside the data directory.
    let movie = super::movie(&env.store, &library, "Relative Escape", 0).await;
    insert_image(
        &env.db,
        OWNER_MOVIE,
        &movie.id,
        IMAGE_POSTER,
        "../../outside.jpg",
    )
    .await;
    let reply = env
        .get(&format!("/images/movies/{}/poster", movie.id))
        .await;
    assert_eq!(reply.status, 404, "relative escape: {}", reply.text());

    // An absolute path is not local either, even when the file exists.
    let movie = super::movie(&env.store, &library, "Absolute Escape", 0).await;
    let absolute = std::fs::canonicalize(&outside).expect("canonical");
    insert_image(
        &env.db,
        OWNER_MOVIE,
        &movie.id,
        IMAGE_POSTER,
        &absolute.to_string_lossy(),
    )
    .await;
    let reply = env
        .get(&format!("/images/movies/{}/poster", movie.id))
        .await;
    assert_eq!(reply.status, 404, "absolute escape: {}", reply.text());

    // The record exists but the file does not.
    let movie = super::movie(&env.store, &library, "Missing File", 0).await;
    insert_image(
        &env.db,
        OWNER_MOVIE,
        &movie.id,
        IMAGE_POSTER,
        &format!("images/{}/poster.jpg", movie.id),
    )
    .await;
    let reply = env
        .get(&format!("/images/movies/{}/poster", movie.id))
        .await;
    assert_eq!(reply.status, 404, "missing file: {}", reply.text());

    // An unsupported extension is refused even when the file exists.
    let movie = super::movie(&env.store, &library, "Unsupported", 0).await;
    env.write_file(&format!("images/{}/poster.gif", movie.id), b"gif");
    insert_image(
        &env.db,
        OWNER_MOVIE,
        &movie.id,
        IMAGE_POSTER,
        &format!("images/{}/poster.gif", movie.id),
    )
    .await;
    let reply = env
        .get(&format!("/images/movies/{}/poster", movie.id))
        .await;
    assert_eq!(reply.status, 404, "unsupported extension: {}", reply.text());
}

// --- image sizes -------------------------------------------------------

use crate::image_sizes::testing::{jpeg, png_with_alpha};

/// A movie whose `kind` image is `bytes` at `rel`; returns the movie id, the
/// image id and the route.
async fn movie_image(
    env: &Env,
    title: &str,
    kind: &str,
    file: &str,
    bytes: &[u8],
) -> (String, String, String) {
    let library = films(&env.store).await;
    let movie = super::movie(&env.store, &library, title, 0).await;
    let rel = format!("images/{}/{file}", movie.id);
    env.write_file(&rel, bytes);
    let image_id = insert_image(&env.db, OWNER_MOVIE, &movie.id, kind, &rel).await;
    let route = format!("/images/movies/{}/{kind}", movie.id);
    (movie.id, image_id, route)
}

fn size_of(reply: &Reply) -> (u32, u32) {
    let image = image::load_from_memory(&reply.body).expect("decode");
    (image.width(), image.height())
}

#[tokio::test]
async fn image_width_snaps_up() {
    let env = env().await;
    let original = jpeg(2400, 1200);
    let (_, image_id, route) =
        movie_image(&env, "Wide", IMAGE_BACKDROP, "backdrop.jpg", &original).await;
    for (w, want) in [("1", 320), ("320", 320), ("700", 960), ("1920", 1920)] {
        let reply = env.get(&format!("{route}?w={w}")).await;
        assert_eq!(reply.status, 200, "w={w}: {}", reply.text());
        assert_eq!(reply.header(http::header::CONTENT_TYPE), "image/jpeg");
        assert_eq!(size_of(&reply), (want, want / 2), "w={w}");
        assert_eq!(
            reply.header(http::header::ETAG),
            format!("\"{image_id}-w{want}\"")
        );
    }
    // Above the largest width, and without `w`: the original bytes.
    for target in [format!("{route}?w=5000"), route.clone()] {
        let reply = env.get(&target).await;
        assert_eq!(reply.status, 200, "{target}");
        assert_eq!(reply.body, original, "{target}");
        assert_eq!(reply.header(http::header::ETAG), format!("\"{image_id}\""));
    }
}

#[tokio::test]
async fn image_width_never_upscales() {
    let env = env().await;
    let original = jpeg(300, 450);
    let (_, image_id, route) =
        movie_image(&env, "Small", IMAGE_POSTER, "poster.jpg", &original).await;
    for w in ["320", "1920"] {
        let reply = env.get(&format!("{route}?w={w}")).await;
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, original, "w={w}");
        assert_eq!(reply.header(http::header::ETAG), format!("\"{image_id}\""));
    }
}

#[tokio::test]
async fn image_width_must_be_a_positive_integer() {
    let env = env().await;
    let (_, _, route) =
        movie_image(&env, "Bad", IMAGE_POSTER, "poster.jpg", &jpeg(800, 1200)).await;
    for w in ["", "0", "-1", "wide", "1.5"] {
        let reply = env.get(&format!("{route}?w={w}")).await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, "invalid_width"),
            "w={w:?}"
        );
        assert_eq!(reply.json()["error"]["details"]["field"], "w");
    }
}

#[tokio::test]
async fn image_width_headers_and_conditional_requests() {
    let env = env().await;
    let (_, image_id, route) = movie_image(
        &env,
        "Etag",
        IMAGE_BACKDROP,
        "backdrop.jpg",
        &jpeg(1600, 900),
    )
    .await;
    let small = env.get(&format!("{route}?w=320")).await;
    let large = env.get(&format!("{route}?w=640")).await;
    let original = env.get(&route).await;
    let etags: Vec<String> = [&small, &large, &original]
        .iter()
        .map(|r| r.header(http::header::ETAG))
        .collect();
    assert_eq!(
        etags,
        vec![
            format!("\"{image_id}-w320\""),
            format!("\"{image_id}-w640\""),
            format!("\"{image_id}\""),
        ]
    );
    for reply in [&small, &large, &original] {
        assert_eq!(
            reply.header(http::header::CACHE_CONTROL),
            "private, max-age=3600"
        );
        assert!(!reply.header(http::header::LAST_MODIFIED).is_empty());
    }
    assert_eq!(
        small.header(http::header::CONTENT_LENGTH),
        small.body.len().to_string()
    );

    let conditional = |target: String, etag: String| {
        let router = env.router.clone();
        async move {
            let request = http::Request::builder()
                .method(Method::GET)
                .uri(target)
                .header("X-User", "harness")
                .header(http::header::IF_NONE_MATCH, etag)
                .body(axum::body::Body::empty())
                .expect("request");
            router.oneshot(request).await.expect("response").status()
        }
    };
    assert_eq!(
        conditional(format!("{route}?w=320"), etags[0].clone()).await,
        304
    );
    // Another width's ETag does not match.
    assert_eq!(
        conditional(format!("{route}?w=640"), etags[0].clone()).await,
        200
    );
}

#[tokio::test]
async fn image_width_reuses_the_cached_copy() {
    let env = env().await;
    let (_, _, route) = movie_image(
        &env,
        "Cached",
        IMAGE_BACKDROP,
        "backdrop.jpg",
        &jpeg(1600, 900),
    )
    .await;
    let first = env.get(&format!("{route}?w=640")).await;
    let files = walk(&env.data_dir.join(crate::image_sizes::CACHE_DIR));
    assert_eq!(files.len(), 1, "{files:?}");
    let cache = files[0].parent().expect("cache folder").to_path_buf();
    let written = std::fs::metadata(&files[0])
        .expect("meta")
        .modified()
        .expect("mtime");
    let second = env.get(&format!("{route}?w=640")).await;
    assert_eq!(first.body, second.body);
    assert_eq!(crate::image_sizes::encodes(&cache), 1);
    assert_eq!(
        std::fs::metadata(&files[0])
            .expect("meta")
            .modified()
            .expect("mtime"),
        written
    );
}

#[tokio::test]
async fn image_width_logo_keeps_alpha() {
    let env = env().await;
    let (_, _, route) = movie_image(
        &env,
        "Logo",
        IMAGE_LOGO,
        "logo.png",
        &png_with_alpha(1000, 400),
    )
    .await;
    let reply = env.get(&format!("{route}?w=320")).await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.header(http::header::CONTENT_TYPE), "image/png");
    let image =
        image::load_from_memory_with_format(&reply.body, image::ImageFormat::Png).expect("png");
    assert!(image.color().has_alpha());
    assert_eq!((image.width(), image.height()), (320, 128));
}

#[tokio::test]
async fn image_width_follows_a_replaced_source() {
    let env = env().await;
    let (movie_id, _, route) = movie_image(
        &env,
        "Refresh",
        IMAGE_BACKDROP,
        "backdrop.jpg",
        &jpeg(1600, 900),
    )
    .await;
    let before = env.get(&format!("{route}?w=320")).await;
    assert_eq!(size_of(&before), (320, 180));
    // A metadata refresh writes new artwork over the same path.
    env.write_file(
        &format!("images/{movie_id}/backdrop.jpg"),
        &jpeg(1600, 1600),
    );
    let after = env.get(&format!("{route}?w=320")).await;
    assert_eq!(size_of(&after), (320, 320));
    assert_eq!(
        walk(&env.data_dir.join("cache")).len(),
        1,
        "old copy pruned"
    );
}

#[tokio::test]
async fn image_width_on_guide_and_episode_routes() {
    let env = env().await;
    let library = shows(&env.store).await;
    let show = super::series(&env.store, &library, "Guide", 2020).await;
    let season = crate::testing::season(&env.store, &show, 1).await;
    let episode = crate::testing::episode(&env.store, &season, 1, "Pilot").await;
    let rel = format!("images/{}/thumb.jpg", episode.id);
    env.write_file(&rel, &jpeg(1280, 720));
    insert_image(&env.db, OWNER_EPISODE, &episode.id, IMAGE_THUMB, &rel).await;
    for target in [
        format!("/images/episodes/{}/thumb?w=640", episode.id),
        format!("/images/series/{}/episodes/1/1/thumb?w=640", show.id),
    ] {
        let reply = env.get(&target).await;
        assert_eq!(reply.status, 200, "{target}: {}", reply.text());
        assert_eq!(size_of(&reply), (640, 360), "{target}");
    }
    // A still whose file is not stored falls back to the thumb, resized too.
    insert_image(
        &env.db,
        OWNER_EPISODE,
        &episode.id,
        IMAGE_STILL,
        &format!("images/{}/still.jpg", episode.id),
    )
    .await;
    let reply = env
        .get(&format!("/images/episodes/{}/still?w=320", episode.id))
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(size_of(&reply), (320, 180));
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}

// --- rows --------------------------------------------------------------

async fn seed_rows(env: &Env) -> (Library, Library) {
    let films = films(&env.store).await;
    let shows = shows(&env.store).await;
    let alpha = super::movie(&env.store, &films, "Alpha", 0).await;
    super::file(&env.store, &films, &alpha, "Alpha.mkv").await;
    set_movie_fields(&env.db, &alpha.id, "", Some(6.0), &["Anime"], true).await;
    let bravo = super::movie(&env.store, &films, "Bravo", 0).await;
    super::file(&env.store, &films, &bravo, "Bravo.mkv").await;
    set_movie_fields(&env.db, &bravo.id, "", Some(9.0), &["Drama"], true).await;
    let charlie = super::movie(&env.store, &films, "Charlie", 0).await;
    super::file(&env.store, &films, &charlie, "Charlie.mkv").await;
    set_movie_fields(&env.db, &charlie.id, "", None, &["Anime"], true).await;
    let delta = playable_series(&env.store, &shows, "Delta").await;
    set_series_fields(&env.db, &delta.id, "", Some(3.0), &[], true).await;
    (films, shows)
}

#[tokio::test]
async fn rows_lists_the_offered_rows() {
    let env = env().await;
    let reply = env.get("/api/v1/rows").await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(
        reply.json()["items"],
        serde_json::json!([
            {"id": "just_added", "title": "Just added", "sort": "added_desc"},
            {"id": "top_rated", "title": "Top rated", "sort": "rating_desc"},
        ])
    );
}

#[tokio::test]
async fn rows_are_sorted_by_their_template() {
    let env = env().await;
    seed_rows(&env).await;

    let reply = env.get("/api/v1/rows/just_added").await;
    assert_eq!(
        reply.titles(),
        vec!["Delta", "Charlie", "Bravo", "Alpha"],
        "{}",
        reply.text()
    );
    let reply = env.get("/api/v1/rows/top_rated").await;
    assert_eq!(reply.titles(), vec!["Bravo", "Alpha", "Delta", "Charlie"]);
}

#[tokio::test]
async fn row_filter_is_an_intersection() {
    let env = env().await;
    let (_, shows) = seed_rows(&env).await;

    let reply = env.get("/api/v1/rows/just_added?genre=Anime").await;
    assert_eq!(
        reply.titles(),
        vec!["Charlie", "Alpha"],
        "anime just added: {}",
        reply.text()
    );
    let reply = env
        .get("/api/v1/rows/top_rated?genre=Anime&kind=movie")
        .await;
    assert_eq!(reply.titles(), vec!["Alpha", "Charlie"]);
    let reply = env
        .get(&format!("/api/v1/rows/top_rated?library_id={}", shows.id))
        .await;
    assert_eq!(reply.titles(), vec!["Delta"]);
}

#[tokio::test]
async fn row_pages_with_has_more() {
    let env = env().await;
    seed_rows(&env).await;

    let reply = env.get("/api/v1/rows/top_rated?limit=2").await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.json()["has_more"], true);
    let cursor = reply.next_cursor().expect("cursor");
    let reply = env
        .get(&format!("/api/v1/rows/top_rated?limit=2&cursor={cursor}"))
        .await;
    assert_eq!(reply.titles(), vec!["Delta", "Charlie"]);
    assert_eq!(reply.json()["has_more"], false);
    assert!(reply.json()["next_cursor"].is_null());

    // A cursor from one row does not page another.
    let first = env.get("/api/v1/rows/just_added?limit=1").await;
    let cursor = first.next_cursor().expect("cursor");
    let reply = env
        .get(&format!("/api/v1/rows/top_rated?cursor={cursor}"))
        .await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (400, "invalid_cursor"),
        "{}",
        reply.text()
    );
}

#[tokio::test]
async fn row_errors() {
    let env = env().await;
    seed_rows(&env).await;

    for (target, status, code) in [
        ("/api/v1/rows/nope", 404, "not_found"),
        ("/api/v1/rows/just_added?sort=title", 400, "invalid_sort"),
        ("/api/v1/rows/just_added?q=alpha", 400, "invalid_query"),
        ("/api/v1/rows/just_added?kind=album", 400, "invalid_kind"),
    ] {
        let reply = env.get(target).await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (status, code),
            "{target}: {}",
            reply.text()
        );
    }
    // Naming the row's own sort is allowed.
    let reply = env.get("/api/v1/rows/just_added?sort=added_desc").await;
    assert_eq!(reply.status, 200, "{}", reply.text());
}

#[tokio::test]
async fn rows_respect_access() {
    let access = FixedAccess::default();
    let env = env_with(Some(Arc::new(access.clone()))).await;
    let (films, shows) = seed_rows(&env).await;
    access.set("u1", vec![films.id.clone()]);

    let reply = env.get_as("u1", "/api/v1/rows/just_added").await;
    assert_eq!(reply.titles(), vec!["Charlie", "Bravo", "Alpha"]);
    let reply = env
        .get_as(
            "u1",
            &format!("/api/v1/rows/just_added?library_id={}", shows.id),
        )
        .await;
    assert!(reply.titles().is_empty(), "u1 filtered to shows");
}

// --- shortcuts ---------------------------------------------------------

#[tokio::test]
async fn shortcuts_create_list_patch_delete() {
    let env = env().await;
    insert_user(&env.db, "u1").await;
    insert_user(&env.db, "u2").await;

    let reply = env
        .request(
            Method::POST,
            "/api/v1/me/shortcuts",
            Some("u1"),
            Some(serde_json::json!({
                "name": "  Anime  ",
                "filter": {"genre": "Anime"},
                "pinned": true,
                "position": 1,
            })),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.text());
    let created = reply.json();
    let id = created["id"].as_str().expect("id").to_string();
    assert_eq!(created["name"], "Anime", "the name is trimmed");
    assert_eq!(created["pinned"], true);
    assert_eq!(created["position"], 1);
    assert_eq!(
        created["filter"],
        serde_json::json!({
            "kind": "",
            "library_id": [],
            "tag": "",
            "genre": "Anime",
            "year": 0,
            "collection_id": "",
        })
    );

    let reply = env.get_as("u1", "/api/v1/me/shortcuts").await;
    let items = reply.json()["items"].clone();
    let items = items.as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], id);
    let reply = env.get_as("u2", "/api/v1/me/shortcuts").await;
    assert_eq!(reply.item_count(), 0, "u2 sees u1's shortcuts");

    let reply = env
        .request(
            Method::PATCH,
            &format!("/api/v1/me/shortcuts/{id}"),
            Some("u1"),
            Some(serde_json::json!({
                "id": id,
                "name": "Anime shows",
                "filter": {"kind": "series", "library_id": []},
                "pinned": false,
            })),
        )
        .await;
    let patched = reply.json();
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(patched["name"], "Anime shows");
    assert_eq!(patched["pinned"], false);
    assert_eq!(patched["filter"]["kind"], "series");
    assert_eq!(patched["position"], 1);

    let reply = env
        .call(
            Method::DELETE,
            &format!("/api/v1/me/shortcuts/{id}"),
            Some("u1"),
            false,
            None,
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.text());
    let reply = env.get_as("u1", "/api/v1/me/shortcuts").await;
    assert_eq!(reply.item_count(), 0, "list after delete");
}

#[tokio::test]
async fn shortcuts_are_only_for_their_user() {
    let env = env().await;
    insert_user(&env.db, "u1").await;
    insert_user(&env.db, "u2").await;
    let reply = env
        .request(
            Method::POST,
            "/api/v1/me/shortcuts",
            Some("u1"),
            Some(serde_json::json!({"name": "Mine"})),
        )
        .await;
    assert_eq!(reply.status, 201);
    let id = reply.json()["id"].as_str().expect("id").to_string();
    let target = format!("/api/v1/me/shortcuts/{id}");

    let reply = env
        .request(
            Method::PATCH,
            &target,
            Some("u2"),
            Some(serde_json::json!({"name": "Theirs"})),
        )
        .await;
    assert_eq!(reply.status, 404, "u2 patch");
    let reply = env
        .call(Method::DELETE, &target, Some("u2"), false, None)
        .await;
    assert_eq!(reply.status, 404, "u2 delete");

    for (method, path, body) in [
        (Method::GET, "/api/v1/me/shortcuts".to_string(), None),
        (
            Method::POST,
            "/api/v1/me/shortcuts".to_string(),
            Some(serde_json::json!({"name": "x"})),
        ),
        (
            Method::PATCH,
            target.clone(),
            Some(serde_json::json!({"name": "x"})),
        ),
        (Method::DELETE, target.clone(), None),
    ] {
        let reply = env.request(method.clone(), &path, None, body).await;
        assert_eq!(
            reply.status,
            401,
            "{method} {path} without a user: {}",
            reply.text()
        );
    }
}

#[tokio::test]
async fn shortcut_validation() {
    let env = env().await;
    insert_user(&env.db, "u1").await;
    let long = "a".repeat(101);
    let cases: Vec<(&str, serde_json::Value, &str)> = vec![
        (
            "blank name",
            serde_json::json!({"name": "   "}),
            "invalid_name",
        ),
        (
            "long name",
            serde_json::json!({"name": long}),
            "invalid_name",
        ),
        (
            "bad kind",
            serde_json::json!({"name": "x", "filter": {"kind": "album"}}),
            "invalid_kind",
        ),
        (
            "free text",
            serde_json::json!({"name": "x", "filter": {"q": "alpha"}}),
            "invalid_json",
        ),
        (
            "unknown filter field",
            serde_json::json!({"name": "x", "filter": {"rating": 9}}),
            "invalid_json",
        ),
        (
            "bad year",
            serde_json::json!({"name": "x", "filter": {"year": 99999}}),
            "invalid_year",
        ),
        (
            "negative position",
            serde_json::json!({"name": "x", "position": -1}),
            "invalid_position",
        ),
    ];
    for (name, body, code) in cases {
        let reply = env
            .request(Method::POST, "/api/v1/me/shortcuts", Some("u1"), Some(body))
            .await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, code),
            "{name}: {}",
            reply.text()
        );
    }

    let reply = env
        .request(
            Method::POST,
            "/api/v1/me/shortcuts",
            Some("u1"),
            Some(serde_json::json!({"name": "Keep"})),
        )
        .await;
    assert_eq!(reply.status, 201);
    let target = format!(
        "/api/v1/me/shortcuts/{}",
        reply.json()["id"].as_str().expect("id")
    );
    let reply = env
        .request(
            Method::PATCH,
            &target,
            Some("u1"),
            Some(serde_json::json!({"id": "other", "name": "x"})),
        )
        .await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (400, "invalid_id"),
        "{}",
        reply.text()
    );
    let reply = env
        .request(
            Method::PATCH,
            &target,
            Some("u1"),
            Some(serde_json::json!({"name": ""})),
        )
        .await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (400, "invalid_name"),
        "{}",
        reply.text()
    );
}

#[tokio::test]
async fn shortcut_limit() {
    let env = env().await;
    insert_user(&env.db, "u1").await;
    for i in 0..50 {
        let reply = env
            .request(
                Method::POST,
                "/api/v1/me/shortcuts",
                Some("u1"),
                Some(serde_json::json!({"name": format!("s{i}")})),
            )
            .await;
        assert_eq!(reply.status, 201, "shortcut {i}: {}", reply.text());
    }
    let reply = env
        .request(
            Method::POST,
            "/api/v1/me/shortcuts",
            Some("u1"),
            Some(serde_json::json!({"name": "one too many"})),
        )
        .await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (400, "too_many_shortcuts"),
        "{}",
        reply.text()
    );
}

// --- series ------------------------------------------------------------

async fn list_series(env: &Env, library_id: &str, query: &str) -> Reply {
    let target = if query.is_empty() {
        format!("/api/v1/libraries/{library_id}/titles")
    } else {
        format!("/api/v1/libraries/{library_id}/titles?{query}")
    };
    env.get(&target).await
}

#[tokio::test]
async fn list_series_pagination() {
    let env = env().await;
    let library = shows(&env.store).await;

    let titles = [
        "The Expanse",
        "The Expanse",
        "Andor",
        "Dark",
        "Severance",
        "Up",
        "Zodiac",
    ];
    let mut keys: Vec<(String, String, String)> = Vec::new();
    for title in titles {
        let series = playable_series(&env.store, &library, title).await;
        keys.push((
            series.sort_title.clone(),
            series.id.clone(),
            series.title.clone(),
        ));
    }
    keys.sort();

    let mut got = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..titles.len() {
        let query = match &cursor {
            None => "limit=2".to_string(),
            Some(cursor) => format!("limit=2&cursor={cursor}"),
        };
        let reply = list_series(&env, &library.id, &query).await;
        assert_eq!(reply.status, 200, "{}", reply.text());
        let items = reply.json()["items"].clone();
        for item in items.as_array().expect("items") {
            got.push(item["title"].as_str().expect("title").to_string());
            assert!(item["genres"].is_array(), "genres is null");
        }
        match reply.next_cursor() {
            None => break,
            Some(next) => cursor = Some(next),
        }
    }
    let want: Vec<String> = keys.into_iter().map(|(_, _, title)| title).collect();
    assert_eq!(got, want);
}

#[tokio::test]
async fn list_series_item_shape() {
    let env = env().await;
    let library = shows(&env.store).await;

    let mut full = Series {
        library_id: library.id.clone(),
        title: "Dark".to_string(),
        sort_title: "dark".to_string(),
        year: 2017,
        content_rating: "TV-MA".to_string(),
        genres: vec!["Drama".to_string()],
        ..Series::default()
    };
    env.store.create_series(&mut full).await.expect("series");
    let season = super::season(&env.store, &full, 1).await;
    let episode = super::episode(&env.store, &season, 1, "Secrets").await;
    file_of(
        &env.store,
        OWNER_EPISODE,
        &episode.id,
        &library,
        "dark.mkv",
        true,
    )
    .await;
    insert_image(
        &env.db,
        OWNER_SERIES,
        &full.id,
        IMAGE_POSTER,
        "images/dark/poster.jpg",
    )
    .await;
    let sparse = super::series(&env.store, &library, "Sparse", 0).await;
    let sparse_season = super::season(&env.store, &sparse, 1).await;
    let sparse_episode = super::episode(&env.store, &sparse_season, 1, "Pilot").await;
    episode_file(&env.store, &library, &sparse_episode, "sparse.mkv").await;

    let reply = list_series(&env, &library.id, "").await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let items = reply.json()["items"].clone();
    let items = items.as_array().expect("items");
    assert_eq!(items.len(), 2);
    let by_title: HashMap<&str, &serde_json::Value> = items
        .iter()
        .map(|item| (item["title"].as_str().unwrap_or_default(), item))
        .collect();
    let got = by_title["Dark"];
    assert_eq!(got["id"], full.id);
    assert_eq!(got["year"], 2017);
    assert_eq!(got["content_rating"], "TV-MA");
    assert_eq!(got["playable"], true);
    assert_eq!(
        got["poster_url"],
        format!("/images/series/{}/poster", full.id)
    );
    assert_eq!(got["genres"].as_array().expect("genres").len(), 1);
    assert!(got["added_at"].as_str().is_some_and(|s| !s.is_empty()));
    let sparse = by_title["Sparse"];
    for key in ["year", "content_rating", "poster_url"] {
        assert!(
            sparse.get(key).is_none(),
            "sparse item sends {key:?}: {}",
            reply.text()
        );
    }
    assert_eq!(sparse["genres"], serde_json::json!([]));
    assert_eq!(sparse["playable"], false);
}

#[tokio::test]
async fn list_series_limit() {
    let env = env().await;
    let library = shows(&env.store).await;
    playable_series(&env.store, &library, "Only").await;

    for (limit, status, code) in [
        ("", 200, ""),
        ("1", 200, ""),
        ("200", 200, ""),
        ("0", 400, "invalid_limit"),
        ("-1", 400, "invalid_limit"),
        ("201", 400, "invalid_limit"),
        ("abc", 400, "invalid_limit"),
    ] {
        let query = if limit.is_empty() {
            String::new()
        } else {
            format!("limit={limit}")
        };
        let reply = list_series(&env, &library.id, &query).await;
        assert_eq!(reply.status, status, "limit {limit:?}: {}", reply.text());
        if !code.is_empty() {
            assert_eq!(reply.error_code(), code, "limit {limit:?}");
        }
    }
}

#[tokio::test]
async fn list_series_invalid_cursor() {
    let env = env().await;
    let library = shows(&env.store).await;
    for cursor in [
        "%%%",
        &base64_url("not json"),
        &base64_url("[1,2]"),
        &base64_url(r#"{"sort_title":1}"#),
    ] {
        let reply = list_series(&env, &library.id, &format!("cursor={}", encode(cursor))).await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, "invalid_cursor"),
            "cursor {cursor:?}: {}",
            reply.text()
        );
    }
}

#[tokio::test]
async fn list_series_search() {
    let env = env().await;
    let library = shows(&env.store).await;
    for title in ["The Dark Knight", "Andor", "100% Wolf", "1000 Places"] {
        playable_series(&env.store, &library, title).await;
    }
    let cases: [(&str, Vec<&str>); 5] = [
        ("dark", vec!["The Dark Knight"]),
        ("DARK", vec!["The Dark Knight"]),
        ("100%", vec!["100% Wolf"]),
        ("and", vec!["Andor"]),
        ("nothing", vec![]),
    ];
    for (query, want) in cases {
        let reply = list_series(&env, &library.id, &format!("q={}", encode(query))).await;
        assert_eq!(reply.status, 200, "q={query}: {}", reply.text());
        let mut got = reply.titles();
        got.sort();
        let mut want: Vec<String> = want.into_iter().map(str::to_string).collect();
        want.sort();
        assert_eq!(got, want, "q={query}");
    }
    let long = "x".repeat(201);
    let reply = list_series(&env, &library.id, &format!("q={long}")).await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (400, "invalid_query")
    );
    let ok = "x".repeat(200);
    let reply = list_series(&env, &library.id, &format!("q={ok}")).await;
    assert_eq!(reply.status, 200);
}

#[tokio::test]
async fn list_series_empty_and_unknown_library() {
    let env = env().await;
    let library = shows(&env.store).await;
    let reply = list_series(&env, &library.id, "").await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.item_count(), 0);
    assert!(reply.next_cursor().is_none());
    let text = reply.text();
    assert!(text.contains(r#""items":[]"#), "{text}");
    assert!(text.contains(r#""next_cursor":null"#), "{text}");

    let reply = env.get("/api/v1/libraries/no-such-library/titles").await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (404, "not_found")
    );
}

#[tokio::test]
async fn list_series_malformed_query_string() {
    let env = env().await;
    let library = shows(&env.store).await;
    playable_series(&env.store, &library, "Dark").await;
    for query in ["cursor=%%%", "limit=1&q=%zz", "q=%"] {
        let reply = env
            .get(&format!("/api/v1/libraries/{}/titles?{query}", library.id))
            .await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, "invalid_query_string"),
            "?{query}: {}",
            reply.text()
        );
    }
}

#[tokio::test]
async fn series_detail() {
    let env = env().await;
    let library = shows(&env.store).await;
    let mut series = Series {
        library_id: library.id.clone(),
        title: "Dark".to_string(),
        sort_title: "dark".to_string(),
        year: 2017,
        original_title: "Dark".to_string(),
        original_language: "de".to_string(),
        first_air_date: "2017-12-01".to_string(),
        status: "Ended".to_string(),
        overview: "A missing child.".to_string(),
        tagline: "Everything is connected.".to_string(),
        homepage: "https://example.com/dark".to_string(),
        content_rating: "TV-MA".to_string(),
        adult: true,
        ratings: r#"[{"source":"tmdb","value":8.4,"votes":4321}]"#.to_string(),
        genres: vec!["Drama".to_string()],
        keywords: vec!["time travel".to_string()],
        production_companies: vec!["Netflix".to_string()],
        production_countries: vec!["DE".to_string()],
        spoken_languages: vec!["de".to_string()],
        networks: vec!["Netflix".to_string()],
        metadata_updated_at: Timestamp(1_700_000_000_000),
        ..Series::default()
    };
    env.store.create_series(&mut series).await.expect("series");
    set_series_match_status(&env.db, &series.id, MATCH_MANUAL).await;
    insert_external_id(&env.db, OWNER_SERIES, &series.id, "tmdb", "70523").await;
    // Created out of order to prove the detail sorts seasons by number.
    let season2 = super::season(&env.store, &series, 2).await;
    let season1 = super::season(&env.store, &series, 1).await;
    // Season 1: two episodes, one with a file. Season 2 has none.
    let with_file = super::episode(&env.store, &season1, 1, "Secrets").await;
    super::episode(&env.store, &season1, 2, "Lies").await;
    file_of(
        &env.store,
        OWNER_EPISODE,
        &with_file.id,
        &library,
        "dark-s01e01.mkv",
        true,
    )
    .await;
    for (owner, id, kind, rel) in [
        (
            OWNER_SERIES,
            series.id.clone(),
            IMAGE_POSTER,
            format!("images/{}/poster.jpg", series.id),
        ),
        (
            OWNER_SERIES,
            series.id.clone(),
            IMAGE_BACKDROP,
            format!("images/{}/backdrop.png", series.id),
        ),
        (
            OWNER_SERIES,
            series.id.clone(),
            IMAGE_LOGO,
            format!("images/{}/logo.png", series.id),
        ),
        (
            OWNER_SEASON,
            season1.id.clone(),
            IMAGE_POSTER,
            format!("images/{}/poster.jpg", season1.id),
        ),
    ] {
        insert_image(&env.db, owner, &id, kind, &rel).await;
    }

    let reply = env.get(&format!("/api/v1/series/{}", series.id)).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let got = reply.json();
    for (key, want) in [
        ("id", series.id.clone()),
        ("library_id", library.id.clone()),
        ("title", "Dark".to_string()),
        ("original_title", "Dark".to_string()),
        ("original_language", "de".to_string()),
        ("first_air_date", "2017-12-01".to_string()),
        ("status", "Ended".to_string()),
        ("overview", "A missing child.".to_string()),
        ("tagline", "Everything is connected.".to_string()),
        ("homepage", "https://example.com/dark".to_string()),
        ("content_rating", "TV-MA".to_string()),
        ("match_status", MATCH_MANUAL.to_string()),
    ] {
        assert_eq!(got[key], want, "{key}");
    }
    assert_eq!(got["year"], 2017);
    assert_eq!(got["adult"], true);
    assert_eq!(
        got["ratings"],
        serde_json::json!([{"source":"tmdb","value":8.4,"votes":4321}])
    );
    assert_eq!(got["networks"], serde_json::json!(["Netflix"]));
    assert_eq!(got["external_ids"]["tmdb"], "70523");
    assert_eq!(got["external_ids"].as_object().expect("ids").len(), 1);
    assert_eq!(
        got["poster_url"],
        format!("/images/series/{}/poster", series.id)
    );
    assert_eq!(
        got["backdrop_url"],
        format!("/images/series/{}/backdrop", series.id)
    );
    assert_eq!(
        got["logo_url"],
        format!("/images/series/{}/logo", series.id)
    );
    assert_eq!(got["metadata_updated_at"], "2023-11-14T22:13:20Z");
    assert!(got["added_at"].as_str().is_some_and(|s| !s.is_empty()));

    let seasons = got["seasons"].as_array().expect("seasons");
    assert_eq!(seasons.len(), 2, "want number order");
    assert_eq!(seasons[0]["id"], season1.id);
    assert_eq!(seasons[1]["id"], season2.id);
    assert_eq!(seasons[0]["number"], 1);
    assert_eq!(seasons[0]["series_id"], series.id);
    assert_eq!(
        seasons[0]["poster_url"],
        format!("/images/seasons/{}/poster", season1.id)
    );
    assert!(
        seasons[1].get("poster_url").is_none(),
        "season 2 poster: {}",
        reply.text()
    );
    assert_eq!(
        (
            seasons[0]["episode_count"].as_i64(),
            seasons[0]["available_count"].as_i64()
        ),
        (Some(2), Some(1))
    );
    assert_eq!(
        (
            seasons[1]["episode_count"].as_i64(),
            seasons[1]["available_count"].as_i64()
        ),
        (Some(0), Some(0))
    );
    for season in seasons {
        assert!(
            season.get("cast").is_none() && season.get("crew").is_none(),
            "season credits in the series detail: {season}"
        );
    }

    for key in [
        "id",
        "library_id",
        "title",
        "original_title",
        "original_language",
        "year",
        "first_air_date",
        "status",
        "overview",
        "tagline",
        "homepage",
        "content_rating",
        "adult",
        "ratings",
        "genres",
        "keywords",
        "production_companies",
        "production_countries",
        "spoken_languages",
        "networks",
        "match_status",
        "external_ids",
        "poster_url",
        "backdrop_url",
        "added_at",
        "metadata_updated_at",
        "seasons",
    ] {
        assert!(got.get(key).is_some(), "detail is missing {key:?}");
    }
    for key in [
        "ratings",
        "genres",
        "keywords",
        "production_companies",
        "production_countries",
        "spoken_languages",
        "networks",
        "seasons",
    ] {
        assert!(!got[key].is_null(), "{key} is null");
    }
    let text = reply.text();
    for leak in [
        "rel_path",
        "secret/shows",
        library.root_path.as_str(),
        r#""version""#,
        r#""media_info""#,
        r#""mtime"#,
    ] {
        assert!(!text.contains(leak), "detail leaks {leak:?}");
    }
}

#[tokio::test]
async fn series_detail_empty_lists_and_omitted_fields() {
    let env = env().await;
    let library = shows(&env.store).await;
    let series = super::series(&env.store, &library, "Bare", 0).await;

    let reply = env.get(&format!("/api/v1/series/{}", series.id)).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let text = reply.text();
    for list in [
        "ratings",
        "genres",
        "keywords",
        "production_companies",
        "production_countries",
        "spoken_languages",
        "networks",
        "seasons",
    ] {
        assert!(
            text.contains(&format!(r#""{list}":[]"#)),
            "{list} is not []: {text}"
        );
    }
    assert!(
        text.contains(r#""external_ids":{}"#),
        "external_ids: {text}"
    );
    for omitted in ["poster_url", "backdrop_url", "metadata_updated_at"] {
        assert!(
            !text.contains(&format!(r#""{omitted}""#)),
            "{omitted} is present: {text}"
        );
    }
}

#[tokio::test]
async fn series_detail_not_found() {
    let env = env().await;
    let reply = env.get("/api/v1/series/no-such-series").await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (404, "not_found")
    );
}

// --- one season --------------------------------------------------------

/// `cast` cast and `crew` crew credits from TMDB for `owner`.
async fn seed_credits(env: &Env, owner: &str, owner_id: &str, cast: usize, crew: usize) {
    let credit = |i: usize, kind: &str| Credit {
        provider: "tmdb".to_string(),
        provider_id: format!("{kind}{i}"),
        credit_id: format!("{owner_id}-{kind}{i}"),
        name: format!("Person {kind} {i}"),
        original_name: format!("Person {kind} {i}"),
        known_for_department: "Acting".to_string(),
        popularity: 4.2,
        profile_url: format!("https://img.example/w185/{kind}{i}.jpg"),
        kind: kind.to_string(),
        character: if kind == "cast" {
            format!("Character {i}")
        } else {
            String::new()
        },
        department: if kind == "crew" {
            "Writing".to_string()
        } else {
            String::new()
        },
        job: if kind == "crew" {
            "Writer".to_string()
        } else {
            String::new()
        },
        order: Some(i as i64),
        ..Credit::default()
    };
    let credits: Vec<Credit> = (0..cast)
        .map(|i| credit(i, "cast"))
        .chain((0..crew).map(|i| credit(i, "crew")))
        .collect();
    env.store
        .replace_credits(owner, owner_id, "tmdb", &credits)
        .await
        .expect("credits");
}

#[tokio::test]
async fn season_detail() {
    let env = env().await;
    let library = shows(&env.store).await;
    let series = super::series(&env.store, &library, "Dark", 2017).await;
    let mut season1 = Season {
        series_id: series.id.clone(),
        number: 1,
        title: "Season 1".to_string(),
        overview: "A child goes missing.".to_string(),
        air_date: "2017-12-01".to_string(),
        ..Season::default()
    };
    env.store
        .create_season(&mut season1)
        .await
        .expect("season 1");
    let season2 = super::season(&env.store, &series, 2).await;
    let with_file = super::episode(&env.store, &season1, 1, "Secrets").await;
    super::episode(&env.store, &season1, 2, "Lies").await;
    file_of(
        &env.store,
        OWNER_EPISODE,
        &with_file.id,
        &library,
        "dark-s01e01.mkv",
        true,
    )
    .await;
    insert_image(
        &env.db,
        OWNER_SEASON,
        &season1.id,
        IMAGE_POSTER,
        &format!("images/{}/poster.jpg", season1.id),
    )
    .await;
    seed_credits(&env, OWNER_SEASON, &season1.id, 2, 1).await;
    // The series' own credits stay out of a season's answer.
    seed_credits(&env, OWNER_SERIES, &series.id, 5, 5).await;

    let reply = env
        .get(&format!("/api/v1/series/{}/seasons/1", series.id))
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let got = reply.json();
    assert_eq!(got["id"], season1.id);
    assert_eq!(got["series_id"], series.id);
    assert_eq!(got["number"], 1);
    assert_eq!(got["title"], "Season 1");
    assert_eq!(got["overview"], "A child goes missing.");
    assert_eq!(got["air_date"], "2017-12-01");
    assert_eq!(
        got["poster_url"],
        format!("/images/seasons/{}/poster", season1.id)
    );
    assert_eq!(
        (
            got["episode_count"].as_i64(),
            got["available_count"].as_i64()
        ),
        (Some(2), Some(1))
    );
    let cast = got["cast"].as_array().expect("cast");
    let crew = got["crew"].as_array().expect("crew");
    assert_eq!((cast.len(), crew.len()), (2, 1));
    assert_eq!(cast[0]["name"], "Person cast 0");
    assert_eq!(cast[0]["character"], "Character 0");
    assert_eq!(crew[0]["job"], "Writer");
    for key in ["added_at", "updated_at"] {
        assert!(got[key].as_str().is_some_and(|s| !s.is_empty()), "{key}");
    }

    // A season with no credits, episodes or poster: empty lists, zero counts.
    let reply = env
        .get(&format!("/api/v1/series/{}/seasons/2", series.id))
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let text = reply.text();
    assert!(text.contains(r#""cast":[]"#), "cast: {text}");
    assert!(text.contains(r#""crew":[]"#), "crew: {text}");
    let got = reply.json();
    assert_eq!(got["id"], season2.id);
    assert_eq!(
        (
            got["episode_count"].as_i64(),
            got["available_count"].as_i64()
        ),
        (Some(0), Some(0))
    );
    assert!(got.get("poster_url").is_none(), "poster: {text}");
}

/// A show the size of a real one: four seasons, each with the 50 cast and 50
/// crew credits TMDB caps a list at, and the series' own credits. The series
/// detail keeps its own credits only; each season's come from its route.
#[tokio::test]
async fn season_credits_move_from_the_series_detail_to_the_season_route() {
    let env = env().await;
    let library = shows(&env.store).await;
    let series = super::series(&env.store, &library, "Dark", 2017).await;
    seed_credits(&env, OWNER_SERIES, &series.id, 50, 50).await;
    for number in 1..=4 {
        let season = super::season(&env.store, &series, number).await;
        seed_credits(&env, OWNER_SEASON, &season.id, 50, 50).await;
    }

    let detail = env.get(&format!("/api/v1/series/{}", series.id)).await;
    assert_eq!(detail.status, 200, "{}", detail.text());
    let got = detail.json();
    assert_eq!(got["cast"].as_array().map(Vec::len), Some(50));
    let seasons = got["seasons"].as_array().expect("seasons");
    assert_eq!(seasons.len(), 4);
    for season in seasons {
        assert!(
            season.get("cast").is_none() && season.get("crew").is_none(),
            "season credits in the series detail: {season}"
        );
    }
    for number in 1..=4 {
        let reply = env
            .get(&format!("/api/v1/series/{}/seasons/{number}", series.id))
            .await;
        assert_eq!(reply.status, 200, "{}", reply.text());
        let got = reply.json();
        assert_eq!(got["number"], number);
        assert_eq!(got["cast"].as_array().map(Vec::len), Some(50));
        assert_eq!(got["crew"].as_array().map(Vec::len), Some(50));
    }
}

#[tokio::test]
async fn season_detail_not_found() {
    let env = env().await;
    let library = shows(&env.store).await;
    let series = super::series(&env.store, &library, "Dark", 2017).await;
    super::season(&env.store, &series, 1).await;

    for target in [
        "/api/v1/series/no-such-series/seasons/1".to_string(),
        format!("/api/v1/series/{}/seasons/9", series.id),
    ] {
        let reply = env.get(&target).await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (404, "not_found"),
            "{target}"
        );
    }
    let reply = env
        .get(&format!("/api/v1/series/{}/seasons/one", series.id))
        .await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (400, "invalid_season")
    );
}

#[tokio::test]
async fn season_detail_follows_library_access() {
    let access = FixedAccess::default();
    let env = env_with(Some(Arc::new(access.clone()))).await;
    let library = shows(&env.store).await;
    let other = films(&env.store).await;
    let series = super::series(&env.store, &library, "Dark", 2017).await;
    super::season(&env.store, &series, 1).await;
    access.set("u1", vec![other.id.clone()]);
    access.set("u2", vec![library.id.clone()]);

    let target = format!("/api/v1/series/{}/seasons/1", series.id);
    let reply = env.get_as("u1", &target).await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (404, "not_found"),
        "a hidden library's season: {}",
        reply.text()
    );
    let reply = env.get_as("u2", &target).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
}

// --- episodes ----------------------------------------------------------

#[tokio::test]
async fn season_episodes() {
    let env = env().await;
    let library = shows(&env.store).await;
    let series = super::series(&env.store, &library, "Dark", 0).await;
    let season = super::season(&env.store, &series, 1).await;
    // Created out of order to prove the list sorts by number.
    let mut episode2 = super::episode(&env.store, &season, 2, "Lies").await;
    episode2.absolute_number = 12;
    episode2.overview = "Old wounds.".to_string();
    episode2.air_date = "2017-12-08".to_string();
    episode2.runtime_s = 3300;
    env.store
        .save_episode(&mut episode2)
        .await
        .expect("episode 2");
    let episode1 = super::episode(&env.store, &season, 1, "Secrets").await;
    let file = file_of(
        &env.store,
        OWNER_EPISODE,
        &episode1.id,
        &library,
        "dark-s01e01.mkv",
        true,
    )
    .await;
    env.store
        .save_video_file(
            &mut file.clone(),
            &mut [Track {
                r#type: "video".to_string(),
                number: 1,
                codec: "hevc".to_string(),
                ..Track::default()
            }],
        )
        .await
        .expect("tracks");
    insert_image(
        &env.db,
        OWNER_EPISODE,
        &episode1.id,
        IMAGE_THUMB,
        &format!("images/{}/thumb.jpg", episode1.id),
    )
    .await;

    let target = format!("/api/v1/series/{}/episodes?season=1", series.id);
    let reply = env.get(&target).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let items = reply.json()["items"].clone();
    let items = items.as_array().expect("items");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["id"], episode1.id, "want number order");
    assert_eq!(items[1]["id"], episode2.id);
    let first = &items[0];
    assert_eq!(first["season_id"], season.id);
    assert_eq!(first["series_id"], series.id);
    assert_eq!(first["number"], 1);
    assert_eq!(first["title"], "Secrets");
    assert_eq!(first["playable"], true);
    assert_eq!(first["availability"], "available");
    assert_eq!(
        first["thumb_url"],
        format!("/images/episodes/{}/thumb", episode1.id)
    );
    // No full-size still: the thumb stands in.
    assert_eq!(first["still_url"], first["thumb_url"]);
    assert!(first["added_at"].as_str().is_some_and(|s| !s.is_empty()));
    let files = first["files"].as_array().expect("files");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["id"], file.id);
    assert_eq!(files[0]["tracks"].as_array().expect("tracks").len(), 1);
    assert_eq!(files[0]["tracks"][0]["codec"], "hevc");
    let second = &items[1];
    assert!(second["files"].as_array().is_some_and(|f| f.is_empty()));
    assert_eq!(second["number"], 2);
    assert_eq!(second["absolute_number"], 12);
    assert_eq!(second["title"], "Lies");
    assert_eq!(second["overview"], "Old wounds.");
    assert_eq!(second["air_date"], "2017-12-08");
    assert_eq!(second["runtime_s"], 3300);
    assert_eq!(second["playable"], false);
    assert_eq!(second["availability"], "missing");
    assert!(second.get("thumb_url").is_none());
    assert!(second.get("still_url").is_none());

    // Conditional requests must validate the complete episode response,
    // including tracks.
    let initial = env.get(&target).await;
    let etag = initial.header(http::header::ETAG);
    assert!(!etag.is_empty(), "season response has no ETag");
    let unchanged = env.get(&target).await;
    assert_eq!(unchanged.status, 200);
    let request = http::Request::builder()
        .method(Method::GET)
        .uri(&target)
        .header("X-User", "harness")
        .header(http::header::IF_NONE_MATCH, etag.clone())
        .body(axum::body::Body::empty())
        .expect("request");
    let response = env.router.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), 304);
    let mut changed_file = file.clone();
    env.store
        .save_video_file(
            &mut changed_file,
            &mut [Track {
                r#type: "video".to_string(),
                number: 1,
                codec: "h264".to_string(),
                ..Track::default()
            }],
        )
        .await
        .expect("changed tracks");
    let request = http::Request::builder()
        .method(Method::GET)
        .uri(&target)
        .header("X-User", "harness")
        .header(http::header::IF_NONE_MATCH, etag)
        .body(axum::body::Body::empty())
        .expect("request");
    let response = env.router.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), 200);
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    assert!(
        String::from_utf8_lossy(&body).contains(r#""codec":"h264""#),
        "changed season body"
    );

    // A season without episodes is an empty list, never null.
    let _empty_season = super::season(&env.store, &series, 2).await;
    let reply = env
        .get(&format!("/api/v1/series/{}/episodes?season=2", series.id))
        .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.item_count(), 0);
    assert!(reply.text().contains(r#""items":[]"#), "{}", reply.text());

    let reply = env.get("/api/v1/series/no-such-series/episodes").await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (404, "not_found")
    );
    let reply = env
        .get(&format!("/api/v1/series/{}/episodes?season=x", series.id))
        .await;
    assert_eq!(reply.status, 400);
    // The retired per-season route is gone.
    let reply = env
        .get(&format!("/api/v1/seasons/{}/episodes", season.id))
        .await;
    assert_eq!(reply.status, 404);
}

#[tokio::test]
async fn series_episodes_merge_the_guide() {
    let env = env().await;
    let library = shows(&env.store).await;
    let series = super::series(&env.store, &library, "Dark", 0).await;
    let season = super::season(&env.store, &series, 1).await;
    let episode1 = super::episode(&env.store, &season, 1, "Secrets").await;
    file_of(
        &env.store,
        OWNER_EPISODE,
        &episode1.id,
        &library,
        "dark-s01e01.mkv",
        true,
    )
    .await;
    let guide_episode = |number: i64, title: &str, air_date: &str| GuideEpisode {
        number,
        title: title.to_string(),
        air_date: air_date.to_string(),
        ..GuideEpisode::default()
    };
    let mut title = TitleMetadata {
        kind: TITLE_SERIES.to_string(),
        provider: "tmdb".to_string(),
        provider_id: "70523".to_string(),
        title: "Dark".to_string(),
        detailed: true,
        ..TitleMetadata::default()
    };
    env.store
        .upsert_title_metadata(&mut title)
        .await
        .expect("title");
    env.store
        .link_metadata(OWNER_SERIES, &series.id, &title.id, &[])
        .await
        .expect("link");
    env.store
        .replace_series_guide(
            &series.id,
            "tmdb",
            "70523",
            &[
                GuideSeason {
                    number: 0,
                    title: "Specials".to_string(),
                    episode_count: 1,
                    episodes: vec![guide_episode(1, "Recap", "2017-01-01")],
                    ..GuideSeason::default()
                },
                GuideSeason {
                    number: 1,
                    episode_count: 3,
                    episodes: vec![
                        guide_episode(1, "Secrets", "2017-12-01"),
                        guide_episode(2, "Lies", "2017-12-08"),
                        guide_episode(3, "Future", "2999-01-01"),
                    ],
                    ..GuideSeason::default()
                },
                GuideSeason {
                    number: 2,
                    episode_count: 1,
                    episodes: vec![guide_episode(1, "Only in the guide", "")],
                    ..GuideSeason::default()
                },
            ],
        )
        .await
        .expect("guide");

    let reply = env
        .get(&format!("/api/v1/series/{}/episodes", series.id))
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let body = reply.json();
    let seasons = body["seasons"].as_array().expect("seasons");
    let numbers: Vec<i64> = seasons
        .iter()
        .map(|s| s["number"].as_i64().unwrap())
        .collect();
    assert_eq!(numbers, [1, 2, 0], "specials last");
    assert_eq!(seasons[0]["episode_count"], 3);
    assert_eq!(seasons[0]["available_count"], 1);
    assert_eq!(seasons[0]["id"], season.id);
    assert!(
        seasons[1].get("id").is_none(),
        "guide-only season has no id"
    );
    let items = body["items"].as_array().expect("items");
    let view: Vec<(i64, i64, &str)> = items
        .iter()
        .map(|i| {
            (
                i["season_number"].as_i64().unwrap(),
                i["number"].as_i64().unwrap(),
                i["availability"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        view,
        [
            (1, 1, "available"),
            (1, 2, "missing"),
            (1, 3, "unaired"),
            (2, 1, "unaired"),
            (0, 1, "missing"),
        ]
    );
    assert_eq!(items[0]["id"], episode1.id);
    assert!(items[1].get("id").is_none());
    assert_eq!(items[1]["title"], "Lies");
    assert_eq!(items[1]["playable"], false);

    // A downloaded still gives the guide-only episode a thumbnail.
    assert!(items[1]["thumb_url"].is_null());
    let row = env
        .store
        .guide_episode_id(&series.id, 1, 2)
        .await
        .expect("lookup")
        .expect("guide episode row");
    env.write_file(&format!("images/{row}/thumb.jpg"), b"still");
    insert_image(
        &env.db,
        OWNER_METADATA,
        &row,
        IMAGE_THUMB,
        &format!("images/{row}/thumb.jpg"),
    )
    .await;
    let again = env
        .get(&format!("/api/v1/series/{}/episodes", series.id))
        .await;
    let thumb = format!("/images/series/{}/episodes/1/2/thumb", series.id);
    assert_eq!(again.json()["items"][1]["thumb_url"], thumb);
    assert_eq!(
        again.json()["items"][1]["still_url"],
        thumb,
        "the thumb stands in"
    );
    let still = env.get(&thumb).await;
    assert_eq!(still.status, 200);
    assert_eq!(still.body, b"still");

    // A deferred still has a URL and serves the thumb while it is missing.
    env.store
        .replace_images(
            OWNER_METADATA,
            &row,
            IMAGE_STILL,
            &[Image {
                source_url: "https://example.test/still.jpg".into(),
                ..Image::default()
            }],
        )
        .await
        .unwrap();
    let large = format!("/images/series/{}/episodes/1/2/still", series.id);
    let deferred = env
        .get(&format!("/api/v1/series/{}/episodes", series.id))
        .await;
    assert_eq!(deferred.json()["items"][1]["still_url"], large);
    assert_eq!(env.get(&large).await.body, b"still");
    env.store
        .replace_images(OWNER_METADATA, &row, IMAGE_STILL, &[])
        .await
        .unwrap();

    // A downloaded full-size still gets its own URL.
    env.write_file(&format!("images/{row}/still.jpg"), b"large");
    insert_image(
        &env.db,
        OWNER_METADATA,
        &row,
        IMAGE_STILL,
        &format!("images/{row}/still.jpg"),
    )
    .await;
    let large = format!("/images/series/{}/episodes/1/2/still", series.id);
    let again = env
        .get(&format!("/api/v1/series/{}/episodes", series.id))
        .await;
    assert_eq!(again.json()["items"][1]["thumb_url"], thumb);
    assert_eq!(again.json()["items"][1]["still_url"], large);
    let got = env.get(&large).await;
    assert_eq!(got.status, 200);
    assert_eq!(got.body, b"large");
    let missing = env
        .get(&format!("/images/series/{}/episodes/1/3/still", series.id))
        .await;
    assert_eq!(missing.status, 404);
    let missing = env
        .get(&format!("/images/series/{}/episodes/1/3/thumb", series.id))
        .await;
    assert_eq!(missing.status, 404);

    let only = env
        .get(&format!("/api/v1/series/{}/episodes?season=2", series.id))
        .await;
    assert_eq!(only.item_count(), 1);
    assert_eq!(only.json()["seasons"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn episode_rows_without_a_file_are_listed_but_not_counted() {
    let env = env().await;
    let library = shows(&env.store).await;
    let series = super::series(&env.store, &library, "Dark", 0).await;
    let season = super::season(&env.store, &series, 1).await;
    let owned = super::episode(&env.store, &season, 1, "Owned").await;
    file_of(
        &env.store,
        OWNER_EPISODE,
        &owned.id,
        &library,
        "dark-s01e01.mkv",
        true,
    )
    .await;
    let mut aired = super::episode(&env.store, &season, 2, "Aired").await;
    aired.air_date = "2017-12-08".to_string();
    aired.match_status = "matched".to_string();
    env.store.save_episode(&mut aired).await.expect("aired");
    let mut future = super::episode(&env.store, &season, 3, "Future").await;
    future.air_date = "2999-01-01".to_string();
    future.match_status = "matched".to_string();
    env.store.save_episode(&mut future).await.expect("future");
    // A season that holds only rows without a file.
    let empty_season = super::season(&env.store, &series, 2).await;
    let mut lone = super::episode(&env.store, &empty_season, 1, "Lone").await;
    lone.air_date = "2018-01-01".to_string();
    env.store.save_episode(&mut lone).await.expect("lone");

    let reply = env
        .get(&format!("/api/v1/series/{}/episodes", series.id))
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let body = reply.json();
    let items = body["items"].as_array().expect("items");
    let view: Vec<(&str, &str)> = items
        .iter()
        .map(|i| {
            (
                i["title"].as_str().unwrap(),
                i["availability"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        view,
        [
            ("Owned", "available"),
            ("Aired", "missing"),
            ("Future", "unaired"),
            ("Lone", "missing"),
        ]
    );
    assert_eq!(items[1]["id"], aired.id, "a row without a file has an id");
    assert_eq!(items[1]["season_id"], season.id);
    assert_eq!(items[1]["playable"], false);
    assert!(items[0]["added_at"].is_string());
    assert!(items[1].get("added_at").is_none(), "no file, no added_at");
    let seasons = body["seasons"].as_array().expect("seasons");
    assert_eq!(
        (
            seasons[0]["episode_count"].as_i64(),
            seasons[0]["available_count"].as_i64()
        ),
        (Some(3), Some(1))
    );
    assert_eq!(
        (
            seasons[1]["episode_count"].as_i64(),
            seasons[1]["available_count"].as_i64()
        ),
        (Some(1), Some(0))
    );

    // The series detail carries the same counts per season.
    let detail = env.get(&format!("/api/v1/series/{}", series.id)).await;
    let detail = detail.json();
    let counts: Vec<(i64, i64)> = detail["seasons"]
        .as_array()
        .expect("seasons")
        .iter()
        .map(|s| {
            (
                s["episode_count"].as_i64().unwrap(),
                s["available_count"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(counts, [(3, 1), (1, 0)]);

    // The episode detail has a null added_at until a file arrives.
    let reply = env.get(&format!("/api/v1/episodes/{}", aired.id)).await;
    assert_eq!(reply.status, 200);
    assert!(reply.json()["added_at"].is_null());
    let reply = env.get(&format!("/api/v1/episodes/{}", owned.id)).await;
    assert!(reply.json()["added_at"].is_string());

    // Library counts: only episodes (and seasons, series) with a file.
    let counts = env
        .store
        .library_counts_for(&library.id)
        .await
        .expect("counts");
    assert_eq!((counts.series, counts.seasons, counts.episodes), (1, 1, 1));

    // The guide-url image route serves the episode row's own still first.
    env.write_file(&format!("images/{}/thumb.jpg", aired.id), b"own");
    insert_image(
        &env.db,
        OWNER_EPISODE,
        &aired.id,
        IMAGE_THUMB,
        &format!("images/{}/thumb.jpg", aired.id),
    )
    .await;
    let got = env
        .get(&format!("/images/series/{}/episodes/1/2/thumb", series.id))
        .await;
    assert_eq!((got.status, got.body.as_slice()), (200, b"own".as_slice()));
}

#[tokio::test]
async fn title_links_leave_out_episodes_without_a_file() {
    let env = env().await;
    let library = shows(&env.store).await;
    let series = super::series(&env.store, &library, "Dark", 0).await;
    let season = super::season(&env.store, &series, 1).await;
    let with_file = super::episode(&env.store, &season, 1, "One").await;
    let without = super::episode(&env.store, &season, 2, "Two").await;
    file_of(
        &env.store,
        OWNER_EPISODE,
        &with_file.id,
        &library,
        "dark-s01e01.mkv",
        true,
    )
    .await;
    for (number, episode) in [(1, &with_file), (2, &without)] {
        let mut title = TitleMetadata {
            kind: TITLE_EPISODE.to_string(),
            provider: "tmdb".to_string(),
            provider_id: format!("ep-{number}"),
            title: format!("Episode {number}"),
            ..TitleMetadata::default()
        };
        env.store
            .upsert_title_metadata(&mut title)
            .await
            .expect("title");
        env.store
            .link_metadata(OWNER_EPISODE, &episode.id, &title.id, &[])
            .await
            .expect("link");
        let links = env.store.title_links(&title.id).await.expect("links");
        let ids: Vec<&str> = links.iter().map(|l| l.owner_id.as_str()).collect();
        let want: Vec<&str> = if number == 1 {
            vec![&with_file.id]
        } else {
            vec![]
        };
        assert_eq!(ids, want, "links of episode {number}");
    }
}

#[tokio::test]
async fn episode_detail() {
    let env = env().await;
    let library = shows(&env.store).await;
    let series = super::series(&env.store, &library, "Dark", 0).await;
    let season = super::season(&env.store, &series, 1).await;
    let mut episode = Episode {
        series_id: series.id.clone(),
        season_id: season.id.clone(),
        number: 1,
        absolute_number: 101,
        title: "Secrets".to_string(),
        overview: "A child vanishes.".to_string(),
        air_date: "2017-12-01".to_string(),
        runtime_s: 3120,
        metadata_updated_at: Timestamp(1_700_000_000_000),
        ..Episode::default()
    };
    env.store.save_episode(&mut episode).await.expect("episode");
    set_episode_match_status(&env.db, &episode.id, MATCH_MANUAL).await;
    insert_external_id(&env.db, OWNER_EPISODE, &episode.id, "tmdb", "1234567").await;
    insert_image(
        &env.db,
        OWNER_EPISODE,
        &episode.id,
        IMAGE_THUMB,
        &format!("images/{}/thumb.jpg", episode.id),
    )
    .await;

    let mut live = VideoFile {
        owner_kind: OWNER_EPISODE.to_string(),
        owner_id: episode.id.clone(),
        library_id: library.id.clone(),
        rel_path: "secret/dark-s01e01-4k.mkv".to_string(),
        size: 12345,
        mtime: Timestamp(1_000),
        version: "v1".to_string(),
        edition: "4K".to_string(),
        container: "matroska".to_string(),
        duration_ms: 3_120_000,
        probed_at: Timestamp(2_000),
        ..VideoFile::default()
    };
    env.store
        .save_video_file(
            &mut live,
            &mut [
                Track {
                    r#type: "video".to_string(),
                    number: 1,
                    codec: "hevc".to_string(),
                    default: true,
                    width: 3840,
                    height: 2160,
                    ..Track::default()
                },
                Track {
                    r#type: "audio".to_string(),
                    number: 2,
                    codec: "eac3".to_string(),
                    language: "deu".to_string(),
                    title: "Surround".to_string(),
                    channels: 6,
                    ..Track::default()
                },
            ],
        )
        .await
        .expect("file");
    let mut old = VideoFile {
        owner_kind: OWNER_EPISODE.to_string(),
        owner_id: episode.id.clone(),
        library_id: library.id.clone(),
        rel_path: "secret/dark-s01e01-1080p.mkv".to_string(),
        size: 999,
        mtime: Timestamp(1_000),
        version: "v1".to_string(),
        ..VideoFile::default()
    };
    env.store
        .save_video_file(&mut old, &mut [])
        .await
        .expect("old file");
    env.store
        .mark_file_removed(&old.id, Timestamp(3_000))
        .await
        .expect("remove");

    let reply = env.get(&format!("/api/v1/episodes/{}", episode.id)).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let got = reply.json();
    for (key, want) in [
        ("id", episode.id.clone()),
        ("library_id", library.id.clone()),
        ("season_id", season.id.clone()),
        ("series_id", series.id.clone()),
        ("title", "Secrets".to_string()),
        ("overview", "A child vanishes.".to_string()),
        ("air_date", "2017-12-01".to_string()),
        ("match_status", MATCH_MANUAL.to_string()),
    ] {
        assert_eq!(got[key], want, "{key}");
    }
    assert_eq!(got["number"], 1);
    assert_eq!(got["absolute_number"], 101);
    assert_eq!(got["runtime_s"], 3120);
    assert_eq!(got["external_ids"]["tmdb"], "1234567");
    assert_eq!(got["external_ids"].as_object().expect("ids").len(), 1);
    assert_eq!(
        got["thumb_url"],
        format!("/images/episodes/{}/thumb", episode.id)
    );
    assert_eq!(got["metadata_updated_at"], "2023-11-14T22:13:20Z");
    assert_eq!(got["still_url"], got["thumb_url"], "the thumb stands in");
    env.write_file(&format!("images/{}/still.jpg", episode.id), b"large");
    insert_image(
        &env.db,
        OWNER_EPISODE,
        &episode.id,
        IMAGE_STILL,
        &format!("images/{}/still.jpg", episode.id),
    )
    .await;
    let large = format!("/images/episodes/{}/still", episode.id);
    let with_still = env.get(&format!("/api/v1/episodes/{}", episode.id)).await;
    assert_eq!(with_still.json()["still_url"], large);
    let image = env.get(&large).await;
    assert_eq!(image.status, 200);
    assert_eq!(image.body, b"large");
    env.write_file(&format!("images/{}/thumb.jpg", episode.id), b"small");
    std::fs::remove_file(
        env.data_dir
            .join(format!("images/{}/still.jpg", episode.id)),
    )
    .expect("evict still");
    let fallback = env.get(&large).await;
    assert_eq!(fallback.status, 200);
    assert_eq!(fallback.body, b"small");
    env.write_file(&format!("images/{}/still.jpg", episode.id), b"large");
    let images = env
        .store
        .list_images(OWNER_EPISODE, &episode.id)
        .await
        .expect("images");
    let still = images
        .iter()
        .find(|image| image.kind == IMAGE_STILL)
        .expect("still");
    let first_view = still.last_viewed_at.expect("view recorded");
    let recent = first_view.0 - 1_000;
    env.db
        .query("UPDATE images SET last_viewed_at = ? WHERE id = ?")
        .bind(recent)
        .bind(still.id.clone())
        .execute(env.db.db())
        .await
        .expect("set view");
    assert_eq!(env.get(&large).await.status, 200);
    let images = env
        .store
        .list_images(OWNER_EPISODE, &episode.id)
        .await
        .expect("images");
    assert_eq!(
        images
            .iter()
            .find(|image| image.kind == IMAGE_STILL)
            .unwrap()
            .last_viewed_at,
        Some(Timestamp(recent))
    );
    assert!(got["added_at"].as_str().is_some_and(|s| !s.is_empty()));
    let files = got["files"].as_array().expect("files");
    assert_eq!(files.len(), 1, "want the live file only");
    assert_eq!(files[0]["id"], live.id);
    assert_eq!(files[0]["edition"], "4K");
    assert_eq!(files[0]["duration_ms"], 3_120_000);
    assert_eq!(files[0]["size"], 12345);
    assert_eq!(files[0]["playable"], true);
    let tracks = files[0]["tracks"].as_array().expect("tracks");
    assert_eq!(tracks.len(), 2);
    let by_type: HashMap<&str, &serde_json::Value> = tracks
        .iter()
        .map(|track| (track["type"].as_str().unwrap_or_default(), track))
        .collect();
    let video = by_type["video"];
    assert_eq!(
        (
            video["number"].as_i64(),
            video["width"].as_i64(),
            video["height"].as_i64()
        ),
        (Some(1), Some(3840), Some(2160))
    );
    assert_eq!(video["codec"], "hevc");
    assert_eq!(video["default"], true);
    let audio = by_type["audio"];
    assert_eq!(audio["number"], 2);
    assert_eq!(audio["codec"], "eac3");
    assert_eq!(audio["language"], "deu");
    assert_eq!(audio["title"], "Surround");
    assert_eq!(audio["channels"], 6);
    assert_eq!(audio["default"], false);
    assert_eq!(audio["forced"], false);

    for key in [
        "id",
        "library_id",
        "season_id",
        "series_id",
        "number",
        "absolute_number",
        "title",
        "overview",
        "air_date",
        "runtime_s",
        "match_status",
        "external_ids",
        "thumb_url",
        "added_at",
        "metadata_updated_at",
        "files",
    ] {
        assert!(got.get(key).is_some(), "detail is missing {key:?}");
    }
    for key in ["external_ids", "files"] {
        assert!(!got[key].is_null(), "{key} is null");
    }
    let text = reply.text();
    for leak in [
        "rel_path",
        "secret/dark",
        library.root_path.as_str(),
        r#""version""#,
        r#""media_info""#,
        r#""mtime"#,
    ] {
        assert!(!text.contains(leak), "detail leaks {leak:?}");
    }
}

#[tokio::test]
async fn episode_detail_empty_lists_and_omitted_fields() {
    let env = env().await;
    let library = shows(&env.store).await;
    let series = super::series(&env.store, &library, "Bare", 0).await;
    let season = super::season(&env.store, &series, 1).await;
    let episode = super::episode(&env.store, &season, 1, "Pilot").await;

    let reply = env.get(&format!("/api/v1/episodes/{}", episode.id)).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let text = reply.text();
    assert!(text.contains(r#""files":[]"#), "{text}");
    assert!(text.contains(r#""external_ids":{}"#), "{text}");
    for omitted in ["thumb_url", "metadata_updated_at"] {
        assert!(
            !text.contains(&format!(r#""{omitted}""#)),
            "{omitted} is present: {text}"
        );
    }
}

#[tokio::test]
async fn episode_detail_not_found() {
    let env = env().await;
    let reply = env.get("/api/v1/episodes/no-such-episode").await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (404, "not_found")
    );
}

#[tokio::test]
async fn serve_show_images() {
    let env = env().await;
    let outside = env
        .data_dir
        .parent()
        .and_then(|x| x.parent())
        .expect("data dir parent")
        .join("outside.jpg");
    std::fs::write(&outside, b"outside").expect("outside file");
    let library = shows(&env.store).await;
    let series = super::series(&env.store, &library, "Dark", 0).await;
    let season = super::season(&env.store, &series, 1).await;
    let episode = super::episode(&env.store, &season, 1, "Secrets").await;

    let cases: Vec<(&str, &str, String, &str, String)> = vec![
        (
            "series poster",
            OWNER_SERIES,
            series.id.clone(),
            IMAGE_POSTER,
            format!("/images/series/{}/poster", series.id),
        ),
        (
            "series backdrop",
            OWNER_SERIES,
            series.id.clone(),
            IMAGE_BACKDROP,
            format!("/images/series/{}/backdrop", series.id),
        ),
        (
            "series logo",
            OWNER_SERIES,
            series.id.clone(),
            IMAGE_LOGO,
            format!("/images/series/{}/logo", series.id),
        ),
        (
            "season poster",
            OWNER_SEASON,
            season.id.clone(),
            IMAGE_POSTER,
            format!("/images/seasons/{}/poster", season.id),
        ),
        (
            "episode thumb",
            OWNER_EPISODE,
            episode.id.clone(),
            IMAGE_THUMB,
            format!("/images/episodes/{}/thumb", episode.id),
        ),
    ];
    for (name, owner_kind, owner_id, kind, target) in cases {
        let rel = format!("images/{owner_kind}s/{owner_id}.jpg");
        env.write_file(&rel, format!("{name} bytes").as_bytes());
        let image_id = insert_image(&env.db, owner_kind, &owner_id, kind, &rel).await;
        let reply = env.get(&target).await;
        assert_eq!(
            (reply.status, reply.text()),
            (200, format!("{name} bytes")),
            "GET {target}"
        );
        assert_eq!(reply.header(http::header::CONTENT_TYPE), "image/jpeg");
        assert_eq!(reply.header(http::header::ETAG), format!("\"{image_id}\""));
        let request = http::Request::builder()
            .method(Method::GET)
            .uri(&target)
            .header("X-User", "harness")
            .header(http::header::IF_NONE_MATCH, format!("\"{image_id}\""))
            .body(axum::body::Body::empty())
            .expect("request");
        let response = env.router.clone().oneshot(request).await.expect("response");
        assert_eq!(response.status(), 304, "conditional GET {target}");
    }

    let other = super::series(&env.store, &library, "No Poster", 0).await;
    let reply = env
        .get(&format!("/images/series/{}/poster", other.id))
        .await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (404, "not_found")
    );

    // Unsafe and missing paths.
    insert_image(
        &env.db,
        OWNER_SERIES,
        &series.id,
        IMAGE_BACKDROP,
        "../../outside.jpg",
    )
    .await;
    let reply = env
        .get(&format!("/images/series/{}/backdrop", series.id))
        .await;
    assert_eq!(reply.status, 404, "relative escape");
    let absolute = std::fs::canonicalize(&outside).expect("canonical");
    insert_image(
        &env.db,
        OWNER_SEASON,
        &season.id,
        IMAGE_POSTER,
        &absolute.to_string_lossy(),
    )
    .await;
    let reply = env
        .get(&format!("/images/seasons/{}/poster", season.id))
        .await;
    assert_eq!(reply.status, 404, "absolute escape");
    insert_image(
        &env.db,
        OWNER_EPISODE,
        &episode.id,
        IMAGE_THUMB,
        &format!("images/{}/missing.jpg", episode.id),
    )
    .await;
    let reply = env
        .get(&format!("/images/episodes/{}/thumb", episode.id))
        .await;
    assert_eq!(reply.status, 404, "missing file");
}

#[tokio::test]
async fn list_titles_follows_library_kind() {
    let env = env().await;
    let movies = films(&env.store).await;
    let shows = shows(&env.store).await;
    let heat = super::movie(&env.store, &movies, "Heat", 0).await;
    super::file(&env.store, &movies, &heat, "heat.mkv").await;
    playable_series(&env.store, &shows, "Dark").await;

    for (library, kind, want) in [(&movies, "movie", "Heat"), (&shows, "series", "Dark")] {
        let reply = env
            .get(&format!("/api/v1/libraries/{}/titles", library.id))
            .await;
        assert_eq!(reply.status, 200, "{}", reply.text());
        let items = reply.json()["items"].clone();
        let items = items.as_array().expect("items");
        assert_eq!(items.len(), 1, "{}", reply.text());
        assert_eq!(items[0]["kind"], kind);
        assert_eq!(items[0]["title"], want);
    }
}

#[tokio::test]
async fn library_list_holds_monitored_titles_without_a_file() {
    let env = env().await;
    let movies = films(&env.store).await;
    let shows = shows(&env.store).await;
    let heat = super::movie(&env.store, &movies, "Heat", 0).await;
    super::file(&env.store, &movies, &heat, "heat.mkv").await;
    let wanted_movie = super::movie(&env.store, &movies, "Wanted Movie", 0).await;
    let wanted_series = super::series(&env.store, &shows, "Wanted Show", 0).await;
    super::series(&env.store, &shows, "Idle Show", 0).await;
    playable_series(&env.store, &shows, "Dark").await;
    env.db
        .query("UPDATE movies SET monitored = TRUE WHERE id = ?")
        .bind(wanted_movie.id.clone())
        .execute(env.db.db())
        .await
        .expect("monitor movie");
    env.db
        .query("UPDATE series SET monitored = TRUE WHERE id = ?")
        .bind(wanted_series.id.clone())
        .execute(env.db.db())
        .await
        .expect("monitor series");

    for (library, want) in [
        (&movies, vec![("Heat", true), ("Wanted Movie", false)]),
        (&shows, vec![("Dark", true), ("Wanted Show", false)]),
    ] {
        let reply = env
            .get(&format!(
                "/api/v1/libraries/{}/titles?sort=title",
                library.id
            ))
            .await;
        assert_eq!(reply.status, 200, "{}", reply.text());
        let items = reply.json()["items"].clone();
        let got: Vec<(String, bool)> = items
            .as_array()
            .expect("items")
            .iter()
            .map(|i| {
                (
                    i["title"].as_str().unwrap().to_string(),
                    i["available"].as_bool().unwrap(),
                )
            })
            .collect();
        let want: Vec<(String, bool)> = want.into_iter().map(|(t, a)| (t.to_string(), a)).collect();
        assert_eq!(got, want, "{}", reply.text());
    }

    // The cross-library list stays files-only.
    let reply = env.get("/api/v1/titles").await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let mut titles = reply.titles();
    titles.sort();
    assert_eq!(titles, vec!["Dark", "Heat"]);

    // `requested=true` opts a library page in on the cross-library route.
    for (library, want) in [
        (&movies, vec![("Heat", true), ("Wanted Movie", false)]),
        (&shows, vec![("Dark", true), ("Wanted Show", false)]),
    ] {
        let reply = env
            .get(&format!(
                "/api/v1/titles?library_id={}&requested=true&sort=title",
                library.id
            ))
            .await;
        assert_eq!(reply.status, 200, "{}", reply.text());
        let got: Vec<(String, bool)> = reply.json()["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|i| {
                (
                    i["title"].as_str().unwrap().to_string(),
                    i["available"].as_bool().unwrap(),
                )
            })
            .collect();
        let want: Vec<(String, bool)> = want.into_iter().map(|(t, a)| (t.to_string(), a)).collect();
        assert_eq!(got, want, "{}", reply.text());
        // Without the flag, the same library lists only titles with a file.
        let reply = env
            .get(&format!("/api/v1/titles?library_id={}", library.id))
            .await;
        assert_eq!(reply.titles().len(), 1, "{}", reply.text());
    }

    // The library's series count includes the monitored series without a file.
    let counts = env
        .store
        .library_counts_for(&shows.id)
        .await
        .expect("counts");
    assert_eq!(counts.series, 2);
}

#[tokio::test]
async fn series_languages() {
    let env = env().await;
    let library = shows(&env.store).await;
    let series = super::series(&env.store, &library, "Test", 0).await;
    let add = |number: i64, language: &'static str, removed: bool, probed: bool| {
        let store = Arc::clone(&env.store);
        let library = library.clone();
        let series = series.clone();
        async move {
            let season = super::season(&store, &series, number).await;
            let episode = super::episode(&store, &season, 1, "Episode").await;
            let mut file = file_of(
                &store,
                OWNER_EPISODE,
                &episode.id,
                &library,
                &format!("{number}.mkv"),
                probed,
            )
            .await;
            store
                .save_video_file(
                    &mut file,
                    &mut [
                        Track {
                            r#type: "audio".to_string(),
                            number: 1,
                            language: language.to_string(),
                            ..Track::default()
                        },
                        Track {
                            r#type: "subtitle".to_string(),
                            number: 1,
                            language: "eng".to_string(),
                            ..Track::default()
                        },
                        Track {
                            r#type: "subtitle".to_string(),
                            number: 2,
                            language: "und".to_string(),
                            ..Track::default()
                        },
                    ],
                )
                .await
                .expect("tracks");
            if removed {
                store
                    .mark_file_removed(&file.id, Timestamp(3_000))
                    .await
                    .expect("remove");
            }
        }
    };
    add(1, "eng", false, true).await;
    add(2, "en", false, true).await;
    add(3, "jpn", false, true).await;
    add(4, "fra", true, true).await;
    add(5, "deu", false, false).await;

    let reply = env
        .get(&format!("/api/v1/series/{}/languages", series.id))
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(
        reply.json()["audio"],
        serde_json::json!(["en", "ja"]),
        "{}",
        reply.text()
    );
    assert_eq!(reply.json()["subtitle"], serde_json::json!(["en"]));

    let reply = env.get("/api/v1/series/missing/languages").await;
    assert_eq!(reply.status, 404);
}

// --- cache tests -------------------------------------------------------

#[tokio::test]
async fn titles_answer_304_while_unchanged() {
    let env = env().await;
    seed_titles(&env).await;

    let etag = etag_of(&env, "", "/api/v1/titles").await;
    let reply = conditional(&env, "", "/api/v1/titles", &etag).await;
    assert_eq!(reply.status, 304, "want an empty 304");
    assert!(reply.body.is_empty());
    assert_eq!(reply.header(http::header::ETAG), etag);
    assert_eq!(
        reply.header(http::header::CACHE_CONTROL),
        "private, no-cache"
    );
    let reply = conditional(&env, "", "/api/v1/titles", "\"other\"").await;
    assert_eq!(reply.status, 200, "a different ETag");
}

#[tokio::test]
async fn rows_answer_304_without_running_the_query() {
    let env = env().await;
    seed_titles(&env).await;

    // tag reads title_tags. Once that table is gone the query fails, so only a
    // 304 that skips the query can still answer.
    let target = "/api/v1/rows/just_added?tag=favourite";
    let etag = etag_of(&env, "", target).await;
    env.db.execute("DROP TABLE title_tags").await.expect("drop");
    let reply = conditional(&env, "", target, &etag).await;
    assert_eq!(reply.status, 304, "304 without the query: {}", reply.text());
    let reply = env.get(target).await;
    assert_eq!(reply.status, 500, "the query without a tag table");
}

/// Go's metadata write moved the library stamp as well; that assertion is
/// step 5 (the metadata step is not ported).
#[tokio::test]
async fn title_etag_changes_when_a_library_changes() {
    let env = env().await;
    let (films, _, _) = seed_titles(&env).await;

    let target = format!("/api/v1/libraries/{}/titles?sort=added_desc", films.id);
    let before = etag_of(&env, "", &target).await;

    // A new title in the library: a scan writes it.
    let mut movie = Movie {
        library_id: films.id.clone(),
        title: "Echo".to_string(),
        sort_title: "Echo".to_string(),
        ..Movie::default()
    };
    env.store.create_movie(&mut movie).await.expect("movie");
    let reply = conditional(&env, "", &target, &before).await;
    assert_eq!(reply.status, 200, "after a new title: {}", reply.text());
    let after = etag_of(&env, "", &target).await;
    assert_ne!(after, before, "the ETag did not change after a new title");

    // A metadata write moves the stamp too, even though no title is added.
    let update = crate::MovieUpdate {
        title: "Echo".to_string(),
        sort_title: "Echo".to_string(),
        ratings: r#"[{"source":"tmdb","value":8,"votes":1}]"#.to_string(),
        match_status: crate::MATCH_MATCHED.to_string(),
        ..crate::MovieUpdate::default()
    };
    env.store
        .apply_movie_metadata(&movie.id, &update)
        .await
        .expect("metadata");
    assert_ne!(
        etag_of(&env, "", &target).await,
        after,
        "the ETag did not change after a metadata write"
    );

    // A library edit and a scan finishing move the stamp as well.
    let edited = etag_of(&env, "", &target).await;
    env.store
        .update_library(
            &films.id,
            &LibraryPatch {
                name: Some("Films renamed".to_string()),
                ..LibraryPatch::default()
            },
        )
        .await
        .expect("rename");
    assert_ne!(
        etag_of(&env, "", &target).await,
        edited,
        "the ETag did not change after a library edit"
    );
    let edited = etag_of(&env, "", &target).await;
    env.store
        .touch_scan(&films.id, Timestamp::now())
        .await
        .expect("scan");
    assert_ne!(
        etag_of(&env, "", &target).await,
        edited,
        "the ETag did not change after a scan"
    );
}

fn poster(path: &str) -> Image {
    Image {
        file_path: path.to_string(),
        ..Image::default()
    }
}

/// The libraries the changes since the last call name, each once.
fn announced(
    rx: &mut tokio::sync::broadcast::Receiver<moss_platform::changes::Batch>,
) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    while let Ok(batch) = rx.try_recv() {
        for change in batch.iter() {
            if change.kind == moss_platform::changes::Kind::Library {
                out.insert(change.id.clone());
            }
        }
    }
    out
}

/// A list fetched between a title's metadata and its poster must not
/// validate any more once the poster is stored, in every library that holds
/// the title.
#[tokio::test]
async fn a_stored_poster_reaches_the_lists_of_every_library_that_shows_it() {
    let env = env().await;
    let films = films(&env.store).await;
    let films_b = library_named(&env.store, "Films B", KIND_MOVIES).await;
    let other = library_named(&env.store, "Films C", KIND_MOVIES).await;
    let shows = shows(&env.store).await;
    let mut title = crate::TitleMetadata {
        kind: TITLE_MOVIE.to_string(),
        provider: "tmdb".to_string(),
        provider_id: "1".to_string(),
        title: "Alpha".to_string(),
        ..crate::TitleMetadata::default()
    };
    env.store.upsert_title_metadata(&mut title).await.unwrap();
    for library in [&films, &films_b] {
        let movie = super::movie(&env.store, library, "Alpha", 0).await;
        super::file(&env.store, library, &movie, "Alpha.mkv").await;
        env.store
            .link_metadata(OWNER_MOVIE, &movie.id, &title.id, &[])
            .await
            .expect("link");
    }
    let targets = [
        "/api/v1/rows/just_added".to_string(),
        format!("/api/v1/libraries/{}/titles", films.id),
        format!("/api/v1/libraries/{}/titles", films_b.id),
    ];
    let mut etags = Vec::new();
    for target in &targets {
        etags.push(etag_of(&env, "", target).await);
    }
    let unrelated = format!("/api/v1/libraries/{}/titles", other.id);
    let unrelated_etag = etag_of(&env, "", &unrelated).await;

    let mut rx = env.db.db().changes().subscribe();
    env.store
        .replace_images(OWNER_METADATA, &title.id, IMAGE_POSTER, &[poster("a.jpg")])
        .await
        .expect("poster");
    assert_eq!(
        announced(&mut rx),
        [films.id.clone(), films_b.id.clone()].into()
    );
    for (target, etag) in targets.iter().zip(&etags) {
        let reply = conditional(&env, "", target, etag).await;
        assert_eq!(reply.status, 200, "{target}");
        let url = reply.json()["items"][0]["poster_url"].clone();
        assert!(
            url.as_str().is_some_and(|url| url.ends_with("/poster")),
            "{target}: {url}"
        );
    }
    let reply = conditional(&env, "", &unrelated, &unrelated_etag).await;
    assert_eq!(reply.status, 304, "a library without the title");

    // A season's and an episode's art count for the library of the show; its
    // metadata row stands under the show's.
    let series = playable_series(&env.store, &shows, "Delta").await;
    let mut show = crate::TitleMetadata {
        kind: TITLE_SERIES.to_string(),
        provider_id: "2".to_string(),
        id: String::new(),
        ..title.clone()
    };
    env.store.upsert_title_metadata(&mut show).await.unwrap();
    let mut season = crate::TitleMetadata {
        kind: crate::TITLE_SEASON.to_string(),
        provider_id: "2/s1".to_string(),
        parent_id: show.id.clone(),
        id: String::new(),
        ..title.clone()
    };
    env.store.upsert_title_metadata(&mut season).await.unwrap();
    announced(&mut rx);
    let linked = env
        .store
        .link_metadata(OWNER_SERIES, &series.id, &show.id, &[])
        .await
        .expect("link");
    assert_eq!(announced(&mut rx), [shows.id.clone()].into(), "a link");
    let stored = env.store.list_seasons(&linked).await.unwrap();
    for (kind, id) in [
        (OWNER_METADATA, &show.id),
        (OWNER_METADATA, &season.id),
        (OWNER_SEASON, &stored[0].id),
        (OWNER_SERIES, &linked),
    ] {
        env.store
            .replace_images(kind, id, IMAGE_POSTER, &[poster("b.jpg")])
            .await
            .expect("image");
        assert_eq!(announced(&mut rx), [shows.id.clone()].into(), "{kind}");
    }
    env.store
        .replace_images(OWNER_PERSON, "p1", crate::IMAGE_PROFILE, &[poster("p.jpg")])
        .await
        .expect("photo");
    assert!(announced(&mut rx).is_empty(), "a person is in no library");
}

/// A link changes what a list shows: the title's id and shared artwork.
#[tokio::test]
async fn a_link_to_stored_artwork_changes_the_etag() {
    let env = env().await;
    let (films, _, _) = seed_titles(&env).await;
    let mut title = crate::TitleMetadata {
        kind: TITLE_MOVIE.to_string(),
        provider: "tmdb".to_string(),
        provider_id: "1".to_string(),
        title: "Alpha".to_string(),
        ..crate::TitleMetadata::default()
    };
    env.store.upsert_title_metadata(&mut title).await.unwrap();
    env.store
        .replace_images(OWNER_METADATA, &title.id, IMAGE_POSTER, &[poster("a.jpg")])
        .await
        .expect("poster");
    let target = format!("/api/v1/libraries/{}/titles", films.id);
    let before = etag_of(&env, "", &target).await;
    let alpha = env.store.find_movie(&films.id, "Alpha", 0).await.unwrap();
    env.store
        .link_metadata(OWNER_MOVIE, &alpha.id, &title.id, &[])
        .await
        .expect("link");
    let reply = conditional(&env, "", &target, &before).await;
    assert_eq!(reply.status, 200);
    let items = reply.json()["items"].clone();
    assert_eq!(items[0]["metadata_id"], title.id);
    assert!(items[0]["poster_url"]
        .as_str()
        .is_some_and(|u| !u.is_empty()));
}

/// Every committed write to a library's titles names the library.
#[tokio::test]
async fn a_write_to_a_title_announces_its_library() {
    let env = env().await;
    let films = films(&env.store).await;
    library_named(&env.store, "Films B", KIND_MOVIES).await;
    let want = std::collections::BTreeSet::from([films.id.clone()]);
    let mut rx = env.db.db().changes().subscribe();

    let movie = super::movie(&env.store, &films, "Alpha", 0).await;
    assert_eq!(announced(&mut rx), want, "a new title");
    let file = super::file(&env.store, &films, &movie, "Alpha.mkv").await;
    assert_eq!(announced(&mut rx), want, "a new file");
    env.store
        .apply_movie_metadata(&movie.id, &crate::MovieUpdate::default())
        .await
        .expect("metadata");
    assert_eq!(announced(&mut rx), want, "its metadata");
    env.store
        .replace_credits(OWNER_MOVIE, &movie.id, "tmdb", &[])
        .await
        .expect("credits");
    assert_eq!(announced(&mut rx), want, "its credits");
    env.store
        .mark_file_removed(&file.id, Timestamp::now())
        .await
        .expect("remove");
    assert_eq!(announced(&mut rx), want, "a removed file");
    env.store
        .delete_movie(&movie.id, &[])
        .await
        .expect("delete");
    assert_eq!(announced(&mut rx), want, "a deleted title");
}

#[tokio::test]
async fn title_etag_changes_when_access_changes() {
    let access = FixedAccess::default();
    let env = env_with(Some(Arc::new(access.clone()))).await;
    let (films, films_b, _) = seed_titles(&env).await;
    access.set("u1", vec![films.id.clone()]);

    let before = etag_of(&env, "u1", "/api/v1/titles").await;
    // Granting films B to u1 changes what the list holds, so the tag changes.
    access.set("u1", vec![films.id.clone(), films_b.id.clone()]);
    assert_ne!(
        etag_of(&env, "u1", "/api/v1/titles").await,
        before,
        "the ETag did not change when the user gained a library"
    );
    // Another user's view of the same request is not affected by u1's grants.
    access.set("u2", vec![films.id.clone()]);
    assert_ne!(
        etag_of(&env, "u2", "/api/v1/titles").await,
        etag_of(&env, "u1", "/api/v1/titles").await,
        "two users with different libraries share an ETag"
    );
}

/// Fetches `target` and returns its ETag, checking the caching headers.
async fn etag_of(env: &Env, user: &str, target: &str) -> String {
    let reply = if user.is_empty() {
        env.get(target).await
    } else {
        env.get_as(user, target).await
    };
    assert_eq!(reply.status, 200, "{target} = {}", reply.status);
    assert_eq!(
        reply.header(http::header::CACHE_CONTROL),
        "private, no-cache",
        "{target}"
    );
    let etag = reply.header(http::header::ETAG);
    assert!(!etag.is_empty(), "{target} has no ETag");
    etag
}

/// Fetches `target` as `user` with `If-None-Match: etag`.
async fn conditional(env: &Env, user: &str, target: &str, etag: &str) -> Reply {
    let mut builder = http::Request::builder()
        .method(Method::GET)
        .uri(target)
        .header(http::header::IF_NONE_MATCH, etag);
    // The Go tests sent no header for the anonymous case; the harness needs a
    // signed-in user for the route gate, and `""` means the shared one.
    builder = builder.header("X-User", if user.is_empty() { "harness" } else { user });
    let request = builder.body(axum::body::Body::empty()).expect("request");
    let response = env.router.clone().oneshot(request).await.expect("response");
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

// --- one connection per request (handoff O34) ---------------------------

/// The title lists, rows and detail handlers hold one connection for the whole
/// request: the profile measured three worker round trips per statement, and a
/// hand-off per statement is what that was (docs/rust-port-step11-plan.md, P2).
#[tokio::test]
async fn a_detail_request_holds_one_connection() {
    let env = env().await;
    let films = films(&env.store).await;
    let movie = super::movie(&env.store, &films, "Solo", 1977).await;
    super::probed_file(&env.store, &films, &movie, "solo.mkv").await;

    let before = env.db.db().acquires();
    let reply = env.get(&format!("/api/v1/movies/{}", movie.id)).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(
        env.db.db().acquires() - before,
        1,
        "movie detail: one connection for its seven statements"
    );

    let shows = shows(&env.store).await;
    let series = playable_series(&env.store, &shows, "Delta").await;
    let before = env.db.db().acquires();
    let reply = env.get(&format!("/api/v1/series/{}", series.id)).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(
        env.db.db().acquires() - before,
        1,
        "series detail: one connection"
    );
}

/// The three titles routes: the stamps their ETag needs and the page itself are
/// one connection and three statements (P2, P3).
#[tokio::test]
async fn a_titles_page_holds_one_connection() {
    let env = env().await;
    let (films, _, _) = seed_titles(&env).await;

    let before = env.db.db().acquires();
    let reply = env.get("/api/v1/titles?limit=50").await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(
        env.db.db().acquires() - before,
        1,
        "the all-titles page: one connection"
    );

    let before = env.db.db().acquires();
    let reply = env
        .get(&format!("/api/v1/libraries/{}/titles?limit=50", films.id))
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(
        env.db.db().acquires() - before,
        1,
        "a library's titles page: one connection"
    );

    let before = env.db.db().acquires();
    let reply = env.get("/api/v1/rows/just_added?limit=50").await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(env.db.db().acquires() - before, 1, "a row: one connection");
}

#[tokio::test]
async fn deleting_a_title_changes_the_row_etag() {
    let env = env().await;
    let (_, shows) = seed_rows(&env).await;
    let extra = playable_series(&env.store, &shows, "Echo").await;

    let target = "/api/v1/rows/just_added";
    let before = env.get(target).await;
    assert_eq!(before.status, 200, "{}", before.text());
    assert!(before.titles().contains(&"Echo".to_string()));
    let old = before.header(http::header::ETAG);

    env.store
        .delete_series(&extra.id, &[])
        .await
        .expect("delete series");

    let after = conditional(&env, "", target, &old).await;
    assert_eq!(after.status, 200, "a stale ETag must not answer 304");
    let fresh = after.header(http::header::ETAG);
    assert_ne!(fresh, old, "the ETag did not change after a delete");
    assert!(!after.titles().contains(&"Echo".to_string()));

    let same = conditional(&env, "", target, &fresh).await;
    assert_eq!(same.status, 304, "an unchanged list answers 304");
}

/// Stores two credits on `movie_id`: "Has Photo" (with a stored photo file)
/// and "No Photo". Returns the first person's id.
async fn credits_with_photo(env: &Env, movie_id: &str, photo: &[u8]) -> String {
    let credit = |id: &str, name: &str, order: i64| Credit {
        provider: "tmdb".to_string(),
        provider_id: id.to_string(),
        credit_id: format!("c{id}"),
        name: name.to_string(),
        profile_url: format!("https://img.example/w185/{id}.jpg"),
        kind: "cast".to_string(),
        order: Some(order),
        ..Credit::default()
    };
    let people = env
        .store
        .replace_credits(
            OWNER_MOVIE,
            movie_id,
            "tmdb",
            &[credit("1", "Has Photo", 0), credit("2", "No Photo", 1)],
        )
        .await
        .expect("credits");
    let person = people[0].person_id.clone();
    let rel = format!("images/{person}/profile.jpg");
    env.write_file(&rel, photo);
    insert_image(&env.db, OWNER_PERSON, &person, IMAGE_PROFILE, &rel).await;
    person
}

#[tokio::test]
async fn credits_carry_the_photo_url() {
    let env = env().await;
    let library = films(&env.store).await;
    let movie = super::movie(&env.store, &library, "Cast", 0).await;
    let person = credits_with_photo(&env, &movie.id, &jpeg(10, 10)).await;
    let reply = env.get(&format!("/api/v1/movies/{}", movie.id)).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let cast = reply.json()["cast"].clone();
    assert_eq!(cast[0]["name"], "Has Photo");
    assert_eq!(
        cast[0]["profile_url"],
        format!("/images/people/{person}/profile")
    );
    assert_eq!(cast[1]["name"], "No Photo");
    assert_eq!(cast[1]["profile_url"], "");
    assert!(cast[0].get("profile_path").is_none());
}

#[tokio::test]
async fn person_photo_route() {
    let env = env_with(Some(Arc::new(FixedAccess::default()))).await;
    let library = films(&env.store).await;
    let movie = super::movie(&env.store, &library, "Cast", 0).await;
    let original = jpeg(400, 600);
    let person = credits_with_photo(&env, &movie.id, &original).await;
    let route = format!("/images/people/{person}/profile");

    let reply = env.call(Method::GET, &route, None, false, None).await;
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        (401, "unauthenticated")
    );
    // A user who sees no library still sees the photo: it is provider data.
    let reply = env.get_as("stranger", &route).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.body, original);
    assert_eq!(reply.header(http::header::CONTENT_TYPE), "image/jpeg");
    assert_eq!(
        reply.header(http::header::CACHE_CONTROL),
        "private, max-age=3600"
    );
    let reply = env.get_as("stranger", &format!("{route}?w=320")).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(size_of(&reply), (320, 480));
    let reply = env.get_as("stranger", &format!("{route}?w=x")).await;
    assert_eq!(reply.status, 400, "{}", reply.text());

    let stored = env
        .store
        .list_credits(OWNER_MOVIE, &movie.id, "cast", 10)
        .await
        .expect("credits");
    let without = &stored[1].person_id;
    let reply = env
        .get_as("stranger", &format!("/images/people/{without}/profile"))
        .await;
    assert_eq!(reply.status, 404, "{}", reply.text());
    let reply = env
        .get_as("stranger", "/images/people/nobody/profile")
        .await;
    assert_eq!(reply.status, 404, "{}", reply.text());
}
