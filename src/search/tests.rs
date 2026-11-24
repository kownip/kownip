//! The Go tests of `internal/catalog/search`, ported. One module per Go test
//! file:
//!
//! - this one: `index_test.go`, `discovery_test.go` and `metadata_test.go`'s
//!   store half, plus the fixtures all of them share;
//! - `http_tests`: `http_test.go` and `online_test.go`;
//! - `tasks_tests`: `tasks_test.go`.

use std::sync::Arc;

use super::query::{KIND_EPISODE, KIND_LIBRARY, KIND_MOVIE, KIND_SERIES};
use super::*;
use crate::catalog::{
    Episode, EpisodeUpdate, Library, LibraryPatch, Movie, MovieQuery, MovieUpdate, Season, Series,
    SeriesQuery, SeriesUpdate, Store, TitleMetadata, VideoFile, KIND_MOVIES, KIND_SHOWS,
    MATCH_MANUAL, OWNER_EPISODE, OWNER_MOVIE,
};
use crate::platform::db::dbtest;
use crate::timestamp::Timestamp;

/// A search environment: a migrated database, the catalog over it and the
/// index keeping up with it.
pub(crate) struct Env {
    pub(crate) db: dbtest::TestDb,
    pub(crate) store: Arc<Store>,
    pub(crate) index: Arc<Index>,
}

pub(crate) async fn new_env() -> Env {
    let db = dbtest::open_test_db().await;
    let index = Arc::new(Index::new(db.db().clone()));
    index.ensure_schema().await.expect("search schema");
    let mut store = Store::new(db.db().clone());
    store.set_indexer(Some(Arc::clone(&index) as Arc<dyn crate::catalog::Indexer>));
    Env {
        db,
        store: Arc::new(store),
        index,
    }
}

impl Env {
    pub(crate) async fn library(&self, name: &str, kind: &str) -> Library {
        let mut library = Library {
            name: name.to_string(),
            kind: kind.to_string(),
            root_path: format!("/media/{name}"),
            ..Library::default()
        };
        self.store
            .create_library(&mut library)
            .await
            .expect("library");
        library
    }

    /// Turns the store's indexer off (as after restoring a database from
    /// before the index existed) or back on.
    pub(crate) async fn set_indexer(&mut self, on: bool) {
        let mut store = Store::new(self.db.db().clone());
        if on {
            store.set_indexer(Some(
                Arc::clone(&self.index) as Arc<dyn crate::catalog::Indexer>
            ));
        }
        self.store = Arc::new(store);
    }

    /// Creates a matched movie with one live file.
    pub(crate) async fn movie(
        &self,
        library: &Library,
        title: &str,
        year: i64,
        update: MovieUpdate,
    ) -> Movie {
        let movie = self.unmatched_movie(library, title, year).await;
        let update = MovieUpdate {
            title: title.to_string(),
            year,
            sort_title: if update.sort_title.is_empty() {
                title.to_lowercase()
            } else {
                update.sort_title
            },
            ..update
        };
        self.store
            .apply_movie_metadata(&movie.id, &update)
            .await
            .expect("apply metadata");
        movie
    }

    pub(crate) async fn unmatched_movie(&self, library: &Library, title: &str, year: i64) -> Movie {
        let mut movie = Movie {
            library_id: library.id.clone(),
            title: title.to_string(),
            sort_title: title.to_lowercase(),
            year,
            ..Movie::default()
        };
        self.store.create_movie(&mut movie).await.expect("movie");
        self.file(
            library,
            OWNER_MOVIE,
            &movie.id,
            &format!("{title} ({year}).mkv"),
        )
        .await;
        movie
    }

    pub(crate) async fn file(
        &self,
        library: &Library,
        owner_kind: &str,
        owner_id: &str,
        rel: &str,
    ) -> VideoFile {
        let mut file = VideoFile {
            owner_kind: owner_kind.to_string(),
            owner_id: owner_id.to_string(),
            library_id: library.id.clone(),
            rel_path: rel.to_string(),
            size: 1,
            mtime: Timestamp(1),
            version: "v1".to_string(),
            probed_at: Timestamp(2),
            ..VideoFile::default()
        };
        self.store
            .save_video_file(&mut file, &mut [])
            .await
            .expect("file");
        file
    }

    /// Creates a matched series with matched episodes, each with a live file.
    /// `titles[i]` is episode `i + 1` of season 1.
    pub(crate) async fn series(
        &self,
        library: &Library,
        title: &str,
        year: i64,
        titles: &[&str],
    ) -> (Series, Vec<Episode>) {
        let mut series = Series {
            library_id: library.id.clone(),
            title: title.to_string(),
            sort_title: title.to_lowercase(),
            year,
            ..Series::default()
        };
        self.store.create_series(&mut series).await.expect("series");
        self.store
            .apply_series_metadata(
                &series.id,
                &SeriesUpdate {
                    title: title.to_string(),
                    sort_title: title.to_lowercase(),
                    year,
                    ..SeriesUpdate::default()
                },
            )
            .await
            .expect("series metadata");
        let mut season = Season {
            series_id: series.id.clone(),
            number: 1,
            ..Season::default()
        };
        self.store.create_season(&mut season).await.expect("season");
        let mut episodes = Vec::new();
        for (i, episode_title) in titles.iter().enumerate() {
            let mut episode = Episode {
                season_id: season.id.clone(),
                series_id: series.id.clone(),
                number: i as i64 + 1,
                title: episode_title.to_string(),
                ..Episode::default()
            };
            self.store
                .save_episode(&mut episode)
                .await
                .expect("episode");
            self.store
                .apply_episode_metadata(
                    &episode.id,
                    &EpisodeUpdate {
                        title: episode_title.to_string(),
                        air_date: "2008-01-20".to_string(),
                        ..EpisodeUpdate::default()
                    },
                )
                .await
                .expect("episode metadata");
            self.file(
                library,
                OWNER_EPISODE,
                &episode.id,
                &format!("{title}/{episode_title}.mkv"),
            )
            .await;
            episodes.push(episode);
        }
        (series, episodes)
    }

    pub(crate) async fn search(&self, mut q: Query) -> Page {
        if q.limit == 0 {
            q.limit = 50;
        }
        if !q.scope.all && q.scope.libraries.is_empty() {
            q.scope.all = true;
        }
        self.index
            .search(&q)
            .await
            .unwrap_or_else(|e| panic!("Search({:?}): {e}", q.text))
    }

    pub(crate) async fn want_titles(&self, q: &str, want: &[&str]) {
        let page = self.search(Query::text(q)).await;
        let got = titles(&page);
        let want: Vec<String> = want.iter().map(|s| (*s).to_string()).collect();
        assert_eq!(got, want, "search {q:?}");
    }
}

impl Query {
    /// A query for `text` with every other field default.
    pub(crate) fn text(text: &str) -> Query {
        Query {
            text: text.to_string(),
            ..Query::default()
        }
    }
}

pub(crate) fn titles(page: &Page) -> Vec<String> {
    page.hits.iter().map(|h| h.title.clone()).collect()
}

/// Lists hits as `title@library`, or `title@discovery`.
pub(crate) fn described(page: &Page) -> Vec<String> {
    page.hits
        .iter()
        .map(|h| {
            let where_ = if h.discovery {
                "discovery".to_string()
            } else {
                h.library_name.clone()
            };
            format!("{}@{}", h.title, where_)
        })
        .collect()
}

// --- index_test.go -----------------------------------------------------------

#[tokio::test]
async fn relevance() {
    let e = new_env().await;
    let films = e.library("Films", KIND_MOVIES).await;
    let shows = e.library("Shows", KIND_SHOWS).await;
    e.library("Bat Cave", KIND_MOVIES).await;

    e.movie(&films, "The Bat Whisperer", 2001, MovieUpdate::default())
        .await;
    e.movie(&films, "Batman", 1989, MovieUpdate::default())
        .await;
    e.movie(&films, "Batman Returns", 1992, MovieUpdate::default())
        .await;
    e.movie(&films, "Combat Zone", 1999, MovieUpdate::default())
        .await;
    e.movie(
        &films,
        "Night Watch",
        2004,
        MovieUpdate {
            overview: "A vampire hunter stalks the bat people of Moscow.".to_string(),
            ..MovieUpdate::default()
        },
    )
    .await;
    e.movie(
        &films,
        "Amélie",
        2001,
        MovieUpdate {
            original_title: "Le Fabuleux Destin d'Amélie Poulain".to_string(),
            ..MovieUpdate::default()
        },
    )
    .await;
    e.movie(
        &films,
        "Spider-Man: Far From Home",
        2019,
        MovieUpdate::default(),
    )
    .await;
    e.movie(&films, "Ocean's Eleven", 2001, MovieUpdate::default())
        .await;
    e.movie(&films, "Dune", 1984, MovieUpdate::default()).await;
    e.movie(&films, "Dune", 2021, MovieUpdate::default()).await;
    e.movie(&films, "Dune: Part Two", 2024, MovieUpdate::default())
        .await;
    e.movie(&films, "Breaking Point", 2009, MovieUpdate::default())
        .await;
    e.movie(&films, "1917", 2019, MovieUpdate::default()).await;
    e.series(
        &shows,
        "Breaking Bad",
        2008,
        &["Pilot", "Cat's in the Bag...", "Breaking Point"],
    )
    .await;

    // Title prefix beats word prefix, which beats other fields; libraries last.
    e.want_titles(
        "bat",
        &[
            "Batman",
            "Batman Returns",
            "The Bat Whisperer",
            "Night Watch",
            "Bat Cave",
        ],
    )
    .await;
    // No mid-word matches (decision Q11).
    e.want_titles("atma", &[]).await;
    // Accents fold both ways.
    e.want_titles("amelie", &["Amélie"]).await;
    e.want_titles("AMÉLIE", &["Amélie"]).await;
    // Hyphenated words also match written together, and apart.
    e.want_titles("spiderman", &["Spider-Man: Far From Home"])
        .await;
    e.want_titles("spider man", &["Spider-Man: Far From Home"])
        .await;
    e.want_titles("far from", &["Spider-Man: Far From Home"])
        .await;
    e.want_titles("oceans", &["Ocean's Eleven"]).await;
    e.want_titles("ocean's 11", &[]).await; // every word must match
                                            // Exact before prefix; equal titles fall back to sort title then id, a year
                                            // in the query matches only that title's year field.
    let got = titles(&e.search(Query::text("dune")).await);
    assert_eq!(got, vec!["Dune", "Dune", "Dune: Part Two"], "search dune");
    let page = e.search(Query::text("dune 2021")).await;
    assert!(
        page.hits.len() == 1 && page.hits[0].year == 2021,
        "search dune 2021 = {:?}, want only the 2021 Dune",
        page.hits
    );
    e.want_titles("1917", &["1917"]).await;
    // A movie outranks an episode of the same tier.
    e.want_titles("breaking point", &["Breaking Point", "Breaking Point"])
        .await;
    let page = e.search(Query::text("breaking point")).await;
    assert!(
        page.hits[0].kind == KIND_MOVIE && page.hits[1].kind == KIND_EPISODE,
        "breaking point kinds = {}, {}; want movie, episode",
        page.hits[0].kind,
        page.hits[1].kind
    );
    // The series title does not leak into its episodes without SxxEyy.
    e.want_titles("breaking bad", &["Breaking Bad"]).await;
    // SxxEyy restricts to that episode, and then matches the series title.
    let page = e.search(Query::text("breaking bad s01e02")).await;
    assert_eq!(page.hits.len(), 1, "breaking bad s01e02 = {:?}", page.hits);
    let hit = &page.hits[0];
    assert!(
        hit.title == "Cat's in the Bag..."
            && hit.season == 1
            && hit.episode == 2
            && hit.parent_title == "Breaking Bad",
        "breaking bad s01e02 = {hit:?}"
    );
    assert_eq!(hit.matched, FIELD_SERIES, "s01e02 matched");
    e.want_titles("S01E01", &["Pilot"]).await;
    e.want_titles("s01e09", &[]).await;
    // Query syntax never reaches the engine.
    for q in [
        "\"",
        "bat\"",
        "*",
        "bat*",
        "NEAR(bat)",
        "{title}: bat",
        "bat OR",
        "-bat",
        "'",
        "a:*B",
        "!",
        "(",
        "\\",
        "%",
        "_",
    ] {
        e.index
            .search(&Query {
                text: q.to_string(),
                limit: 5,
                scope: Scope {
                    all: true,
                    libraries: Vec::new(),
                },
                ..Query::default()
            })
            .await
            .unwrap_or_else(|e| panic!("Search({q:?}): {e}"));
    }
    // A one-character query works by prefix.
    assert!(
        !e.search(Query::text("b")).await.hits.is_empty(),
        "search b found nothing"
    );
}

#[tokio::test]
async fn matched_and_snippet() {
    let e = new_env().await;
    let films = e.library("Films", KIND_MOVIES).await;
    e.movie(
        &films,
        "Night Watch",
        2004,
        MovieUpdate {
            overview: "A vampire hunter stalks the bat people of Moscow.".to_string(),
            ..MovieUpdate::default()
        },
    )
    .await;
    e.movie(
        &films,
        "Amélie",
        2001,
        MovieUpdate {
            original_title: "Le Fabuleux Destin d'Amélie Poulain".to_string(),
            ..MovieUpdate::default()
        },
    )
    .await;
    e.movie(
        &films,
        "Alien",
        1979,
        MovieUpdate {
            genres: vec!["Horror".to_string(), "Science Fiction".to_string()],
            ..MovieUpdate::default()
        },
    )
    .await;

    let tests: &[(&str, &str, &str)] = &[
        ("night", "title", ""),
        ("vampire", "overview", "vampire"),
        ("fabuleux", "original_title", "Fabuleux"),
        ("horror", "genres", "Horror"),
    ];
    for (q, matched, snippet_match) in tests {
        let page = e.search(Query::text(q)).await;
        assert_eq!(
            page.hits.len(),
            1,
            "search {q:?} = {} hits",
            page.hits.len()
        );
        let hit = &page.hits[0];
        assert_eq!(&hit.matched, matched, "search {q:?} matched");
        let marked: Vec<String> = hit
            .snippet
            .iter()
            .flatten()
            .filter(|s| s.r#match)
            .map(|s| s.text.clone())
            .collect();
        if snippet_match.is_empty() {
            assert!(
                hit.snippet.is_none(),
                "search {q:?}: title match has a snippet {:?}",
                hit.snippet
            );
        } else {
            assert_eq!(
                marked,
                vec![snippet_match.to_string()],
                "search {q:?} snippet marks ({:?})",
                hit.snippet
            );
        }
    }
}

#[tokio::test]
async fn visibility() {
    let e = new_env().await;
    let films = e.library("Films", KIND_MOVIES).await;

    // Unmatched titles stay out of search (decision Q3).
    let movie = e.unmatched_movie(&films, "Heat", 1995).await;
    e.want_titles("heat", &[]).await;
    e.store
        .set_match_status(&movie.id, MATCH_MANUAL)
        .await
        .expect("match status");
    e.want_titles("heat", &["Heat"]).await;

    // A title with no live file is hidden, and comes back with its file.
    let files = e.store.list_movie_files(&movie.id).await.expect("files");
    assert_eq!(files.len(), 1, "files = {files:?}");
    e.store
        .mark_file_removed(&files[0].id, Timestamp::now())
        .await
        .expect("removed");
    e.want_titles("heat", &[]).await;
    e.store
        .mark_file_restored(&files[0].id)
        .await
        .expect("restored");
    e.want_titles("heat", &["Heat"]).await;

    // A metadata refresh is visible at once.
    e.store
        .apply_movie_metadata(
            &movie.id,
            &MovieUpdate {
                title: "Heat (Director's Cut)".to_string(),
                sort_title: "heat".to_string(),
                year: 1995,
                ..MovieUpdate::default()
            },
        )
        .await
        .expect("apply");
    e.want_titles("director", &["Heat (Director's Cut)"]).await;

    // Purging the removed file deletes the movie and its entry.
    e.store
        .mark_file_removed(&files[0].id, Timestamp(10))
        .await
        .expect("removed");
    let purged = e
        .store
        .purge_removed(&films.id, Timestamp::now())
        .await
        .expect("purge");
    assert_eq!(purged, 1, "PurgeRemoved");
    let row =
        e.db.query("SELECT COUNT(*) AS n FROM search_docs WHERE kind = 'movie'")
            .fetch_one(e.db.db())
            .await
            .expect("count");
    assert_eq!(
        row.get::<i64>("n").expect("n"),
        0,
        "movie entries after purge"
    );
}

#[tokio::test]
async fn series_title_reaches_episodes() {
    let e = new_env().await;
    let shows = e.library("Shows", KIND_SHOWS).await;
    let (series, episodes) = e.series(&shows, "Lost", 2004, &["Pilot"]).await;
    e.store
        .apply_series_metadata(
            &series.id,
            &SeriesUpdate {
                title: "Lost (2004)".to_string(),
                sort_title: "lost".to_string(),
                ..SeriesUpdate::default()
            },
        )
        .await
        .expect("rename");
    let page = e.search(Query::text("pilot")).await;
    assert_eq!(
        page.hits.len(),
        1,
        "episode after series rename = {:?}",
        page.hits
    );
    assert_eq!(page.hits[0].parent_title, "Lost (2004)");
    assert_eq!(page.hits[0].parent_id, series.id);
    assert_eq!(page.hits[0].id, episodes[0].id);
    // A series whose only episode loses its file is hidden too.
    let files = e
        .store
        .list_episode_files(&episodes[0].id)
        .await
        .expect("files");
    e.store
        .mark_file_removed(&files[0].id, Timestamp::now())
        .await
        .expect("removed");
    e.want_titles("lost", &[]).await;
}

#[tokio::test]
async fn libraries() {
    let e = new_env().await;
    let films = e.library("Films", KIND_MOVIES).await;
    e.movie(&films, "Fight Club", 1999, MovieUpdate::default())
        .await;
    e.want_titles("fi", &["Fight Club", "Films"]).await;

    e.store
        .update_library(
            &films.id,
            &LibraryPatch {
                name: Some("Cinema".to_string()),
                ..LibraryPatch::default()
            },
        )
        .await
        .expect("rename");
    e.want_titles("cine", &["Cinema"]).await;
    let page = e.search(Query::text("fight")).await;
    assert_eq!(page.hits[0].library_name, "Cinema");

    e.store.delete_library(&films.id).await.expect("delete");
    e.want_titles("fight", &[]).await;
    e.want_titles("cinema", &[]).await;
}

#[tokio::test]
async fn access() {
    let e = new_env().await;
    let kids = e.library("Kids", KIND_MOVIES).await;
    let adults = e.library("Adults", KIND_MOVIES).await;
    e.movie(&kids, "Toy Story", 1995, MovieUpdate::default())
        .await;
    e.movie(&adults, "Toy Soldiers", 1991, MovieUpdate::default())
        .await;
    e.movie(&adults, "Toy Story", 1995, MovieUpdate::default())
        .await; // the same title in both libraries
    e.movie(&kids, "Toys", 1992, MovieUpdate::default()).await;

    // Order is covered by `relevance`; equal titles tie on everything but their
    // random ids, so compare sorted.
    async fn by_lib(e: &Env, q: Query) -> Vec<String> {
        let page = e.index.search(&q).await.expect("search");
        let mut out: Vec<String> = page
            .hits
            .iter()
            .map(|h| format!("{}@{}", h.title, h.library_name))
            .collect();
        out.sort();
        out
    }
    struct Case {
        name: &'static str,
        scope: Scope,
        library: String,
        kinds: Option<Vec<&'static str>>,
        want: Vec<&'static str>,
    }
    let all = || Scope {
        all: true,
        libraries: Vec::new(),
    };
    let cases = vec![
        Case {
            name: "admin",
            scope: all(),
            library: String::new(),
            kinds: None,
            want: vec![
                "Toy Story@Adults",
                "Toy Story@Kids",
                "Toy Soldiers@Adults",
                "Toys@Kids",
                "Kids@Kids",
            ],
        },
        Case {
            name: "no grants",
            scope: Scope::default(),
            library: String::new(),
            kinds: None,
            want: vec![],
        },
        Case {
            name: "kids only",
            scope: Scope {
                all: false,
                libraries: vec![kids.id.clone()],
            },
            library: String::new(),
            kinds: None,
            want: vec!["Toy Story@Kids", "Toys@Kids", "Kids@Kids"],
        },
        Case {
            name: "library filter cannot widen",
            scope: Scope {
                all: false,
                libraries: vec![kids.id.clone()],
            },
            library: adults.id.clone(),
            kinds: None,
            want: vec![],
        },
        Case {
            name: "library filter narrows",
            scope: all(),
            library: adults.id.clone(),
            kinds: None,
            want: vec!["Toy Story@Adults", "Toy Soldiers@Adults"],
        },
        Case {
            name: "unknown library id",
            scope: all(),
            library: "nope".to_string(),
            kinds: None,
            want: vec![],
        },
        Case {
            name: "kind filter",
            scope: all(),
            library: String::new(),
            kinds: Some(vec![KIND_LIBRARY]),
            want: vec!["Kids@Kids"],
        },
        Case {
            name: "unknown kind",
            scope: all(),
            library: String::new(),
            kinds: Some(vec!["setting"]),
            want: vec![],
        },
        Case {
            name: "known and unknown kind",
            scope: all(),
            library: kids.id.clone(),
            kinds: Some(vec!["setting", KIND_MOVIE]),
            want: vec!["Toy Story@Kids", "Toys@Kids"],
        },
    ];
    for case in cases {
        let query = |text: &str| Query {
            text: text.to_string(),
            kinds: case
                .kinds
                .as_ref()
                .map(|kinds| kinds.iter().map(|k| (*k).to_string()).collect()),
            library_id: case.library.clone(),
            scope: case.scope.clone(),
            limit: 50,
            ..Query::default()
        };
        // "to" matches the titles, "kids" the library.
        let mut want: Vec<String> = case
            .want
            .iter()
            .filter(|w| !w.starts_with("Kids@"))
            .map(|w| (*w).to_string())
            .collect();
        want.sort();
        assert_eq!(by_lib(&e, query("to")).await, want, "hits [{}]", case.name);

        let mut want_lib: Vec<String> = case
            .want
            .iter()
            .filter(|w| w.starts_with("Kids@"))
            .map(|w| (*w).to_string())
            .collect();
        want_lib.sort();
        assert_eq!(
            by_lib(&e, query("kids")).await,
            want_lib,
            "library hits [{}]",
            case.name
        );
    }

    // Paging one hit at a time walks the same list, never stepping outside the
    // scope.
    let scope = Scope {
        all: false,
        libraries: vec![kids.id.clone()],
    };
    let mut walked: Vec<String> = Vec::new();
    let mut after: Option<Cursor> = None;
    for _ in 0..10 {
        let page = e
            .index
            .search(&Query {
                text: "to".to_string(),
                scope: scope.clone(),
                after: after.clone(),
                limit: 1,
                ..Query::default()
            })
            .await
            .expect("search");
        walked.extend(described(&page));
        match page.next {
            None => break,
            Some(next) => after = Some(next),
        }
    }
    walked.sort();
    assert_eq!(walked, vec!["Toy Story@Kids", "Toys@Kids"], "paged hits");
}

#[tokio::test]
async fn paging_is_stable() {
    let e = new_env().await;
    let films = e.library("Films", KIND_MOVIES).await;
    let shows = e.library("Shows", KIND_SHOWS).await;
    for title in [
        "Star Wars",
        "Stardust",
        "Star Trek",
        "A Star Is Born",
        "Starship Troopers",
        "Lone Star",
        "Stargate",
    ] {
        e.movie(
            &films,
            title,
            2000,
            MovieUpdate {
                overview: "stars".to_string(),
                ..MovieUpdate::default()
            },
        )
        .await;
    }
    e.series(
        &shows,
        "Star Trek",
        1966,
        &["The Man Trap", "Charlie X", "Where No Man Has Gone Before"],
    )
    .await;
    e.series(&shows, "Stargate SG-1", 1997, &["Children of the Gods"])
        .await;

    let full = e.search(Query::text("star")).await;
    let mut walked: Vec<Hit> = Vec::new();
    let mut after: Option<Cursor> = None;
    loop {
        let page = e
            .search(Query {
                after: after.clone(),
                limit: 2,
                ..Query::text("star")
            })
            .await;
        walked.extend(page.hits.clone());
        match page.next {
            None => break,
            Some(next) => after = Some(next),
        }
    }
    assert_eq!(walked.len(), full.hits.len(), "paged hits");
    for (i, hit) in walked.iter().enumerate() {
        assert!(
            hit.kind == full.hits[i].kind && hit.id == full.hits[i].id,
            "hit {i} = {} {}, want {} {}",
            hit.kind,
            hit.title,
            full.hits[i].kind,
            full.hits[i].title
        );
    }
    assert!(full.next.is_none(), "last page has a next cursor");
}

#[tokio::test]
async fn rebuild_matches_inline_index() {
    let e = new_env().await;
    let films = e.library("Films", KIND_MOVIES).await;
    let shows = e.library("Shows", KIND_SHOWS).await;
    e.movie(
        &films,
        "Batman",
        1989,
        MovieUpdate {
            overview: "Gotham".to_string(),
            ..MovieUpdate::default()
        },
    )
    .await;
    e.unmatched_movie(&films, "Bat Unmatched", 1990).await;
    e.series(&shows, "Batwoman", 2019, &["Pilot", "The Rabbit Hole"])
        .await;

    let queries = ["bat", "gotham", "pilot", "s01e02", "shows"];
    let mut before: Vec<(String, Vec<String>)> = Vec::new();
    for q in queries {
        before.push((q.to_string(), titles(&e.search(Query::text(q)).await)));
    }
    e.index.rebuild(None).await.expect("rebuild");
    for (q, want) in &before {
        assert_eq!(
            &titles(&e.search(Query::text(q)).await),
            want,
            "after rebuild {q:?}"
        );
    }

    // A schema version change rebuilds on the next start.
    e.db.query("UPDATE search_meta SET value = 'old' WHERE key = 'schema_version'")
        .execute(e.db.db())
        .await
        .expect("downgrade");
    let rebuilt = e.index.ensure_schema().await.expect("EnsureSchema");
    assert!(rebuilt, "EnsureSchema = {rebuilt}; want a rebuild");
    for (q, want) in &before {
        assert_eq!(
            &titles(&e.search(Query::text(q)).await),
            want,
            "after schema rebuild {q:?}"
        );
    }
    assert!(
        !e.index.ensure_schema().await.expect("EnsureSchema"),
        "second EnsureSchema; want no rebuild"
    );
}

/// Covers the per-library `?q=` on the index (task 13.6): alphabetical pages,
/// unmatched titles included, folding the same on both drivers.
#[tokio::test]
async fn library_title_search() {
    let e = new_env().await;
    let films = e.library("Films", KIND_MOVIES).await;
    let other = e.library("Other", KIND_MOVIES).await;
    e.movie(&films, "Amélie", 2001, MovieUpdate::default())
        .await;
    e.unmatched_movie(&films, "Amelia", 2009).await;
    e.movie(&films, "Batman", 1989, MovieUpdate::default())
        .await;
    e.movie(&other, "Amélie", 2001, MovieUpdate::default())
        .await;

    async fn list(e: &Env, films: &Library, q: &str) -> Vec<String> {
        let rows = e
            .store
            .list_movies_page(&MovieQuery {
                library_id: films.id.clone(),
                search: q.to_string(),
                limit: 10,
                ..MovieQuery::default()
            })
            .await
            .expect("list");
        rows.iter().map(|r| r.movie.title.clone()).collect()
    }
    assert_eq!(
        list(&e, &films, "AME").await,
        vec!["Amelia", "Amélie"],
        "?q=AME"
    );
    assert_eq!(
        list(&e, &films, "amelie").await,
        vec!["Amélie"],
        "?q=amelie"
    );
    assert_eq!(
        list(&e, &films, "!!!").await,
        Vec::<String>::new(),
        "?q=!!!"
    );

    let shows = e.library("Shows", KIND_SHOWS).await;
    e.series(&shows, "Mad Men", 2007, &["Smoke Gets in Your Eyes"])
        .await;
    let rows = e
        .store
        .list_series_page(&SeriesQuery {
            library_id: shows.id.clone(),
            search: "mad".to_string(),
            limit: 10,
            ..SeriesQuery::default()
        })
        .await
        .expect("list series");
    assert_eq!(rows.len(), 1, "series ?q=mad = {rows:?}");
    assert_eq!(rows[0].series.title, "Mad Men");
}

// --- discovery_test.go -------------------------------------------------------

impl Env {
    /// Stores a `titles_metadata` row and returns its id.
    pub(crate) async fn title_row(&self, mut t: TitleMetadata) -> String {
        if t.provider.is_empty() {
            t.provider = "tmdb".to_string();
        }
        if t.kind.is_empty() {
            t.kind = crate::catalog::TITLE_MOVIE.to_string();
        }
        t.detailed = true;
        self.store
            .upsert_title_metadata(&mut t)
            .await
            .expect("title row");
        t.id
    }

    pub(crate) async fn link(&self, owner_kind: &str, owner_id: &str, metadata_id: &str) {
        self.store
            .link_metadata(owner_kind, owner_id, metadata_id)
            .await
            .expect("link");
    }
}

#[tokio::test]
async fn catalog_title_ties_use_tmdb_popularity_after_year() {
    let e = new_env().await;
    let films = e.library("Films", KIND_MOVIES).await;
    let shows = e.library("Shows", KIND_SHOWS).await;
    let film = e.movie(&films, "Silo", 2021, MovieUpdate::default()).await;
    let (series, _) = e.series(&shows, "Silo", 2023, &["Freedom Day"]).await;

    for (kind, id, provider_id, year, popularity) in [
        (KIND_MOVIE, &film.id, "648412", 2021, 1.5),
        (KIND_SERIES, &series.id, "125988", 2023, 82.0),
    ] {
        let metadata_id = e
            .title_row(TitleMetadata {
                kind: kind.to_string(),
                provider_id: provider_id.to_string(),
                title: "Silo".to_string(),
                year,
                popularity,
                ..TitleMetadata::default()
            })
            .await;
        e.link(kind, id, &metadata_id).await;
    }

    let query = Query {
        text: "silo".to_string(),
        limit: 1,
        ..Query::default()
    };
    let first = e.search(query.clone()).await;
    assert_eq!(first.hits[0].id, series.id);
    let second = e
        .search(Query {
            after: Some(first.next.expect("cursor")),
            ..query.clone()
        })
        .await;
    assert_eq!(second.hits[0].id, film.id);

    let with_year = e
        .search(Query {
            text: "silo 2021".to_string(),
            ..query
        })
        .await;
    assert_eq!(with_year.hits[0].id, film.id);

    let unknown = e
        .title_row(TitleMetadata {
            kind: KIND_SERIES.to_string(),
            provider_id: "125988".to_string(),
            title: "Silo".to_string(),
            year: 2023,
            ..TitleMetadata::default()
        })
        .await;
    e.link(KIND_SERIES, &series.id, &unknown).await;
    let without_popularity = e
        .search(Query {
            text: "silo".to_string(),
            ..Query::default()
        })
        .await;
    assert_eq!(without_popularity.hits[0].id, film.id);
}

/// Decision Q1a: stored metadata of titles no visible library holds is
/// searchable, ranks after the owned hits of its tier, and a title held by a
/// visible library appears once, as that library's hit.
#[tokio::test]
async fn discovery() {
    let e = new_env().await;
    let kids = e.library("Kids", KIND_MOVIES).await;
    let adults = e.library("Adults", KIND_MOVIES).await;
    let dune = e.movie(&adults, "Dune", 2021, MovieUpdate::default()).await;
    let dune_row = e
        .title_row(TitleMetadata {
            provider_id: "438631".to_string(),
            title: "Dune".to_string(),
            year: 2021,
            original_language: "en".to_string(),
            aliases: vec![
                crate::catalog::TitleAlias {
                    country: "US".to_string(),
                    text: "Dune: Part One".to_string(),
                    ..crate::catalog::TitleAlias::default()
                },
                crate::catalog::TitleAlias {
                    language: "fr".to_string(),
                    text: "Dune : Première partie".to_string(),
                    ..crate::catalog::TitleAlias::default()
                },
            ],
            ..TitleMetadata::default()
        })
        .await;
    e.link(OWNER_MOVIE, &dune.id, &dune_row).await;
    e.title_row(TitleMetadata {
        provider_id: "841".to_string(),
        title: "Dune".to_string(),
        year: 1984,
        poster_url: "https://img.example/dune84.jpg".to_string(),
        ..TitleMetadata::default()
    })
    .await;
    e.title_row(TitleMetadata {
        provider_id: "693134".to_string(),
        title: "Dune: Part Two".to_string(),
        year: 2024,
        ..TitleMetadata::default()
    })
    .await;
    e.title_row(TitleMetadata {
        kind: crate::catalog::TITLE_SERIES.to_string(),
        provider_id: "90228".to_string(),
        title: "Dune: Prophecy".to_string(),
        year: 2024,
        ..TitleMetadata::default()
    })
    .await;

    async fn run(e: &Env, mut q: Query) -> Vec<String> {
        if q.limit == 0 {
            q.limit = 50;
        }
        let page = e.index.search(&q).await.expect("search");
        described(&page)
    }
    let all = Scope {
        all: true,
        libraries: Vec::new(),
    };
    let kids_only = Scope {
        all: false,
        libraries: vec![kids.id.clone()],
    };

    // Owned before discovery within a tier; the linked row is not repeated.
    assert_eq!(
        run(
            &e,
            Query {
                text: "dune".to_string(),
                scope: all.clone(),
                ..Query::default()
            }
        )
        .await,
        vec![
            "Dune@Adults",
            "Dune@discovery",
            "Dune: Part Two@discovery",
            "Dune: Prophecy@discovery"
        ],
        "admin dune"
    );
    // A row held only by a hidden library is a plain discovery hit.
    assert_eq!(
        run(
            &e,
            Query {
                text: "dune".to_string(),
                scope: kids_only.clone(),
                ..Query::default()
            }
        )
        .await,
        vec![
            "Dune@discovery",
            "Dune@discovery",
            "Dune: Part Two@discovery",
            "Dune: Prophecy@discovery"
        ],
        "kids dune"
    );
    let page = e
        .index
        .search(&Query {
            text: "dune".to_string(),
            scope: kids_only.clone(),
            limit: 50,
            ..Query::default()
        })
        .await
        .expect("search");
    for h in &page.hits {
        assert!(
            h.library_id.is_empty()
                && h.library_name.is_empty()
                && h.provider == "tmdb"
                && !h.provider_id.is_empty(),
            "discovery hit claims a library or lacks its provider: {h:?}"
        );
        if h.provider_id == "841" {
            assert_eq!(h.poster_url, "https://img.example/dune84.jpg");
        }
    }
    // Discovery follows the kind filter, and a library filter names owned
    // titles only.
    assert_eq!(
        run(
            &e,
            Query {
                text: "dune".to_string(),
                scope: all.clone(),
                kinds: Some(vec![KIND_SERIES.to_string()]),
                ..Query::default()
            }
        )
        .await,
        vec!["Dune: Prophecy@discovery"],
        "series dune"
    );
    assert_eq!(
        run(
            &e,
            Query {
                text: "dune".to_string(),
                scope: all.clone(),
                library_id: adults.id.clone(),
                ..Query::default()
            }
        )
        .await,
        vec!["Dune@Adults"],
        "library dune"
    );
    // No grants at all: discovery hits only, which any user may see.
    assert_eq!(
        run(
            &e,
            Query {
                text: "dune".to_string(),
                scope: Scope::default(),
                ..Query::default()
            }
        )
        .await,
        vec![
            "Dune@discovery",
            "Dune@discovery",
            "Dune: Part Two@discovery",
            "Dune: Prophecy@discovery"
        ],
        "no-grant dune"
    );

    // Aliases (decision Q19): alternative titles of the configured countries
    // and translations in the configured languages reach the owned entry.
    assert_eq!(
        run(
            &e,
            Query {
                text: "part one".to_string(),
                scope: all.clone(),
                ..Query::default()
            }
        )
        .await,
        vec!["Dune@Adults"],
        "part one"
    );
    let page = e
        .index
        .search(&Query {
            text: "part one".to_string(),
            scope: all.clone(),
            limit: 5,
            ..Query::default()
        })
        .await
        .expect("search");
    if page.hits.len() == 1 {
        assert_eq!(page.hits[0].matched, FIELD_ALIAS, "part one matched");
    }
    assert!(
        run(
            &e,
            Query {
                text: "premiere".to_string(),
                scope: all.clone(),
                ..Query::default()
            }
        )
        .await
        .is_empty(),
        "French alias indexed without being configured"
    );
    e.index.set_alias_filter(&["fr".to_string()], &[]);
    e.index.rebuild(None).await.expect("rebuild");
    assert_eq!(
        run(
            &e,
            Query {
                text: "premiere partie".to_string(),
                scope: all.clone(),
                ..Query::default()
            }
        )
        .await,
        vec!["Dune@Adults"],
        "premiere partie"
    );

    // Paging walks owned and discovery hits once each.
    let mut walked: Vec<String> = Vec::new();
    let mut after: Option<Cursor> = None;
    for _ in 0..10 {
        let page = e
            .index
            .search(&Query {
                text: "dune".to_string(),
                scope: all.clone(),
                after: after.clone(),
                limit: 1,
                ..Query::default()
            })
            .await
            .expect("search");
        walked.extend(described(&page));
        match page.next {
            None => break,
            Some(next) => after = Some(next),
        }
    }
    assert_eq!(
        walked,
        vec![
            "Dune@Adults",
            "Dune@discovery",
            "Dune: Part Two@discovery",
            "Dune: Prophecy@discovery"
        ],
        "paged"
    );

    // Unlinking the owned movie makes its row a discovery hit for everyone.
    e.link(OWNER_MOVIE, &dune.id, "").await;
    assert_eq!(
        run(
            &e,
            Query {
                text: "dune 2021".to_string(),
                scope: all.clone(),
                ..Query::default()
            }
        )
        .await,
        vec!["Dune@Adults", "Dune@discovery"],
        "after unlink"
    );
}

#[tokio::test]
async fn title_metadata_store() {
    let e = new_env().await;
    let films = e.library("Films", KIND_MOVIES).await;

    let id = e
        .title_row(TitleMetadata {
            provider_id: "194".to_string(),
            title: "Amélie".to_string(),
            overview: "Detailed overview".to_string(),
            aliases: vec![crate::catalog::TitleAlias {
                country: "US".to_string(),
                text: "Amelie from Montmartre".to_string(),
                ..crate::catalog::TitleAlias::default()
            }],
            ..TitleMetadata::default()
        })
        .await;
    // A later search result does not overwrite the detailed row.
    let mut res = TitleMetadata {
        kind: crate::catalog::TITLE_MOVIE.to_string(),
        provider: "tmdb".to_string(),
        provider_id: "194".to_string(),
        title: "Amelie (search)".to_string(),
        popularity: 9.0,
        poster_url: "https://img.example/a.jpg".to_string(),
        ..TitleMetadata::default()
    };
    e.store
        .upsert_title_metadata(&mut res)
        .await
        .expect("upsert");
    assert_eq!(res.id, id, "search result id");
    let got = e.store.get_title_metadata(&id).await.expect("row");
    assert!(
        got.title == "Amélie"
            && got.overview == "Detailed overview"
            && got.popularity == 9.0
            && got.poster_url == "https://img.example/a.jpg"
            && got.aliases.len() == 1,
        "row after search result = {got:?}"
    );

    // Backfill links matched movies that carry a provider id; two movies of the
    // same title share one row.
    let m1 = e
        .movie(
            &films,
            "Heat",
            1995,
            MovieUpdate {
                overview: "LA crime saga".to_string(),
                ..MovieUpdate::default()
            },
        )
        .await;
    let other = e.library("Other", KIND_MOVIES).await;
    let m2 = e.movie(&other, "Heat", 1995, MovieUpdate::default()).await;
    let unmatched = e.unmatched_movie(&films, "Heat", 1996).await;
    for m in [&m1, &m2, &unmatched] {
        e.store
            .set_external_id(OWNER_MOVIE, &m.id, "tmdb", "949")
            .await
            .expect("external id");
    }
    let n = e
        .store
        .backfill_title_metadata("tmdb")
        .await
        .expect("backfill");
    assert_eq!(n, 2, "backfill");
    let row = e
        .store
        .title_metadata_by_provider("tmdb", "949")
        .await
        .expect("backfilled row");
    assert_eq!(row.title, "Heat");
    let links = e.store.title_links(&row.id).await.expect("links");
    assert_eq!(links.len(), 2, "links = {links:?}");
    assert_eq!(
        e.store
            .backfill_title_metadata("tmdb")
            .await
            .expect("second backfill"),
        0,
        "second backfill"
    );
    // Linked to visible libraries: shown once per library, never as discovery.
    assert_eq!(
        titles(&e.search(Query::text("heat")).await),
        vec!["Heat", "Heat"],
        "heat"
    );
}
