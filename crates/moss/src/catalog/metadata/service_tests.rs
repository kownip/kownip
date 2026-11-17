//! The movie and series service tests: ports of `match_test.go`,
//! `service_test.go` and `series_test.go`. They drive the real `Service` over
//! the in-memory [`FakeStore`] and the scripted provider, as the Go tests did.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::fake::{Failure, FakeStore, ScriptedProvider};
use super::store::Store as MetadataStore;
use super::*;
use crate::catalog::{self, CollectionRef, Episode, Movie, MovieUpdate, Season, Series};

/// Go's `fixedNow`: 2026-01-02T03:04:05Z.
fn fixed_now() -> Timestamp {
    Timestamp(1_767_323_045_000)
}

fn token() -> CancellationToken {
    CancellationToken::new()
}

fn new_svc(store: Arc<FakeStore>, providers: Vec<Arc<dyn Provider>>) -> Service {
    let data_dir = tempfile::tempdir().expect("data dir").keep();
    Service::new(
        store as Arc<dyn MetadataStore>,
        providers,
        super::ServiceConfig {
            data_dir: data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service")
}

fn provider(provider: ScriptedProvider) -> Arc<dyn Provider> {
    Arc::new(provider)
}

fn dune() -> Movie {
    Movie {
        id: "m1".to_string(),
        library_id: "lib".to_string(),
        title: "Dune".to_string(),
        year: 2021,
        match_status: catalog::MATCH_UNMATCHED.to_string(),
        ..Movie::default()
    }
}

fn tmdb_provider(infos: Vec<MovieInfo>) -> ScriptedProvider {
    let mut p = ScriptedProvider::new("tmdb");
    for info in infos {
        p.search.push(Candidate {
            external_id: info.external_id.clone(),
            title: info.title.clone(),
            year: info.year,
            popularity: 1.0,
            ..Candidate::default()
        });
        p.infos.insert(info.external_id.clone(), info);
    }
    p
}

/// Runs a movie refresh and folds Go's pair into a `Result`, for tests whose
/// subject is not the pair.
async fn refresh(service: &Service, id: &str) -> Result<Outcome> {
    let (outcome, error) = service.refresh_movie(id, &token()).await;
    match error {
        Some(error) => Err(error),
        None => outcome.ok_or_else(|| Error::message("metadata: no outcome")),
    }
}

#[test]
fn sort_title() {
    for (input, want) in [
        ("The Matrix", "matrix"),
        ("A Quiet Place", "quiet place"),
        ("An Education", "education"),
        ("Dune", "dune"),
        ("The", "the"),
    ] {
        assert_eq!(super::matcher::sort_title(input), want, "{input}");
    }
}

#[test]
fn choose_candidate() {
    struct Case {
        name: &'static str,
        q: Query,
        cands: Vec<Candidate>,
        want_id: &'static str,
    }
    let c = |id: &str, title: &str, year: i64, popularity: f64| Candidate {
        external_id: id.to_string(),
        title: title.to_string(),
        year,
        popularity,
        ..Candidate::default()
    };
    let cases = [
        Case {
            name: "exact",
            q: Query {
                title: "Dune".into(),
                year: 2021,
            },
            cands: vec![c("1", "Dune", 2021, 1.0)],
            want_id: "1",
        },
        Case {
            name: "year off by one",
            q: Query {
                title: "Dune".into(),
                year: 2021,
            },
            cands: vec![c("1", "Dune", 2022, 1.0)],
            want_id: "1",
        },
        Case {
            name: "year off by two",
            q: Query {
                title: "Dune".into(),
                year: 2021,
            },
            cands: vec![c("1", "Dune", 2023, 1.0)],
            want_id: "",
        },
        Case {
            name: "no query year",
            q: Query {
                title: "Dune".into(),
                year: 0,
            },
            cands: vec![c("1", "Dune", 1984, 1.0)],
            want_id: "1",
        },
        Case {
            name: "no candidate year",
            q: Query {
                title: "Dune".into(),
                year: 2021,
            },
            cands: vec![c("1", "Dune", 0, 1.0)],
            want_id: "1",
        },
        Case {
            name: "punctuation",
            q: Query {
                title: "Spider-Man: Homecoming".into(),
                year: 2017,
            },
            cands: vec![c("1", "Spider Man Homecoming", 2017, 1.0)],
            want_id: "1",
        },
        Case {
            name: "apostrophe",
            q: Query {
                title: "Ocean's Eleven".into(),
                year: 2001,
            },
            cands: vec![c("1", "Oceans Eleven", 2001, 1.0)],
            want_id: "1",
        },
        Case {
            name: "diacritics",
            q: Query {
                title: "Amelie".into(),
                year: 2001,
            },
            cands: vec![c("1", "Amélie", 2001, 1.0)],
            want_id: "1",
        },
        Case {
            name: "diacritics other side",
            q: Query {
                title: "Pokémon".into(),
                year: 1998,
            },
            cands: vec![c("1", "Pokemon", 1998, 1.0)],
            want_id: "1",
        },
        Case {
            name: "ampersand",
            q: Query {
                title: "Pete & Pete".into(),
                year: 0,
            },
            cands: vec![c("1", "Pete and Pete", 0, 1.0)],
            want_id: "1",
        },
        Case {
            name: "case and spaces",
            q: Query {
                title: "  the   MATRIX ".into(),
                year: 1999,
            },
            cands: vec![c("1", "The Matrix", 1999, 1.0)],
            want_id: "1",
        },
        Case {
            name: "popularity tie-break",
            q: Query {
                title: "Dune".into(),
                year: 2021,
            },
            cands: vec![c("1", "Dune", 2021, 5.0), c("2", "Dune", 2021, 50.0)],
            want_id: "2",
        },
        Case {
            name: "exact year beats popularity",
            q: Query {
                title: "Dune".into(),
                year: 2021,
            },
            cands: vec![c("1", "Dune", 2022, 99.0), c("2", "Dune", 2021, 1.0)],
            want_id: "2",
        },
        Case {
            name: "provider order on full tie",
            q: Query {
                title: "Dune".into(),
                year: 2021,
            },
            cands: vec![c("1", "Dune", 2021, 5.0), c("2", "Dune", 2021, 5.0)],
            want_id: "1",
        },
        Case {
            name: "non-equal title rejected",
            q: Query {
                title: "Dune".into(),
                year: 2021,
            },
            cands: vec![c("1", "Dune: Part Two", 2021, 99.0)],
            want_id: "",
        },
        Case {
            name: "first result not taken blindly",
            q: Query {
                title: "Dune".into(),
                year: 2021,
            },
            cands: vec![c("1", "Dunkirk", 2021, 99.0), c("2", "Dune", 2021, 1.0)],
            want_id: "2",
        },
        Case {
            name: "empty results",
            q: Query {
                title: "Dune".into(),
                year: 2021,
            },
            cands: vec![],
            want_id: "",
        },
        Case {
            name: "empty query title",
            q: Query {
                title: String::new(),
                year: 2021,
            },
            cands: vec![c("1", "", 2021, 1.0)],
            want_id: "",
        },
        Case {
            name: "punctuation-only titles",
            q: Query {
                title: "!!!".into(),
                year: 0,
            },
            cands: vec![c("1", "???", 0, 1.0)],
            want_id: "",
        },
    ];
    for case in cases {
        let got = super::matcher::choose_candidate(&case.q, &case.cands);
        if case.want_id.is_empty() {
            assert!(got.is_none(), "{}: matched, want none", case.name);
            continue;
        }
        let got = got.unwrap_or_else(|| panic!("{}: no match", case.name));
        assert_eq!(got.external_id, case.want_id, "{}", case.name);
    }
}

// --- movies ---------------------------------------------------------------

#[tokio::test]
async fn refresh_movie_matches_and_applies_every_field() {
    let info = MovieInfo {
        provider: "tmdb".into(),
        external_id: "438631".into(),
        other_ids: std::collections::BTreeMap::from([(
            "imdb".to_string(),
            "tt1160419".to_string(),
        )]),
        title: "The Dune".into(),
        original_title: "Dune".into(),
        original_language: "en".into(),
        year: 2021,
        release_date: "2021-09-15".into(),
        runtime_s: 9300,
        status: "Released".into(),
        overview: "Sand.".into(),
        tagline: "Beyond fear".into(),
        homepage: "https://dune.example".into(),
        content_rating: "PG-13".into(),
        adult: true,
        ratings: vec![
            Rating {
                source: "tmdb".into(),
                value: 7.8,
                votes: 123,
            },
            Rating {
                source: "imdb".into(),
                value: 8.0,
                votes: 9,
            },
        ],
        genres: vec!["SF".into()],
        keywords: vec!["desert".into()],
        production_companies: vec!["Legendary".into()],
        production_countries: vec!["US".into()],
        spoken_languages: vec!["en".into()],
        collection_name: "Dune Collection".into(),
        raw: br#"{"id":438631}"#.to_vec(),
        ..MovieInfo::default()
    };
    let store = Arc::new(FakeStore::new(vec![dune()]));
    let mut p = tmdb_provider(vec![]);
    p.infos.insert("438631".to_string(), info);
    p.search = vec![Candidate {
        external_id: "438631".into(),
        title: "Dune".into(),
        year: 2021,
        popularity: 1.0,
        ..Candidate::default()
    }];
    let svc = new_svc(Arc::clone(&store), vec![provider(p)]);

    let outcome = refresh(&svc, "m1").await.expect("refresh");
    assert_eq!(outcome, Outcome::Matched);
    let want = MovieUpdate {
        title: "The Dune".into(),
        sort_title: "dune".into(),
        original_title: "Dune".into(),
        original_language: "en".into(),
        year: 2021,
        release_date: "2021-09-15".into(),
        runtime_s: 9300,
        status: "Released".into(),
        overview: "Sand.".into(),
        tagline: "Beyond fear".into(),
        homepage: "https://dune.example".into(),
        content_rating: "PG-13".into(),
        adult: true,
        ratings:
            r#"[{"source":"tmdb","value":7.8,"votes":123},{"source":"imdb","value":8,"votes":9}]"#
                .into(),
        genres: vec!["SF".into()],
        keywords: vec!["desert".into()],
        production_companies: vec!["Legendary".into()],
        production_countries: vec!["US".into()],
        spoken_languages: vec!["en".into()],
        collection_name: "Dune Collection".into(),
        match_status: catalog::MATCH_MATCHED.into(),
        ..MovieUpdate::default()
    };
    let applied = store.with(|state| state.applied.clone());
    assert_eq!(applied.len(), 1);
    assert_eq!(applied[0], want);
    let ids = store.with(|state| state.ids.get("m1").cloned().unwrap_or_default());
    assert_eq!(
        ids,
        std::collections::BTreeMap::from([
            ("tmdb".to_string(), "438631".to_string()),
            ("imdb".to_string(), "tt1160419".to_string()),
        ])
    );
    let data = store.with(|state| state.data.get("m1").and_then(|d| d.get("tmdb")).cloned());
    let data = data.expect("provider data");
    assert_eq!(data.payload, br#"{"id":438631}"#);
    assert_eq!(data.fetched_at, fixed_now());
}

#[tokio::test]
async fn refresh_movie_fallbacks_and_nil_ratings() {
    let store = Arc::new(FakeStore::new(vec![dune()]));
    let mut info = MovieInfo {
        external_id: "1".into(),
        title: "Dune".into(),
        ..MovieInfo::default()
    };
    info.title = String::new();
    let mut p = tmdb_provider(vec![]);
    p.infos.insert("1".to_string(), info);
    p.search = vec![Candidate {
        external_id: "1".into(),
        title: "Dune".into(),
        year: 2021,
        popularity: 1.0,
        ..Candidate::default()
    }];
    let svc = new_svc(Arc::clone(&store), vec![provider(p)]);
    refresh(&svc, "m1").await.expect("refresh");

    let update = store.with(|state| state.applied[0].clone());
    assert_eq!(update.title, "Dune");
    assert_eq!(update.year, 2021);
    assert_eq!(update.sort_title, "dune");
    assert_eq!(update.ratings, "");
    assert!(
        store.with(|state| state.data.get("m1").and_then(|d| d.get("tmdb")).is_none()),
        "empty raw must not be saved"
    );
}

#[tokio::test]
async fn locked_fields_are_left_to_the_store() {
    let mut m = dune();
    m.overview = "mine".into();
    m.locked_fields = vec!["overview".to_string()];
    let store = Arc::new(FakeStore::new(vec![m]));
    let p = tmdb_provider(vec![MovieInfo {
        external_id: "1".into(),
        title: "Dune".into(),
        year: 2021,
        overview: "theirs".into(),
        ..MovieInfo::default()
    }]);
    let svc = new_svc(Arc::clone(&store), vec![provider(p)]);
    refresh(&svc, "m1").await.expect("refresh");
    assert_eq!(
        store.with(|state| state.applied[0].overview.clone()),
        "theirs",
        "the service must pass the value through"
    );
    assert_eq!(
        store.with(|state| state.movies["m1"].overview.clone()),
        "mine"
    );
}

#[tokio::test]
async fn stored_id_not_found_falls_back_to_search() {
    let store = Arc::new(FakeStore::new(vec![dune()]));
    store.with(|state| {
        state.ids.insert(
            "m1".to_string(),
            std::collections::BTreeMap::from([("tmdb".to_string(), "gone".to_string())]),
        );
    });
    let mut p = tmdb_provider(vec![MovieInfo {
        external_id: "2".into(),
        title: "Dune".into(),
        year: 2021,
        ..MovieInfo::default()
    }]);
    p.not_found.push("gone".to_string());
    let svc = new_svc(Arc::clone(&store), vec![provider(p)]);
    let outcome = refresh(&svc, "m1").await.expect("refresh");
    assert_eq!(outcome, Outcome::Matched);
    let ids = store.with(|state| state.ids["m1"].clone());
    assert_eq!(ids["tmdb"], "2");
}

#[tokio::test]
async fn manual_skipped() {
    let mut m = dune();
    m.match_status = catalog::MATCH_MANUAL.into();
    let store = Arc::new(FakeStore::new(vec![m]));
    let p = tmdb_provider(vec![MovieInfo {
        external_id: "1".into(),
        title: "Dune".into(),
        year: 2021,
        ..MovieInfo::default()
    }]);
    let provider = Arc::new(p);
    let svc = new_svc(
        Arc::clone(&store),
        vec![provider.clone() as Arc<dyn Provider>],
    );
    let outcome = refresh(&svc, "m1").await.expect("refresh");
    assert_eq!(outcome, Outcome::Skipped);
    assert!(provider.searches().is_empty());
    assert!(provider.fetches().is_empty());
    assert_eq!(store.with(|state| state.writes), 0);
}

#[tokio::test]
async fn not_configured() {
    // All providers.
    let store = Arc::new(FakeStore::new(vec![dune()]));
    let mut a = ScriptedProvider::new("a");
    a.search_fail = Some(Failure::NotConfigured);
    let mut b = ScriptedProvider::new("b");
    b.search_fail = Some(Failure::NotConfigured);
    let svc = new_svc(Arc::clone(&store), vec![provider(a), provider(b)]);
    let outcome = refresh(&svc, "m1").await.expect("refresh");
    assert_eq!(outcome, Outcome::Skipped);
    assert_eq!(store.with(|state| state.writes), 0);

    // On the stored-id fetch.
    let store = Arc::new(FakeStore::new(vec![dune()]));
    store.with(|state| {
        state.ids.insert(
            "m1".to_string(),
            std::collections::BTreeMap::from([("a".to_string(), "1".to_string())]),
        );
    });
    let mut a = ScriptedProvider::new("a");
    a.movie_fail = Some(Failure::NotConfigured);
    let svc = new_svc(Arc::clone(&store), vec![provider(a)]);
    let outcome = refresh(&svc, "m1").await.expect("refresh");
    assert_eq!(outcome, Outcome::Skipped);

    // One provider of two.
    let store = Arc::new(FakeStore::new(vec![dune()]));
    let mut a = ScriptedProvider::new("a");
    a.search_fail = Some(Failure::NotConfigured);
    let good = tmdb_provider(vec![MovieInfo {
        external_id: "1".into(),
        title: "Dune".into(),
        year: 2021,
        overview: "x".into(),
        ..MovieInfo::default()
    }]);
    let svc = new_svc(Arc::clone(&store), vec![provider(a), provider(good)]);
    let outcome = refresh(&svc, "m1").await.expect("refresh");
    assert_eq!(outcome, Outcome::Matched);
    assert_eq!(store.with(|state| state.applied[0].overview.clone()), "x");
}

#[tokio::test]
async fn provider_error_writes_nothing() {
    let store = Arc::new(FakeStore::new(vec![dune()]));
    let a = tmdb_provider(vec![MovieInfo {
        external_id: "1".into(),
        title: "Dune".into(),
        year: 2021,
        ..MovieInfo::default()
    }]);
    let mut b = ScriptedProvider::new("b");
    b.search_fail = Some(Failure::Other);
    let svc = new_svc(Arc::clone(&store), vec![provider(a), provider(b)]);
    let (outcome, error) = svc.refresh_movie("m1", &token()).await;
    assert!(error.is_some());
    assert_eq!(outcome, None);
    assert_eq!(store.with(|state| state.writes), 0);
}

#[tokio::test]
async fn unmatched_writes_nothing() {
    let store = Arc::new(FakeStore::new(vec![dune()]));
    let mut p = ScriptedProvider::new("tmdb");
    p.search = vec![Candidate {
        external_id: "1".into(),
        title: "Dunkirk".into(),
        year: 2021,
        popularity: 9.0,
        ..Candidate::default()
    }];
    let provider = Arc::new(p);
    let svc = new_svc(
        Arc::clone(&store),
        vec![provider.clone() as Arc<dyn Provider>],
    );
    let outcome = refresh(&svc, "m1").await.expect("refresh");
    assert_eq!(outcome, Outcome::Unmatched);
    assert_eq!(store.with(|state| state.writes), 0);
    assert!(provider.fetches().is_empty());
}

#[tokio::test]
async fn unknown_movie() {
    let svc = new_svc(Arc::new(FakeStore::default()), vec![]);
    let error = refresh(&svc, "nope").await.expect_err("unknown");
    assert!(error.is_not_found(), "{error}");
}

#[tokio::test]
async fn merge_priority_and_gap_filling() {
    let store = Arc::new(FakeStore::new(vec![dune()]));
    let mut a = ScriptedProvider::new("a");
    a.search = vec![Candidate {
        external_id: "A".into(),
        title: "Dune".into(),
        year: 2021,
        popularity: 1.0,
        ..Candidate::default()
    }];
    a.infos.insert(
        "A".to_string(),
        MovieInfo {
            external_id: "A".into(),
            title: "A title".into(),
            overview: "A overview".into(),
            genres: vec!["ga".into()],
            posters: vec![ImageRef {
                url: "http://a/p".into(),
                ..ImageRef::default()
            }],
            other_ids: std::collections::BTreeMap::from([("imdb".to_string(), "ttA".to_string())]),
            ..MovieInfo::default()
        },
    );
    let mut b = ScriptedProvider::new("b");
    b.search = vec![Candidate {
        external_id: "B".into(),
        title: "Dune".into(),
        year: 2021,
        popularity: 1.0,
        ..Candidate::default()
    }];
    b.infos.insert(
        "B".to_string(),
        MovieInfo {
            external_id: "B".into(),
            title: "B title".into(),
            overview: "B overview".into(),
            tagline: "B tag".into(),
            runtime_s: 60,
            adult: true,
            genres: vec!["gb".into()],
            keywords: vec!["kb".into()],
            ratings: vec![Rating {
                source: "b".into(),
                value: 1.0,
                votes: 2,
            }],
            posters: vec![ImageRef {
                url: "http://b/p".into(),
                ..ImageRef::default()
            }],
            other_ids: std::collections::BTreeMap::from([
                ("imdb".to_string(), "ttB".to_string()),
                ("tvdb".to_string(), "7".to_string()),
            ]),
            raw: b"rawB".to_vec(),
            ..MovieInfo::default()
        },
    );
    let svc = new_svc(Arc::clone(&store), vec![provider(a), provider(b)]);
    refresh(&svc, "m1").await.expect("refresh");
    let u = store.with(|state| state.applied[0].clone());
    assert_eq!(u.title, "A title", "the first provider wins");
    assert_eq!(u.overview, "A overview");
    assert_eq!(u.genres, vec!["ga"]);
    assert_eq!(u.tagline, "B tag", "gaps are filled");
    assert_eq!(u.runtime_s, 60);
    assert!(u.adult);
    assert_eq!(u.keywords, vec!["kb"]);
    assert_eq!(u.ratings, r#"[{"source":"b","value":1,"votes":2}]"#);
    let want: std::collections::BTreeMap<String, String> =
        [("a", "A"), ("b", "B"), ("imdb", "ttA"), ("tvdb", "7")]
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
    assert_eq!(store.with(|state| state.ids["m1"].clone()), want);
    let a_data = store.with(|state| state.data.get("m1").and_then(|d| d.get("a")).cloned());
    assert!(a_data.is_none(), "a has no raw");
    let b_data = store
        .with(|state| state.data.get("m1").and_then(|d| d.get("b")).cloned())
        .expect("b raw");
    assert_eq!(b_data.payload, b"rawB");
}

#[tokio::test]
async fn refresh_library() {
    let mk = |id: &str, title: &str, status: &str| Movie {
        id: id.to_string(),
        library_id: "lib".to_string(),
        title: title.to_string(),
        year: 2000,
        match_status: status.to_string(),
        ..Movie::default()
    };
    let store = Arc::new(FakeStore::new(vec![
        mk("a", "Alpha", catalog::MATCH_UNMATCHED),
        mk("b", "Beta", catalog::MATCH_UNMATCHED),
        mk("c", "Gamma", catalog::MATCH_MANUAL),
        mk("d", "Delta", catalog::MATCH_UNMATCHED),
        mk("e", "Epsilon", catalog::MATCH_UNMATCHED),
    ]));
    store.with(|state| {
        state
            .fail_get
            .insert("d".to_string(), "db down".to_string());
        state.movies.insert(
            "other".to_string(),
            Movie {
                id: "other".to_string(),
                library_id: "elsewhere".to_string(),
                title: "Alpha".to_string(),
                ..Movie::default()
            },
        );
    });
    let mut p = ScriptedProvider::new("tmdb");
    p.search = vec![Candidate {
        external_id: "1".into(),
        title: "Alpha".into(),
        year: 2000,
        popularity: 1.0,
        ..Candidate::default()
    }];
    p.infos.insert(
        "1".to_string(),
        MovieInfo {
            external_id: "1".into(),
            title: "Alpha".into(),
            year: 2000,
            ..MovieInfo::default()
        },
    );
    let svc = new_svc(Arc::clone(&store), vec![provider(p)]);

    let progress = std::sync::Mutex::new(Vec::new());
    let (result, error) = svc
        .refresh_library("lib", &token(), &|p| {
            progress.lock().expect("progress").push(p)
        })
        .await;
    assert!(error.is_none(), "{error:?}");
    assert_eq!(result.matched, 1);
    assert_eq!(result.unmatched, 2);
    assert_eq!(result.skipped, 1);
    assert_eq!(result.failed, 1);
    assert_eq!(result.errors.len(), 1);
    assert!(result.errors[0].contains("db down"), "{:?}", result.errors);
    let progress = progress.lock().expect("progress").clone();
    let want: Vec<Progress> = (0..=5).map(|done| Progress { done, total: 5 }).collect();
    assert_eq!(progress, want);

    // A nil report is fine.
    let (_, error) = svc.refresh_library("lib", &token(), &|_| {}).await;
    assert!(error.is_none(), "{error:?}");
}

#[tokio::test]
async fn refresh_library_caps_errors() {
    let count = MAX_ERRORS + 5;
    let movies: Vec<Movie> = (0..count)
        .map(|i| Movie {
            id: format!("m{i:03}"),
            library_id: "lib".to_string(),
            title: "Movie".to_string(),
            match_status: catalog::MATCH_UNMATCHED.to_string(),
            ..Movie::default()
        })
        .collect();
    let store = Arc::new(FakeStore::new(movies.clone()));
    store.with(|state| {
        for movie in &movies {
            state
                .fail_get
                .insert(movie.id.clone(), "db down".to_string());
        }
    });
    let svc = new_svc(
        Arc::clone(&store),
        vec![provider(ScriptedProvider::new("tmdb"))],
    );
    let (result, error) = svc.refresh_library("lib", &token(), &|_| {}).await;
    assert!(error.is_none(), "{error:?}");
    assert_eq!(result.failed, count as i64);
    assert_eq!(result.errors_total, count as i64);
    assert_eq!(result.errors.len(), MAX_ERRORS);

    let json = crate::json::marshal(&result).expect("marshal");
    let value: serde_json::Value = serde_json::from_slice(&json).expect("json");
    assert_eq!(
        value["errors"].as_array().map(|a| a.len()),
        Some(MAX_ERRORS)
    );
    assert_eq!(value["errors_total"].as_i64(), Some(count as i64));
}

#[tokio::test]
async fn refresh_library_cancel() {
    let mk = |id: &str, title: &str| Movie {
        id: id.to_string(),
        library_id: "lib".to_string(),
        title: title.to_string(),
        ..Movie::default()
    };
    let store = Arc::new(FakeStore::new(vec![
        mk("a", "Alpha"),
        mk("b", "Beta"),
        mk("c", "Gamma"),
    ]));
    let svc = new_svc(
        Arc::clone(&store),
        vec![provider(ScriptedProvider::new("tmdb"))],
    );
    let cancel = CancellationToken::new();
    let cancel_in = cancel.clone();
    let done = std::sync::Mutex::new(Vec::new());
    let (result, error) = svc
        .refresh_library("lib", &cancel, &|p: Progress| {
            done.lock().expect("done").push(p.done);
            if p.done == 1 {
                cancel_in.cancel();
            }
        })
        .await;
    assert!(matches!(error, Some(Error::Canceled)), "{error:?}");
    assert_eq!(result.unmatched, 1);
    assert_eq!(done.lock().expect("done").clone(), vec![0, 1]);
}

/// A refresh cancelled after it applied the metadata reports `Matched` with the
/// error, and a library refresh counts that title as matched (handoff O15).
#[tokio::test]
async fn refresh_library_counts_a_matched_title_that_was_canceled() {
    let mk = |id: &str, title: &str| Movie {
        id: id.to_string(),
        library_id: "lib".to_string(),
        title: title.to_string(),
        year: 2000,
        match_status: catalog::MATCH_UNMATCHED.to_string(),
        ..Movie::default()
    };
    let store = Arc::new(FakeStore::new(vec![mk("a", "Dune"), mk("b", "Other")]));
    let cancel = CancellationToken::new();
    let mut p = ScriptedProvider::new("tmdb");
    p.cancel_on_movie = Some(cancel.clone());
    p.search = vec![Candidate {
        external_id: "1".into(),
        title: "Dune".into(),
        year: 2000,
        popularity: 1.0,
        ..Candidate::default()
    }];
    p.infos.insert(
        "1".to_string(),
        MovieInfo {
            external_id: "1".into(),
            title: "Dune".into(),
            year: 2000,
            ..MovieInfo::default()
        },
    );
    let svc = new_svc(Arc::clone(&store), vec![provider(p)]);
    let done = std::sync::Mutex::new(Vec::new());
    let (result, error) = svc
        .refresh_library("lib", &cancel, &|progress: Progress| {
            done.lock().expect("done").push(progress.done)
        })
        .await;
    assert!(matches!(error, Some(Error::Canceled)), "{error:?}");
    assert_eq!(result.matched, 1, "the written title is counted");
    assert_eq!(result.failed, 0);
    assert_eq!(done.lock().expect("done").clone(), vec![0]);
    assert_eq!(
        store.with(|state| state.movies["a"].match_status.clone()),
        catalog::MATCH_MATCHED
    );
}

// --- series ---------------------------------------------------------------

fn series_store() -> FakeStore {
    let store = FakeStore::default();
    store.with(|state| {
        state.series.insert(
            "s1".to_string(),
            Series {
                id: "s1".to_string(),
                library_id: "lib".to_string(),
                title: "game of thrones".to_string(),
                year: 2011,
                match_status: catalog::MATCH_UNMATCHED.to_string(),
                ..Series::default()
            },
        );
        state.series_order.push("s1".to_string());
        let season = |id: &str, number: i64| Season {
            id: id.to_string(),
            series_id: "s1".to_string(),
            number,
            ..Season::default()
        };
        state
            .seasons
            .insert("s1".to_string(), vec![season("se1", 1), season("se2", 2)]);
        let episode = |id: &str, season: &str, number: i64, title: &str, absolute: i64| Episode {
            id: id.to_string(),
            season_id: season.to_string(),
            series_id: "s1".to_string(),
            number,
            title: title.to_string(),
            absolute_number: absolute,
            ..Episode::default()
        };
        state.episodes.insert(
            "se1".to_string(),
            vec![
                episode("ep1", "se1", 1, "old 1", 100),
                episode("ep2", "se1", 2, "old 2", 7),
                episode("ep3", "se1", 3, "old 3", 0),
            ],
        );
        state.episodes.insert(
            "se2".to_string(),
            vec![episode("ep4", "se2", 1, "old 4", 0)],
        );
    });
    store
}

fn tmdb_series_provider(info: SeriesInfo, seasons: Vec<(i64, SeasonInfo)>) -> ScriptedProvider {
    let mut p = ScriptedProvider::new("tmdb");
    p.series_search = vec![Candidate {
        external_id: info.external_id.clone(),
        title: info.title.clone(),
        year: info.year,
        popularity: 1.0,
        ..Candidate::default()
    }];
    p.series.insert(info.external_id.clone(), info.clone());
    for (number, season) in seasons {
        p.seasons.insert((info.external_id.clone(), number), season);
    }
    p
}

async fn refresh_series(service: &Service, id: &str) -> Result<Outcome> {
    let (outcome, error) = service.refresh_series(id, &token()).await;
    match error {
        Some(error) => Err(error),
        None => outcome.ok_or_else(|| Error::message("metadata: no outcome")),
    }
}

#[tokio::test]
async fn refresh_series_applies_every_field() {
    let server = super::fake::MediaServer::start().await;
    let store = Arc::new(series_store());
    let info = SeriesInfo {
        provider: "tmdb".into(),
        external_id: "1399".into(),
        other_ids: std::collections::BTreeMap::from([(
            "imdb".to_string(),
            "tt0944947".to_string(),
        )]),
        title: "Game of Thrones".into(),
        original_title: "Game of Thrones".into(),
        original_language: "en".into(),
        year: 2011,
        first_air_date: "2011-04-17".into(),
        status: "Ended".into(),
        overview: "Noble families fight.".into(),
        tagline: "Winter Is Coming".into(),
        homepage: "https://hbo.example".into(),
        content_rating: "TV-MA".into(),
        ratings: vec![Rating {
            source: "tmdb".into(),
            value: 8.4,
            votes: 22_000,
        }],
        genres: vec!["Drama".into()],
        keywords: vec!["dragons".into()],
        production_companies: vec!["HBO".into()],
        production_countries: vec!["US".into()],
        spoken_languages: vec!["English".into()],
        networks: vec!["HBO".into()],
        posters: vec![ImageRef {
            url: format!("{}/poster", server.url),
            ..ImageRef::default()
        }],
        backdrops: vec![ImageRef {
            url: format!("{}/backdrop", server.url),
            ..ImageRef::default()
        }],
        raw: br#"{"id":1399}"#.to_vec(),
        ..SeriesInfo::default()
    };
    let s1 = SeasonInfo {
        provider: "tmdb".into(),
        series_id: "1399".into(),
        number: 1,
        title: "Season 1".into(),
        posters: vec![ImageRef {
            url: format!("{}/poster", server.url),
            ..ImageRef::default()
        }],
        episodes: vec![
            EpisodeInfo {
                number: 1,
                title: "Winter Is Coming".into(),
                overview: "Ned.".into(),
                air_date: "2011-04-17".into(),
                runtime_s: 3720,
                stills: vec![ImageRef {
                    url: format!("{}/poster", server.url),
                    ..ImageRef::default()
                }],
                ..EpisodeInfo::default()
            },
            // No title and no absolute number: the stored values survive.
            EpisodeInfo {
                number: 2,
                overview: "The kingsroad.".into(),
                air_date: "2011-04-24".into(),
                runtime_s: 3360,
                ..EpisodeInfo::default()
            },
        ],
        ..SeasonInfo::default()
    };
    let s2 = SeasonInfo {
        provider: "tmdb".into(),
        series_id: "1399".into(),
        number: 2,
        title: "Season 2".into(),
        episodes: vec![EpisodeInfo {
            number: 1,
            title: "The North Remembers".into(),
            runtime_s: 3180,
            ..EpisodeInfo::default()
        }],
        ..SeasonInfo::default()
    };
    let p = tmdb_series_provider(info, vec![(1, s1), (2, s2)]);
    let svc = new_svc(Arc::clone(&store), vec![provider(p)]);

    let outcome = refresh_series(&svc, "s1").await.expect("refresh");
    assert_eq!(outcome, Outcome::Matched);
    let want = catalog::SeriesUpdate {
        title: "Game of Thrones".into(),
        sort_title: "game of thrones".into(),
        original_title: "Game of Thrones".into(),
        original_language: "en".into(),
        year: 2011,
        first_air_date: "2011-04-17".into(),
        status: "Ended".into(),
        overview: "Noble families fight.".into(),
        tagline: "Winter Is Coming".into(),
        homepage: "https://hbo.example".into(),
        content_rating: "TV-MA".into(),
        ratings: r#"[{"source":"tmdb","value":8.4,"votes":22000}]"#.into(),
        genres: vec!["Drama".into()],
        keywords: vec!["dragons".into()],
        production_companies: vec!["HBO".into()],
        production_countries: vec!["US".into()],
        spoken_languages: vec!["English".into()],
        networks: vec!["HBO".into()],
        match_status: catalog::MATCH_MATCHED.into(),
        ..catalog::SeriesUpdate::default()
    };
    let applied = store.with(|state| state.series_applied.clone());
    assert_eq!(applied.len(), 1);
    assert_eq!(applied[0], want);
    let ids = store.with(|state| state.ids["s1"].clone());
    assert_eq!(ids["tmdb"], "1399");
    assert_eq!(ids["imdb"], "tt0944947");
    let data = store
        .with(|state| {
            state
                .series_data
                .get("s1")
                .and_then(|d| d.get("tmdb"))
                .cloned()
        })
        .expect("provider data");
    assert_eq!(data.payload, br#"{"id":1399}"#);
    assert_eq!(data.fetched_at, fixed_now());

    let want_episodes = vec![
        catalog::EpisodeUpdate {
            absolute_number: 100,
            title: "Winter Is Coming".into(),
            overview: "Ned.".into(),
            air_date: "2011-04-17".into(),
            runtime_s: 3720,
            match_status: catalog::MATCH_MATCHED.into(),
        },
        catalog::EpisodeUpdate {
            absolute_number: 7,
            title: "old 2".into(),
            overview: "The kingsroad.".into(),
            air_date: "2011-04-24".into(),
            runtime_s: 3360,
            match_status: catalog::MATCH_MATCHED.into(),
        },
        catalog::EpisodeUpdate {
            absolute_number: 0,
            title: "The North Remembers".into(),
            overview: String::new(),
            air_date: String::new(),
            runtime_s: 3180,
            match_status: catalog::MATCH_MATCHED.into(),
        },
    ];
    assert_eq!(
        store.with(|state| state.episode_applied.clone()),
        want_episodes
    );
    let untouched = store.with(|state| state.episodes["se1"][2].clone());
    assert_eq!(untouched.title, "old 3");
    assert_eq!(untouched.match_status, "");

    // Images are stored per owner the way movie images are.
    let kinds = |owner: &str| {
        store.with(|state| {
            state
                .images
                .get(owner)
                .map(|images| {
                    images
                        .iter()
                        .map(|image| (image.kind.clone(), image.clone()))
                        .collect::<std::collections::BTreeMap<_, _>>()
                })
                .unwrap_or_default()
        })
    };
    let ser = kinds("s1");
    assert_eq!(ser[catalog::IMAGE_POSTER].file_path, "images/s1/poster.jpg");
    assert_eq!(
        ser[catalog::IMAGE_BACKDROP].file_path,
        "images/s1/backdrop.jpg"
    );
    assert_eq!(ser[catalog::IMAGE_POSTER].owner_kind, catalog::OWNER_SERIES);
    let season_poster = kinds("se1")[catalog::IMAGE_POSTER].clone();
    assert_eq!(season_poster.owner_kind, catalog::OWNER_SEASON);
    assert_eq!(season_poster.file_path, "images/se1/poster.jpg");
    let thumb = kinds("ep1")[catalog::IMAGE_THUMB].clone();
    assert_eq!(thumb.owner_kind, catalog::OWNER_EPISODE);
    assert_eq!(thumb.file_path, "images/ep1/thumb.jpg");
    assert!(!kinds("ep2").contains_key(catalog::IMAGE_THUMB));
    assert!(!kinds("ep4").contains_key(catalog::IMAGE_THUMB));
}

#[tokio::test]
async fn refresh_series_uses_stored_id_skips_search() {
    let store = Arc::new(series_store());
    store.with(|state| {
        state.ids.insert(
            "s1".to_string(),
            std::collections::BTreeMap::from([("tmdb".to_string(), "99".to_string())]),
        );
    });
    let p = tmdb_series_provider(
        SeriesInfo {
            external_id: "99".into(),
            title: "Game of Thrones".into(),
            year: 2011,
            ..SeriesInfo::default()
        },
        vec![],
    );
    let provider = Arc::new(p);
    let svc = new_svc(
        Arc::clone(&store),
        vec![provider.clone() as Arc<dyn Provider>],
    );
    let outcome = refresh_series(&svc, "s1").await.expect("refresh");
    assert_eq!(outcome, Outcome::Matched);
    assert!(provider.searches().is_empty());
    assert!(provider
        .series_searches
        .lock()
        .expect("searches")
        .is_empty());
    assert_eq!(provider.series_fetches(), vec!["99"]);
}

#[tokio::test]
async fn refresh_series_stored_id_not_found_falls_back_to_search() {
    let store = Arc::new(series_store());
    store.with(|state| {
        state.ids.insert(
            "s1".to_string(),
            std::collections::BTreeMap::from([("tmdb".to_string(), "gone".to_string())]),
        );
    });
    let mut p = tmdb_series_provider(
        SeriesInfo {
            external_id: "2".into(),
            title: "Game of Thrones".into(),
            year: 2011,
            ..SeriesInfo::default()
        },
        vec![],
    );
    p.series_not_found.push("gone".to_string());
    let svc = new_svc(Arc::clone(&store), vec![provider(p)]);
    let outcome = refresh_series(&svc, "s1").await.expect("refresh");
    assert_eq!(outcome, Outcome::Matched);
    let ids = store.with(|state| state.ids["s1"].clone());
    assert_eq!(ids["tmdb"], "2");
}

#[tokio::test]
async fn refresh_series_unmatched_writes_nothing() {
    let store = Arc::new(series_store());
    let mut p = ScriptedProvider::new("tmdb");
    p.series_search = vec![Candidate {
        external_id: "1".into(),
        title: "Dunkirk".into(),
        year: 2011,
        popularity: 9.0,
        ..Candidate::default()
    }];
    let provider = Arc::new(p);
    let svc = new_svc(
        Arc::clone(&store),
        vec![provider.clone() as Arc<dyn Provider>],
    );
    let outcome = refresh_series(&svc, "s1").await.expect("refresh");
    assert_eq!(outcome, Outcome::Unmatched);
    assert_eq!(store.with(|state| state.writes), 0);
    assert!(provider.series_fetches().is_empty());
}

#[tokio::test]
async fn refresh_series_provider_error_writes_nothing() {
    let store = Arc::new(series_store());
    let mut p = ScriptedProvider::new("tmdb");
    p.series_search_fail = Some(Failure::Other);
    let svc = new_svc(Arc::clone(&store), vec![provider(p)]);
    let (outcome, error) = svc.refresh_series("s1", &token()).await;
    assert!(error.is_some());
    assert_eq!(outcome, None);
    assert_eq!(store.with(|state| state.writes), 0);
}

#[tokio::test]
async fn refresh_series_not_configured_skips() {
    let store = Arc::new(series_store());
    let mut p = ScriptedProvider::new("tmdb");
    p.series_search_fail = Some(Failure::NotConfigured);
    let svc = new_svc(Arc::clone(&store), vec![provider(p)]);
    let outcome = refresh_series(&svc, "s1").await.expect("refresh");
    assert_eq!(outcome, Outcome::Skipped);
    assert_eq!(store.with(|state| state.writes), 0);
}

#[tokio::test]
async fn refresh_series_locked_fields() {
    let store = Arc::new(series_store());
    store.with(|state| {
        let series = state.series.get_mut("s1").expect("series");
        series.overview = "mine".into();
        series.locked_fields = vec!["overview".to_string()];
        let episode = &mut state.episodes.get_mut("se1").expect("episodes")[0];
        episode.overview = "my episode".into();
        episode.locked_fields = vec!["overview".to_string()];
    });
    let p = tmdb_series_provider(
        SeriesInfo {
            external_id: "1".into(),
            title: "Game of Thrones".into(),
            year: 2011,
            overview: "theirs".into(),
            ..SeriesInfo::default()
        },
        vec![(
            1,
            SeasonInfo {
                number: 1,
                episodes: vec![EpisodeInfo {
                    number: 1,
                    title: "Pilot".into(),
                    overview: "their episode".into(),
                    ..EpisodeInfo::default()
                }],
                ..SeasonInfo::default()
            },
        )],
    );
    let svc = new_svc(Arc::clone(&store), vec![provider(p)]);
    refresh_series(&svc, "s1").await.expect("refresh");
    assert_eq!(
        store.with(|state| state.series_applied[0].overview.clone()),
        "theirs"
    );
    assert_eq!(
        store.with(|state| state.series["s1"].overview.clone()),
        "mine"
    );
    assert_eq!(
        store.with(|state| state.episodes["se1"][0].overview.clone()),
        "my episode"
    );
    assert_eq!(
        store.with(|state| state.episodes["se1"][0].title.clone()),
        "Pilot"
    );
}

#[tokio::test]
async fn refresh_series_unknown_season_skipped() {
    let store = Arc::new(series_store());
    let p = tmdb_series_provider(
        SeriesInfo {
            external_id: "1".into(),
            title: "Game of Thrones".into(),
            year: 2011,
            ..SeriesInfo::default()
        },
        vec![(
            1,
            SeasonInfo {
                number: 1,
                episodes: vec![EpisodeInfo {
                    number: 1,
                    title: "Pilot".into(),
                    ..EpisodeInfo::default()
                }],
                ..SeasonInfo::default()
            },
        )],
    );
    let svc = new_svc(Arc::clone(&store), vec![provider(p)]);
    let outcome = refresh_series(&svc, "s1").await.expect("refresh");
    assert_eq!(outcome, Outcome::Matched);
    let applied = store.with(|state| state.episode_applied.clone());
    assert_eq!(applied.len(), 1);
    assert_eq!(applied[0].title, "Pilot");
    assert_eq!(
        store.with(|state| state.episodes["se2"][0].title.clone()),
        "old 4"
    );
}

#[tokio::test]
async fn refresh_series_season_error_leaves_matched() {
    let store = Arc::new(series_store());
    let mut p = tmdb_series_provider(
        SeriesInfo {
            external_id: "1".into(),
            title: "Game of Thrones".into(),
            year: 2011,
            ..SeriesInfo::default()
        },
        vec![],
    );
    p.season_fail = Some(Failure::Other);
    let svc = new_svc(Arc::clone(&store), vec![provider(p)]);
    let (outcome, error) = svc.refresh_series("s1", &token()).await;
    assert!(error.is_some(), "the season failure is reported");
    assert_eq!(outcome, Some(Outcome::Matched), "the series was applied");
    assert_eq!(store.with(|state| state.series_applied.len()), 1);
}

#[tokio::test]
async fn refresh_series_library() {
    let store = Arc::new(FakeStore::default());
    store.with(|state| {
        for id in ["s1", "s2", "s3", "s4"] {
            let status = if id == "s3" {
                catalog::MATCH_MANUAL
            } else {
                catalog::MATCH_UNMATCHED
            };
            state.series.insert(
                id.to_string(),
                Series {
                    id: id.to_string(),
                    library_id: "lib".to_string(),
                    title: format!("Show {id}"),
                    year: 2000,
                    match_status: status.to_string(),
                    ..Series::default()
                },
            );
            state.series_order.push(id.to_string());
        }
        state
            .fail_get
            .insert("s4".to_string(), "db down".to_string());
    });
    let p = tmdb_series_provider(
        SeriesInfo {
            external_id: "1".into(),
            title: "Show s1".into(),
            year: 2000,
            ..SeriesInfo::default()
        },
        vec![],
    );
    let svc = new_svc(Arc::clone(&store), vec![provider(p)]);
    let progress = std::sync::Mutex::new(Vec::new());
    let (result, error) = svc
        .refresh_series_library("lib", &token(), &|p: Progress| {
            progress.lock().expect("progress").push(p)
        })
        .await;
    assert!(error.is_none(), "{error:?}");
    assert_eq!(result.matched, 1);
    assert_eq!(result.unmatched, 1);
    assert_eq!(result.skipped, 1);
    assert_eq!(result.failed, 1);
    assert_eq!(result.errors.len(), 1);
    assert!(result.errors[0].contains("db down"));
    let want: Vec<Progress> = (0..=4).map(|done| Progress { done, total: 4 }).collect();
    assert_eq!(progress.lock().expect("progress").clone(), want);
}

#[tokio::test]
async fn refresh_series_library_cancel() {
    let store = Arc::new(FakeStore::default());
    store.with(|state| {
        for id in ["a", "b", "c"] {
            state.series.insert(
                id.to_string(),
                Series {
                    id: id.to_string(),
                    library_id: "lib".to_string(),
                    title: format!("Show {id}"),
                    ..Series::default()
                },
            );
            state.series_order.push(id.to_string());
        }
    });
    let svc = new_svc(
        Arc::clone(&store),
        vec![provider(ScriptedProvider::new("tmdb"))],
    );
    let cancel = CancellationToken::new();
    let cancel_in = cancel.clone();
    let done = std::sync::Mutex::new(Vec::new());
    let (_, error) = svc
        .refresh_series_library("lib", &cancel, &|p: Progress| {
            done.lock().expect("done").push(p.done);
            if p.done == 1 {
                cancel_in.cancel();
            }
        })
        .await;
    assert!(matches!(error, Some(Error::Canceled)), "{error:?}");
    assert_eq!(done.lock().expect("done").clone(), vec![0, 1]);
}

#[tokio::test]
async fn refresh_series_unsafe_id_rejected() {
    for id in ["", ".", "..", "../x", "a/b", "a\\b", "/etc"] {
        let store = Arc::new(series_store());
        store.with(|state| {
            state.series.insert(
                id.to_string(),
                Series {
                    id: id.to_string(),
                    title: "Show".to_string(),
                    ..Series::default()
                },
            );
        });
        let p = tmdb_series_provider(
            SeriesInfo {
                external_id: "1".into(),
                title: "Show".into(),
                ..SeriesInfo::default()
            },
            vec![],
        );
        let provider = Arc::new(p);
        let svc = new_svc(
            Arc::clone(&store),
            vec![provider.clone() as Arc<dyn Provider>],
        );
        let (outcome, error) = svc.refresh_series(id, &token()).await;
        assert!(error.is_some(), "id {id:?}");
        assert_eq!(outcome, None, "id {id:?}");
        assert_eq!(store.with(|state| state.writes), 0, "id {id:?}");
        assert!(
            provider
                .series_searches
                .lock()
                .expect("searches")
                .is_empty(),
            "id {id:?}"
        );
    }
}

#[test]
fn merged_series_fills_gaps() {
    let merged = super::merge::merge_series_infos(&[
        SeriesInfo {
            title: "A".into(),
            networks: vec!["n".into()],
            posters: vec![ImageRef {
                url: "1".into(),
                ..ImageRef::default()
            }],
            other_ids: std::collections::BTreeMap::from([("imdb".to_string(), "ttA".to_string())]),
            ..SeriesInfo::default()
        },
        SeriesInfo {
            title: "B".into(),
            overview: "b".into(),
            genres: vec!["g".into()],
            keywords: vec!["k".into()],
            networks: vec!["other".into()],
            posters: vec![ImageRef {
                url: "2".into(),
                ..ImageRef::default()
            }],
            other_ids: std::collections::BTreeMap::from([
                ("imdb".to_string(), "ttB".to_string()),
                ("tvdb".to_string(), "7".to_string()),
            ]),
            ..SeriesInfo::default()
        },
    ]);
    assert_eq!(merged.title, "A");
    assert_eq!(merged.overview, "b");
    assert_eq!(merged.genres, vec!["g"]);
    assert_eq!(merged.keywords, vec!["k"]);
    assert_eq!(merged.networks, vec!["n"]);
    assert_eq!(merged.posters.len(), 2);
    assert_eq!(
        merged.other_ids,
        std::collections::BTreeMap::from([
            ("imdb".to_string(), "ttA".to_string()),
            ("tvdb".to_string(), "7".to_string()),
        ])
    );
}

#[allow(dead_code)]
fn unused(_: CollectionRef) {}
