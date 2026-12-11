//! The movie and series service tests: ports of `match_test.go`,
//! `service_test.go` and `series_test.go`. They drive the real `Service` over
//! the in-memory [`FakeStore`] and the scripted provider, as the Go tests did.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::store::Store as MetadataStore;
use super::*;
use crate::testing::{Failure, FakeStore, ScriptedProvider};
use moss_catalog::{CollectionRef, Episode, Movie, MovieUpdate, Season, Series};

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
        match_status: moss_catalog::MATCH_UNMATCHED.to_string(),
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
            r#"[{"source":"tmdb","value":7.8,"votes":123},{"source":"imdb","value":8.0,"votes":9}]"#
                .into(),
        genres: vec!["SF".into()],
        keywords: vec!["desert".into()],
        production_companies: vec!["Legendary".into()],
        production_countries: vec!["US".into()],
        spoken_languages: vec!["en".into()],
        collection_name: "Dune Collection".into(),
        match_status: moss_catalog::MATCH_MATCHED.into(),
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
    m.match_status = moss_catalog::MATCH_MANUAL.into();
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
    assert_eq!(u.ratings, r#"[{"source":"b","value":1.0,"votes":2}]"#);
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
        mk("a", "Alpha", moss_catalog::MATCH_UNMATCHED),
        mk("b", "Beta", moss_catalog::MATCH_UNMATCHED),
        mk("c", "Gamma", moss_catalog::MATCH_MANUAL),
        mk("d", "Delta", moss_catalog::MATCH_UNMATCHED),
        mk("e", "Epsilon", moss_catalog::MATCH_UNMATCHED),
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
            match_status: moss_catalog::MATCH_UNMATCHED.to_string(),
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

    let value = serde_json::to_value(&result).expect("json");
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
        match_status: moss_catalog::MATCH_UNMATCHED.to_string(),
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
        moss_catalog::MATCH_MATCHED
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
                match_status: moss_catalog::MATCH_UNMATCHED.to_string(),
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
    let server = crate::testing::MediaServer::start().await;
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
                large_stills: vec![ImageRef {
                    url: format!("{}/backdrop", server.url),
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
    let want = moss_catalog::SeriesUpdate {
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
        match_status: moss_catalog::MATCH_MATCHED.into(),
        ..moss_catalog::SeriesUpdate::default()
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
        moss_catalog::EpisodeUpdate {
            absolute_number: 100,
            title: "Winter Is Coming".into(),
            overview: "Ned.".into(),
            air_date: "2011-04-17".into(),
            runtime_s: 3720,
            match_status: moss_catalog::MATCH_MATCHED.into(),
        },
        moss_catalog::EpisodeUpdate {
            absolute_number: 7,
            title: "old 2".into(),
            overview: "The kingsroad.".into(),
            air_date: "2011-04-24".into(),
            runtime_s: 3360,
            match_status: moss_catalog::MATCH_MATCHED.into(),
        },
        moss_catalog::EpisodeUpdate {
            absolute_number: 0,
            title: "The North Remembers".into(),
            overview: String::new(),
            air_date: String::new(),
            runtime_s: 3180,
            match_status: moss_catalog::MATCH_MATCHED.into(),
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
    assert_eq!(
        ser[moss_catalog::IMAGE_POSTER].file_path,
        "images/s1/poster.jpg"
    );
    assert_eq!(
        ser[moss_catalog::IMAGE_BACKDROP].file_path,
        "images/s1/backdrop.jpg"
    );
    assert_eq!(
        ser[moss_catalog::IMAGE_POSTER].owner_kind,
        moss_catalog::OWNER_SERIES
    );
    let season_poster = kinds("se1")[moss_catalog::IMAGE_POSTER].clone();
    assert_eq!(season_poster.owner_kind, moss_catalog::OWNER_SEASON);
    assert_eq!(season_poster.file_path, "images/se1/poster.jpg");
    let thumb = kinds("ep1")[moss_catalog::IMAGE_THUMB].clone();
    assert_eq!(thumb.owner_kind, moss_catalog::OWNER_EPISODE);
    assert_eq!(thumb.file_path, "images/ep1/thumb.jpg");
    let still = kinds("ep1")[moss_catalog::IMAGE_STILL].clone();
    assert_eq!(still.owner_kind, moss_catalog::OWNER_EPISODE);
    assert_eq!(still.file_path, "images/ep1/still.jpg");
    assert!(!kinds("ep2").contains_key(moss_catalog::IMAGE_THUMB));
    assert!(!kinds("ep2").contains_key(moss_catalog::IMAGE_STILL));
    assert!(!kinds("ep4").contains_key(moss_catalog::IMAGE_THUMB));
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
                moss_catalog::MATCH_MANUAL
            } else {
                moss_catalog::MATCH_UNMATCHED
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

// ---------------------------------------------------------------------------
// Routing: which provider answers for movies and for series.

fn dune_at(provider: &str) -> ScriptedProvider {
    let mut p = tmdb_provider(vec![MovieInfo {
        external_id: "1".into(),
        title: "Dune".into(),
        year: 2021,
        overview: format!("from {provider}"),
        ..MovieInfo::default()
    }]);
    p.name = provider.to_string();
    p
}

fn thrones_at(provider: &str) -> ScriptedProvider {
    let mut p = tmdb_series_provider(
        SeriesInfo {
            external_id: "7".into(),
            title: "Game of Thrones".into(),
            year: 2011,
            overview: format!("from {provider}"),
            ..SeriesInfo::default()
        },
        vec![],
    );
    p.name = provider.to_string();
    p
}

/// Both providers know the same movie and the same series.
fn both() -> (Arc<ScriptedProvider>, Arc<ScriptedProvider>) {
    let mut tmdb = dune_at("tmdb");
    let series = thrones_at("tmdb");
    tmdb.series_search = series.series_search;
    tmdb.series = series.series;
    let mut tvdb = dune_at("tvdb");
    let series = thrones_at("tvdb");
    tvdb.series_search = series.series_search;
    tvdb.series = series.series;
    (Arc::new(tmdb), Arc::new(tvdb))
}

fn routed(
    store: &Arc<FakeStore>,
    tmdb: &Arc<ScriptedProvider>,
    tvdb: &Arc<ScriptedProvider>,
    choice: Choice,
) -> (Service, Arc<Routing>) {
    let routing = Routing::new(choice);
    let svc = new_svc(
        Arc::clone(store),
        vec![
            Arc::clone(tmdb) as Arc<dyn Provider>,
            Arc::clone(tvdb) as Arc<dyn Provider>,
        ],
    )
    .with_routing(Arc::clone(&routing));
    (svc, routing)
}

#[tokio::test]
async fn tmdb_choice_asks_only_tmdb() {
    let store = Arc::new(FakeStore::new(vec![dune()]));
    let (tmdb, tvdb) = both();
    let (svc, _) = routed(&store, &tmdb, &tvdb, Choice::Tmdb);
    assert_eq!(
        refresh(&svc, "m1").await.expect("refresh"),
        Outcome::Matched
    );
    assert_eq!(store.with(|s| s.applied[0].overview.clone()), "from tmdb");
    assert_eq!(tvdb.calls(), 0);
}

#[tokio::test]
async fn tvdb_choice_asks_only_tvdb_for_movies_and_series() {
    let store = Arc::new(series_store());
    store.with(|s| {
        s.movies.insert("m1".to_string(), dune());
    });
    let (tmdb, tvdb) = both();
    let (svc, _) = routed(&store, &tmdb, &tvdb, Choice::Tvdb);
    assert_eq!(refresh(&svc, "m1").await.expect("movie"), Outcome::Matched);
    assert_eq!(
        refresh_series(&svc, "s1").await.expect("series"),
        Outcome::Matched
    );
    assert_eq!(store.with(|s| s.applied[0].overview.clone()), "from tvdb");
    assert_eq!(tmdb.calls(), 0);
    assert_eq!(tvdb.series_fetches(), vec!["7"]);
}

#[tokio::test]
async fn hybrid_asks_tmdb_for_movies_and_tvdb_for_series() {
    let store = Arc::new(series_store());
    store.with(|s| {
        s.movies.insert("m1".to_string(), dune());
    });
    let (tmdb, tvdb) = both();
    let (svc, _) = routed(&store, &tmdb, &tvdb, Choice::Hybrid);
    assert_eq!(refresh(&svc, "m1").await.expect("movie"), Outcome::Matched);
    assert_eq!(tmdb.fetches(), vec!["1"]);
    assert!(tvdb.fetches().is_empty());
    assert_eq!(
        refresh_series(&svc, "s1").await.expect("series"),
        Outcome::Matched
    );
    assert_eq!(tvdb.series_fetches(), vec!["7"]);
    assert!(tmdb.series_fetches().is_empty());
}

#[tokio::test]
async fn a_chosen_provider_without_a_key_is_skipped_not_replaced() {
    let store = Arc::new(FakeStore::new(vec![dune()]));
    let (tmdb, _) = both();
    let mut unconfigured = dune_at("tvdb");
    unconfigured.search_fail = Some(Failure::NotConfigured);
    let tvdb = Arc::new(unconfigured);
    let (svc, _) = routed(&store, &tmdb, &tvdb, Choice::Tvdb);
    assert_eq!(
        refresh(&svc, "m1").await.expect("refresh"),
        Outcome::Skipped
    );
    assert_eq!(tmdb.calls(), 0, "TMDB must not stand in for TVDB");
    assert_eq!(store.with(|s| s.writes), 0);
}

#[tokio::test]
async fn the_choice_changes_while_running() {
    let store = Arc::new(FakeStore::new(vec![dune()]));
    let (tmdb, tvdb) = both();
    let (svc, routing) = routed(&store, &tmdb, &tvdb, Choice::Tmdb);
    refresh(&svc, "m1").await.expect("first");
    assert_eq!(tvdb.calls(), 0);
    routing.set(Choice::Tvdb);
    refresh(&svc, "m1").await.expect("second");
    assert_eq!(tvdb.fetches(), vec!["1"]);
    assert_eq!(
        store.with(|s| s.applied.last().map(|a| a.overview.clone())),
        Some("from tvdb".to_string())
    );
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

#[tokio::test]
async fn wanted_title_gets_its_guide_without_a_library() {
    use moss_platform::db::dbtest;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let info = SeriesInfo {
        provider: "tmdb".into(),
        external_id: "42".into(),
        title: "Requested".into(),
        seasons: vec![SeasonInfo {
            number: 1,
            ..SeasonInfo::default()
        }],
        ..SeriesInfo::default()
    };
    let season = SeasonInfo {
        number: 1,
        episodes: vec![
            EpisodeInfo {
                season_number: 1,
                number: 1,
                title: "Pilot".into(),
                ..EpisodeInfo::default()
            },
            EpisodeInfo {
                season_number: 1,
                number: 2,
                ..EpisodeInfo::default()
            },
        ],
        ..SeasonInfo::default()
    };
    let p = tmdb_series_provider(info, vec![(1, season)]);
    let data_dir = tempfile::tempdir().expect("data dir").keep();
    let service = Service::new(
        Arc::clone(&cat) as Arc<dyn MetadataStore>,
        vec![provider(p)],
        super::ServiceConfig {
            data_dir: data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service");

    let mut title = moss_catalog::TitleMetadata {
        kind: moss_catalog::TITLE_SERIES.to_string(),
        provider: "tmdb".to_string(),
        provider_id: "42".to_string(),
        title: "Requested".to_string(),
        ..moss_catalog::TitleMetadata::default()
    };
    cat.upsert_title_metadata(&mut title).await.expect("title");
    service.want_title(&title.id, &token()).await.expect("want");

    let rows = cat
        .guide_rows_for_test(&title.id)
        .await
        .expect("guide rows");
    assert_eq!(rows, 3, "one season row and two episode rows");
    // The sweep keeps a wanted title that no library holds.
    let deleted = cat
        .delete_title_metadata(&[title.id.clone()])
        .await
        .expect("sweep");
    assert_eq!(deleted.deleted, 0);
}

#[tokio::test]
async fn refresh_stores_provider_seasons_the_library_lacks_in_the_guide() {
    use moss_platform::db::dbtest;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let library = moss_catalog::testing::show_library(&cat).await;
    let series = moss_catalog::testing::series(&cat, &library, "Lacking", 2020).await;
    moss_catalog::testing::season(&cat, &series, 1).await;

    let episode = |season: i64, number: i64| EpisodeInfo {
        season_number: season,
        number,
        title: format!("S{season}E{number}"),
        ..EpisodeInfo::default()
    };
    let info = SeriesInfo {
        provider: "tmdb".into(),
        external_id: "77".into(),
        title: "Lacking".into(),
        year: 2020,
        seasons: vec![
            SeasonInfo {
                number: 1,
                ..SeasonInfo::default()
            },
            SeasonInfo {
                number: 2,
                ..SeasonInfo::default()
            },
        ],
        ..SeriesInfo::default()
    };
    let s1 = SeasonInfo {
        number: 1,
        episodes: vec![episode(1, 1)],
        ..SeasonInfo::default()
    };
    let s2 = SeasonInfo {
        number: 2,
        episodes: vec![episode(2, 1), episode(2, 2)],
        ..SeasonInfo::default()
    };
    let p = tmdb_series_provider(info, vec![(1, s1), (2, s2)]);
    let data_dir = tempfile::tempdir().expect("data dir").keep();
    let service = Service::new(
        Arc::clone(&cat) as Arc<dyn MetadataStore>,
        vec![provider(p)],
        super::ServiceConfig {
            data_dir: data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service");

    refresh_series(&service, &series.id).await.expect("refresh");

    let stored = cat.get_series(&series.id).await.expect("series");
    assert!(
        !stored.metadata_id.is_empty(),
        "refresh made the series row"
    );
    let rows = cat
        .guide_rows_for_test(&stored.metadata_id)
        .await
        .expect("guide rows");
    // Two season rows and three episode rows, though the library holds season 1 only.
    assert_eq!(rows, 5, "the guide lists season 2 as well");
}

/// Every file under `dir`, recursively.
fn files_under(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(files_under(&path));
        } else {
            out.push(path);
        }
    }
    out
}

#[tokio::test]
async fn guide_still_files_go_with_their_rows() {
    use moss_platform::db::dbtest;
    let server = crate::testing::MediaServer::start().await;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let still = |number: i64| EpisodeInfo {
        season_number: 1,
        number,
        title: format!("E{number}"),
        stills: vec![ImageRef {
            url: format!("{}/poster", server.url),
            ..ImageRef::default()
        }],
        ..EpisodeInfo::default()
    };
    let info = SeriesInfo {
        provider: "tmdb".into(),
        external_id: "43".into(),
        title: "Stills".into(),
        seasons: vec![SeasonInfo {
            number: 1,
            ..SeasonInfo::default()
        }],
        ..SeriesInfo::default()
    };
    let season = |episodes: Vec<EpisodeInfo>| SeasonInfo {
        number: 1,
        episodes,
        ..SeasonInfo::default()
    };
    let p = tmdb_series_provider(info.clone(), vec![(1, season(vec![still(1), still(2)]))]);
    let data_dir = tempfile::tempdir().expect("data dir").keep();
    let service = Service::new(
        Arc::clone(&cat) as Arc<dyn MetadataStore>,
        vec![provider(p)],
        super::ServiceConfig {
            data_dir: data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service");

    let mut title = moss_catalog::TitleMetadata {
        kind: moss_catalog::TITLE_SERIES.to_string(),
        provider: "tmdb".to_string(),
        provider_id: "43".to_string(),
        title: "Stills".to_string(),
        ..moss_catalog::TitleMetadata::default()
    };
    cat.upsert_title_metadata(&mut title).await.expect("title");
    service.want_title(&title.id, &token()).await.expect("want");
    let images = data_dir.join("images");
    assert_eq!(files_under(&images).len(), 2, "one still per episode");

    // A new guide without episode 2 drops its row and its file.
    let p = tmdb_series_provider(info, vec![(1, season(vec![still(1)]))]);
    let service = Service::new(
        Arc::clone(&cat) as Arc<dyn MetadataStore>,
        vec![provider(p)],
        super::ServiceConfig {
            data_dir: data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service");
    service.want_title(&title.id, &token()).await.expect("want");
    assert_eq!(
        files_under(&images).len(),
        1,
        "the dropped row's file is gone"
    );

    // The sweep deletes an unwanted title and the file of its last still.
    cat.set_title_wanted(&title.id, false)
        .await
        .expect("unwant");
    let later = Service::new(
        Arc::clone(&cat) as Arc<dyn MetadataStore>,
        vec![provider(ScriptedProvider::new("tmdb"))],
        super::ServiceConfig {
            data_dir: data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(|| {
                Timestamp(fixed_now().0 + 400 * moss_platform::timestamp::DAY.0)
            })),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service");
    let swept = later
        .sweep_titles(
            moss_platform::timestamp::Duration(180 * moss_platform::timestamp::DAY.0),
            &token(),
        )
        .await
        .expect("sweep");
    assert_eq!(swept.deleted, 1);
    assert!(
        files_under(&images).is_empty(),
        "the sweep left a still file"
    );
}

// --- which provider the guide comes from ---------------------------------

fn guide_season(number: i64, title: &str, episodes: i64) -> moss_catalog::GuideSeason {
    moss_catalog::GuideSeason {
        number,
        episode_count: episodes,
        episodes: (1..=episodes)
            .map(|n| moss_catalog::GuideEpisode {
                number: n,
                title: format!("{title} S{number}E{n}"),
                ..moss_catalog::GuideEpisode::default()
            })
            .collect(),
        ..moss_catalog::GuideSeason::default()
    }
}

/// What a refresh stored as the guide (provider, season, episode, title) for a
/// library holding the `owned` seasons, when the provider lists the `listed`
/// ones, has the given episode groups, and the guide provider answers as given.
async fn stored_guide(
    owned: &[i64],
    listed: &[i64],
    groups: Option<Vec<moss_catalog::GuideSeason>>,
    guide: Option<&Arc<crate::testing::ScriptedGuide>>,
    tvdb_id: bool,
    provider_ref: &mut Option<Arc<ScriptedProvider>>,
) -> Vec<(String, i64, i64, String)> {
    use moss_platform::db::dbtest;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let library = moss_catalog::testing::show_library(&cat).await;
    let series = moss_catalog::testing::series(&cat, &library, "Guide", 2020).await;
    for number in owned {
        moss_catalog::testing::season(&cat, &series, *number).await;
    }
    let mut other_ids = std::collections::BTreeMap::new();
    if tvdb_id {
        other_ids.insert("tvdb".to_string(), "99".to_string());
    }
    let info = SeriesInfo {
        provider: "tmdb".into(),
        external_id: "5".into(),
        title: "Guide".into(),
        year: 2020,
        other_ids,
        seasons: listed
            .iter()
            .map(|n| SeasonInfo {
                number: *n,
                ..SeasonInfo::default()
            })
            .collect(),
        ..SeriesInfo::default()
    };
    let seasons = listed
        .iter()
        .map(|n| {
            (
                *n,
                SeasonInfo {
                    number: *n,
                    episodes: vec![EpisodeInfo {
                        season_number: *n,
                        number: 1,
                        title: format!("tmdb S{n}E1"),
                        ..EpisodeInfo::default()
                    }],
                    ..SeasonInfo::default()
                },
            )
        })
        .collect();
    let mut p = tmdb_series_provider(info, seasons);
    p.groups = groups;
    let p = Arc::new(p);
    *provider_ref = Some(Arc::clone(&p));
    let data_dir = tempfile::tempdir().expect("data dir").keep();
    let mut service = Service::new(
        Arc::clone(&cat) as Arc<dyn MetadataStore>,
        vec![p as Arc<dyn Provider>],
        super::ServiceConfig {
            data_dir: data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service");
    if let Some(guide) = guide {
        service = service.with_guide_provider(Arc::clone(guide) as Arc<dyn super::GuideProvider>);
    }
    refresh_series(&service, &series.id).await.expect("refresh");
    let stored = cat.get_series(&series.id).await.expect("series");
    cat.guide_titles_for_test(&stored.metadata_id)
        .await
        .expect("guide rows")
}

fn episodes_of(rows: &[(String, i64, i64, String)]) -> Vec<(i64, i64, &str)> {
    rows.iter()
        .filter(|r| r.2 > 0)
        .map(|r| (r.1, r.2, r.3.as_str()))
        .collect()
}

#[tokio::test]
async fn guide_from_the_provider_when_no_source_splits_its_seasons() {
    // The guide provider numbers as many seasons as TMDB lists, and no
    // group splits them: the guide is TMDB's own list.
    let guide = Arc::new(crate::testing::ScriptedGuide::new(
        "tvdb",
        vec![guide_season(1, "tvdb", 2), guide_season(2, "tvdb", 1)],
    ));
    let mut p = None;
    let rows = stored_guide(&[1], &[1, 2], None, Some(&guide), true, &mut p).await;
    assert!(rows.iter().all(|r| r.0 == "tmdb:guide"));
    assert_eq!(
        episodes_of(&rows),
        vec![(1, 1, "tmdb S1E1"), (2, 1, "tmdb S2E1")]
    );
    assert_eq!(guide.asked(), vec!["99"]);
    assert_eq!(
        *p.expect("provider").group_requests.lock().unwrap(),
        vec![2],
        "groups are asked to split TMDB's two seasons"
    );
}

#[tokio::test]
async fn guide_from_a_tmdb_group_when_the_season_list_is_folded() {
    let mut p = None;
    // TMDB folds two aired seasons into season 1; the library holds season
    // 1 only and the series has no guide provider id.
    let rows = stored_guide(
        &[1],
        &[1],
        Some(vec![
            guide_season(1, "group", 1),
            guide_season(2, "group", 1),
        ]),
        None,
        false,
        &mut p,
    )
    .await;
    assert!(rows.iter().all(|r| r.0 == "tmdb:guide"));
    // An episode TMDB lists keeps TMDB's details; one only the group lists
    // takes the group's.
    assert_eq!(
        episodes_of(&rows),
        vec![(1, 1, "tmdb S1E1"), (2, 1, "group S2E1")]
    );
    assert_eq!(
        *p.expect("provider").group_requests.lock().unwrap(),
        vec![1]
    );
}

#[tokio::test]
async fn guide_from_the_guide_provider_when_it_splits_the_list() {
    let guide = Arc::new(crate::testing::ScriptedGuide::new(
        "tvdb",
        vec![guide_season(1, "tvdb", 2), guide_season(2, "tvdb", 1)],
    ));
    let mut p = None;
    let rows = stored_guide(
        &[1],
        &[1],
        Some(vec![
            guide_season(1, "group", 1),
            guide_season(2, "group", 1),
        ]),
        Some(&guide),
        true,
        &mut p,
    )
    .await;
    assert!(rows.iter().all(|r| r.0 == "tvdb:guide"));
    assert_eq!(
        episodes_of(&rows),
        vec![
            (1, 1, "tmdb S1E1"),
            (1, 2, "tvdb S1E2"),
            (2, 1, "tvdb S2E1")
        ]
    );
    assert_eq!(guide.asked(), vec!["99"]);
    assert!(
        p.expect("provider")
            .group_requests
            .lock()
            .unwrap()
            .is_empty(),
        "the guide provider wins over a group"
    );
}

#[tokio::test]
async fn guide_provider_titles_reach_owned_episodes_tmdb_cannot_match() {
    use moss_platform::db::dbtest;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let library = moss_catalog::testing::show_library(&cat).await;
    let series = moss_catalog::testing::series(&cat, &library, "Guide", 2020).await;
    let s1 = moss_catalog::testing::season(&cat, &series, 1).await;
    let s2 = moss_catalog::testing::season(&cat, &series, 2).await;
    moss_catalog::testing::episode(&cat, &s1, 1, "file one").await;
    moss_catalog::testing::episode(&cat, &s2, 1, "file two").await;
    let mut other_ids = std::collections::BTreeMap::new();
    other_ids.insert("tvdb".to_string(), "99".to_string());
    let info = SeriesInfo {
        provider: "tmdb".into(),
        external_id: "5".into(),
        title: "Guide".into(),
        year: 2020,
        other_ids,
        seasons: vec![SeasonInfo {
            number: 1,
            ..SeasonInfo::default()
        }],
        ..SeriesInfo::default()
    };
    let seasons = vec![(
        1,
        SeasonInfo {
            number: 1,
            episodes: vec![EpisodeInfo {
                season_number: 1,
                number: 1,
                title: "tmdb S1E1".into(),
                ..EpisodeInfo::default()
            }],
            ..SeasonInfo::default()
        },
    )]
    .into_iter()
    .collect();
    let p = Arc::new(tmdb_series_provider(info, seasons));
    let guide = Arc::new(crate::testing::ScriptedGuide::new(
        "tvdb",
        vec![guide_season(1, "tvdb", 1), guide_season(2, "tvdb", 1)],
    ));
    let data_dir = tempfile::tempdir().expect("data dir").keep();
    let service = Service::new(
        Arc::clone(&cat) as Arc<dyn MetadataStore>,
        vec![p as Arc<dyn Provider>],
        super::ServiceConfig {
            data_dir: data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service")
    .with_guide_provider(Arc::clone(&guide) as Arc<dyn super::GuideProvider>);
    refresh_series(&service, &series.id).await.expect("refresh");
    let title = |season: &moss_catalog::Season| {
        let cat = Arc::clone(&cat);
        let id = season.id.clone();
        async move {
            cat.list_episodes(&id).await.expect("episodes")[0]
                .title
                .clone()
        }
    };
    assert_eq!(title(&s1).await, "tmdb S1E1", "TMDB's own match stays");
    assert_eq!(
        title(&s2).await,
        "tvdb S2E1",
        "the guide title replaces the bare one"
    );
}

#[tokio::test]
async fn guide_falls_back_to_the_providers_own_list() {
    let owned: &[i64] = &[1, 2];
    let listed: &[i64] = &[1];
    let own = vec![(1, 1, "tmdb S1E1")];

    // The series has no id at the guide provider.
    let guide = Arc::new(crate::testing::ScriptedGuide::new(
        "tvdb",
        vec![guide_season(1, "tvdb", 2)],
    ));
    let mut p = None;
    let rows = stored_guide(owned, listed, None, Some(&guide), false, &mut p).await;
    assert_eq!(episodes_of(&rows), own);
    assert!(guide.asked().is_empty());

    // There is no guide provider.
    let rows = stored_guide(owned, listed, None, None, true, &mut p).await;
    assert_eq!(episodes_of(&rows), own);

    // The guide provider fails.
    let mut failing = crate::testing::ScriptedGuide::new("tvdb", vec![guide_season(1, "tvdb", 2)]);
    failing.failure = Some(Failure::Unavailable);
    let failing = Arc::new(failing);
    let rows = stored_guide(owned, listed, None, Some(&failing), true, &mut p).await;
    assert_eq!(episodes_of(&rows), own);
    assert_eq!(failing.asked(), vec!["99"], "it was tried first");

    // The guide provider has no key (not configured) or lists nothing.
    let mut unkeyed = crate::testing::ScriptedGuide::new("tvdb", Vec::new());
    unkeyed.failure = Some(Failure::NotConfigured);
    let rows = stored_guide(owned, listed, None, Some(&Arc::new(unkeyed)), true, &mut p).await;
    assert_eq!(episodes_of(&rows), own);
    let empty = Arc::new(crate::testing::ScriptedGuide::new("tvdb", Vec::new()));
    let rows = stored_guide(owned, listed, None, Some(&empty), true, &mut p).await;
    assert_eq!(episodes_of(&rows), own);
}

#[tokio::test]
async fn still_downloads_coalesce_and_preserve_last_view() {
    use moss_catalog::StillFetcher;
    let server = crate::testing::MediaServer::start().await;
    let store = Arc::new(FakeStore::default());
    let viewed = Timestamp(12345);
    store.with(|state| {
        state.images.insert(
            "episode1".into(),
            vec![moss_catalog::Image {
                owner_kind: moss_catalog::OWNER_EPISODE.into(),
                owner_id: "episode1".into(),
                kind: moss_catalog::IMAGE_STILL.into(),
                source_url: format!("{}/backdrop", server.url),
                last_viewed_at: Some(viewed),
                ..Default::default()
            }],
        );
    });
    let service = Arc::new(new_svc(Arc::clone(&store), vec![]));
    let fetcher = StillDownloads::new(
        Arc::clone(&service),
        moss_platform::background::Background::new(),
    );
    for _ in 0..5 {
        fetcher.fetch(moss_catalog::OWNER_EPISODE, "episode1");
    }
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let row = store
                .list_images(moss_catalog::OWNER_EPISODE, "episode1")
                .await
                .unwrap()
                .remove(0);
            if !row.file_path.is_empty()
                && std::path::Path::new(&service.data_dir)
                    .join(&row.file_path)
                    .is_file()
            {
                assert!(row.size_bytes.is_some_and(|size| size > 0));
                assert_eq!(row.last_viewed_at, Some(viewed));
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("still downloaded");
    assert_eq!(server.hits(), 1);
}

#[tokio::test]
async fn still_downloads_respect_off_policy() {
    use moss_catalog::StillFetcher;
    let server = crate::testing::MediaServer::start().await;
    let store = Arc::new(FakeStore::default());
    store.with(|state| {
        state.images.insert(
            "episode1".into(),
            vec![moss_catalog::Image {
                owner_kind: moss_catalog::OWNER_EPISODE.into(),
                owner_id: "episode1".into(),
                kind: moss_catalog::IMAGE_STILL.into(),
                source_url: format!("{}/backdrop", server.url),
                ..Default::default()
            }],
        );
    });
    let service = Arc::new(
        new_svc(Arc::clone(&store), vec![]).with_still_policy(Arc::new(
            moss_platform::live::Live::new(StillPolicy {
                off: true,
                ..Default::default()
            }),
        )),
    );
    StillDownloads::new(service, moss_platform::background::Background::new())
        .fetch(moss_catalog::OWNER_EPISODE, "episode1");
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(server.hits(), 0);
    assert!(store
        .list_images(moss_catalog::OWNER_EPISODE, "episode1")
        .await
        .unwrap()[0]
        .file_path
        .is_empty());
}

#[tokio::test]
async fn still_cleanup_enforces_size_age_and_off() {
    let store = Arc::new(FakeStore::default());
    let live = Arc::new(moss_platform::live::Live::new(StillPolicy {
        max_bytes: 20,
        ..Default::default()
    }));
    let service = new_svc(Arc::clone(&store), vec![]).with_still_policy(Arc::clone(&live));
    for (id, viewed, created) in [
        ("a", None, 1),
        ("b", Some(Timestamp(2)), 2),
        ("c", Some(Timestamp(3)), 3),
        ("d", Some(Timestamp(4)), 4),
    ] {
        let path = format!("{id}.jpg");
        std::fs::write(
            std::path::Path::new(&service.data_dir).join(&path),
            b"1234567890",
        )
        .unwrap();
        store.with(|s| {
            s.images.insert(
                id.into(),
                vec![moss_catalog::Image {
                    id: id.into(),
                    owner_id: id.into(),
                    kind: moss_catalog::IMAGE_STILL.into(),
                    file_path: path,
                    size_bytes: Some(10),
                    created_at: Timestamp(created),
                    last_viewed_at: viewed,
                    ..Default::default()
                }],
            );
        });
    }
    assert_eq!(
        service.clean_stills().await.unwrap(),
        CleanStats {
            evicted: 2,
            freed_bytes: 20
        }
    );
    for id in ["a", "b"] {
        assert!(!std::path::Path::new(&service.data_dir)
            .join(format!("{id}.jpg"))
            .exists());
        assert!(store
            .list_images(moss_catalog::OWNER_EPISODE, id)
            .await
            .unwrap()[0]
            .file_path
            .is_empty());
    }
    for id in ["c", "d"] {
        assert!(std::path::Path::new(&service.data_dir)
            .join(format!("{id}.jpg"))
            .exists());
    }
    live.store(StillPolicy {
        max_age: moss_platform::timestamp::Duration((fixed_now().0 - 4) * 1_000_000),
        ..Default::default()
    });
    assert_eq!(service.clean_stills().await.unwrap().evicted, 1);
    assert!(!std::path::Path::new(&service.data_dir)
        .join("c.jpg")
        .exists());
    assert!(std::path::Path::new(&service.data_dir)
        .join("d.jpg")
        .exists());
    live.store(StillPolicy {
        off: true,
        ..Default::default()
    });
    assert_eq!(service.clean_stills().await.unwrap().evicted, 1);
    assert!(!std::path::Path::new(&service.data_dir)
        .join("d.jpg")
        .exists());
    for id in ["a", "b", "c", "d"] {
        assert!(store
            .list_images(moss_catalog::OWNER_EPISODE, id)
            .await
            .unwrap()
            .is_empty());
    }
}

#[tokio::test]
async fn still_refresh_respects_retention_policy() {
    let server = crate::testing::MediaServer::start().await;
    let store = Arc::new(FakeStore::default());
    let live = Arc::new(moss_platform::live::Live::new(StillPolicy {
        max_age: moss_platform::timestamp::Duration(1_000_000_000),
        ..Default::default()
    }));
    let service = new_svc(Arc::clone(&store), vec![]).with_still_policy(Arc::clone(&live));
    let kinds = || {
        vec![super::images::ImageKinds {
            kind: moss_catalog::IMAGE_STILL.into(),
            refs: vec![ImageRef {
                url: format!("{}/backdrop", server.url),
                ..Default::default()
            }],
        }]
    };
    service
        .refresh_images_for(moss_catalog::OWNER_EPISODE, "e", kinds(), &token())
        .await
        .unwrap();
    let rows = store
        .list_images(moss_catalog::OWNER_EPISODE, "e")
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].file_path.is_empty());
    assert_eq!(server.hits(), 0);
    live.store(StillPolicy {
        off: true,
        ..Default::default()
    });
    service
        .refresh_images_for(moss_catalog::OWNER_EPISODE, "e", kinds(), &token())
        .await
        .unwrap();
    assert!(store
        .list_images(moss_catalog::OWNER_EPISODE, "e")
        .await
        .unwrap()
        .is_empty());
    assert_eq!(server.hits(), 0);
}

#[tokio::test]
async fn series_refresh_defers_or_disables_stills() {
    let server = crate::testing::MediaServer::start().await;
    for off in [false, true] {
        let store = Arc::new(series_store());
        let info = SeriesInfo {
            provider: "tmdb".into(),
            external_id: "1399".into(),
            title: "Game of Thrones".into(),
            year: 2011,
            ..Default::default()
        };
        let season = SeasonInfo {
            number: 1,
            episodes: vec![EpisodeInfo {
                number: 1,
                large_stills: vec![ImageRef {
                    url: format!("{}/backdrop", server.url),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let p = tmdb_series_provider(
            info,
            vec![
                (1, season),
                (
                    2,
                    SeasonInfo {
                        number: 2,
                        ..Default::default()
                    },
                ),
            ],
        );
        let service = new_svc(Arc::clone(&store), vec![provider(p)]).with_still_policy(Arc::new(
            moss_platform::live::Live::new(StillPolicy {
                off,
                max_age: moss_platform::timestamp::Duration(1_000_000_000),
                ..Default::default()
            }),
        ));
        refresh_series(&service, "s1").await.unwrap();
        let images = store
            .list_images(moss_catalog::OWNER_EPISODE, "ep1")
            .await
            .unwrap();
        let still = images.iter().find(|i| i.kind == moss_catalog::IMAGE_STILL);
        if off {
            assert!(still.is_none());
        } else {
            assert!(still.unwrap().file_path.is_empty());
        }
        assert!(!std::path::Path::new(&service.data_dir)
            .join("images/ep1/still.jpg")
            .exists());
    }
    assert_eq!(server.hits(), 0);
}

// --- episode rows for every listed episode --------------------------------

/// A scripted series with the listed episodes per season; every episode has a
/// small and a large still on `url`.
fn rows_provider(url: &str, listed: &[(i64, &[i64])]) -> ScriptedProvider {
    let still = |n: i64| {
        vec![ImageRef {
            url: format!("{url}/poster?{n}"),
            ..ImageRef::default()
        }]
    };
    let info = SeriesInfo {
        provider: "tmdb".into(),
        external_id: "88".into(),
        title: "Rows".into(),
        year: 2020,
        seasons: listed
            .iter()
            .map(|(number, _)| SeasonInfo {
                number: *number,
                ..SeasonInfo::default()
            })
            .collect(),
        ..SeriesInfo::default()
    };
    let seasons = listed
        .iter()
        .map(|(number, episodes)| {
            (
                *number,
                SeasonInfo {
                    number: *number,
                    episodes: episodes
                        .iter()
                        .map(|n| EpisodeInfo {
                            season_number: *number,
                            number: *n,
                            title: format!("S{number}E{n}"),
                            stills: still(*n),
                            large_stills: still(*n + 100),
                            ..EpisodeInfo::default()
                        })
                        .collect(),
                    ..SeasonInfo::default()
                },
            )
        })
        .collect();
    tmdb_series_provider(info, seasons)
}

fn rows_service(
    cat: &Arc<moss_catalog::Store>,
    p: ScriptedProvider,
    keep: bool,
) -> (Service, Arc<moss_platform::live::Live<bool>>) {
    let data_dir = tempfile::tempdir().expect("data dir").keep();
    let live = Arc::new(moss_platform::live::Live::new(keep));
    let service = Service::new(
        Arc::clone(cat) as Arc<dyn MetadataStore>,
        vec![provider(p)],
        super::ServiceConfig {
            data_dir: data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service")
    .with_keep_missing(Arc::clone(&live));
    (service, live)
}

async fn count_rows(db: &moss_platform::db::dbtest::TestDb, sql: &str, arg: &str) -> i64 {
    db.query(sql)
        .bind(arg)
        .fetch_one(db.db())
        .await
        .expect("count")
        .get("n")
        .expect("n")
}

/// The (season, episode, has_file, match_status) of every episode row.
async fn episode_rows(cat: &moss_catalog::Store, series_id: &str) -> Vec<(i64, i64, bool, String)> {
    let mut out = Vec::new();
    for season in cat.list_seasons(series_id).await.expect("seasons") {
        for e in cat.list_episodes(&season.id).await.expect("episodes") {
            out.push((season.number, e.number, e.has_file, e.match_status));
        }
    }
    out
}

#[tokio::test]
async fn refresh_stores_credits_for_episodes_without_a_file() {
    use moss_platform::db::dbtest;
    let server = crate::testing::MediaServer::start().await;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let library = moss_catalog::testing::show_library(&cat).await;
    let series = moss_catalog::testing::series(&cat, &library, "Rows", 2020).await;
    let s1 = moss_catalog::testing::season(&cat, &series, 1).await;
    let owned = moss_catalog::testing::episode(&cat, &s1, 1, "file one").await;
    moss_catalog::testing::episode_file(&cat, &library, &owned, "one.mkv").await;

    let mut p = rows_provider(&server.url, &[(1, &[1, 2]), (2, &[1])]);
    let credit = |name: &str| moss_catalog::Credit {
        provider: "tmdb".into(),
        provider_id: name.into(),
        credit_id: name.into(),
        name: name.into(),
        kind: "crew".into(),
        department: "Directing".into(),
        job: "Director".into(),
        ..moss_catalog::Credit::default()
    };
    p.episode_credits = Some(std::collections::BTreeMap::from([
        ((1, 1), vec![credit("Owned Director")]),
        ((1, 2), vec![credit("Missing Director")]),
        ((2, 1), vec![credit("Later Director")]),
    ]));
    let (service, _) = rows_service(&cat, p, true);
    refresh_series(&service, &series.id).await.expect("refresh");

    let mut names = Vec::new();
    for season in cat.list_seasons(&series.id).await.expect("seasons") {
        for e in cat.list_episodes(&season.id).await.expect("episodes") {
            let credits = cat
                .list_credits(moss_catalog::OWNER_EPISODE, &e.id, "crew", 10)
                .await
                .expect("credits");
            assert_eq!(
                credits.len(),
                1,
                "S{}E{} has credits",
                season.number,
                e.number
            );
            names.push((e.has_file, credits[0].credit.name.clone()));
        }
    }
    assert_eq!(
        names,
        vec![
            (true, "Owned Director".to_string()),
            (false, "Missing Director".to_string()),
            (false, "Later Director".to_string()),
        ]
    );
}

#[tokio::test]
async fn refresh_creates_a_row_for_every_listed_episode() {
    use moss_platform::db::dbtest;
    let server = crate::testing::MediaServer::start().await;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let library = moss_catalog::testing::show_library(&cat).await;
    let series = moss_catalog::testing::series(&cat, &library, "Rows", 2020).await;
    let s1 = moss_catalog::testing::season(&cat, &series, 1).await;
    let owned = moss_catalog::testing::episode(&cat, &s1, 1, "file one").await;
    moss_catalog::testing::episode_file(&cat, &library, &owned, "one.mkv").await;

    let (service, _) = rows_service(
        &cat,
        rows_provider(&server.url, &[(1, &[1, 2]), (2, &[1])]),
        true,
    );
    refresh_series(&service, &series.id).await.expect("refresh");

    assert_eq!(
        episode_rows(&cat, &series.id).await,
        vec![
            (1, 1, true, "matched".to_string()),
            (1, 2, false, "matched".to_string()),
            (2, 1, false, "matched".to_string()),
        ]
    );
    let s1_rows = cat.list_episodes(&s1.id).await.expect("episodes");
    assert_eq!(s1_rows[0].id, owned.id, "the file's row is the same row");
    assert_eq!(s1_rows[1].title, "S1E2");
    for episode in cat.list_seasons(&series.id).await.expect("seasons").iter() {
        for e in cat.list_episodes(&episode.id).await.expect("episodes") {
            let images = cat
                .list_art(moss_catalog::OWNER_EPISODE, &e.id)
                .await
                .expect("images");
            assert!(
                images.iter().any(|i| i.kind == moss_catalog::IMAGE_THUMB),
                "episode {} has its thumb",
                e.number
            );
            assert!(images.iter().any(|i| i.kind == moss_catalog::IMAGE_STILL));
        }
    }
    // Every still (a thumb and a still for each of the three episodes) is
    // owned by the episode's guide row, none by the episode row.
    assert_eq!(
        count_rows(
            &db,
            "SELECT COUNT(*) AS n FROM images WHERE owner_kind = ?",
            moss_catalog::OWNER_METADATA
        )
        .await,
        6,
        "the stills are owned by the guide rows"
    );
    assert_eq!(
        count_rows(
            &db,
            "SELECT COUNT(*) AS n FROM images WHERE owner_kind = ?",
            moss_catalog::OWNER_EPISODE
        )
        .await,
        0,
        "no still is owned by an episode row"
    );

    // A second refresh adds no row and downloads nothing.
    let hits = server.hits();
    refresh_series(&service, &series.id).await.expect("again");
    assert_eq!(episode_rows(&cat, &series.id).await.len(), 3);
    assert_eq!(
        server.hits(),
        hits,
        "an unchanged still is not fetched again"
    );
}

#[tokio::test]
async fn a_scanned_file_joins_the_listed_episode_row() {
    use moss_platform::db::dbtest;
    let server = crate::testing::MediaServer::start().await;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let library = moss_catalog::testing::show_library(&cat).await;
    let series = moss_catalog::testing::series(&cat, &library, "Rows", 2020).await;
    let (service, _) = rows_service(&cat, rows_provider(&server.url, &[(1, &[1, 2])]), true);
    // Nothing is scanned yet; the refresh needs a season to start from.
    moss_catalog::testing::season(&cat, &series, 1).await;
    refresh_series(&service, &series.id).await.expect("refresh");
    let s1 = cat.find_season(&series.id, 1).await.expect("season");
    let row = cat.find_episode(&s1.id, 2).await.expect("row");
    assert!(!row.has_file);
    let hits = server.hits();

    // The scan finds the episode by number and attaches the file.
    let found = cat.find_episode(&s1.id, 2).await.expect("found");
    moss_catalog::testing::episode_file(&cat, &library, &found, "two.mkv").await;
    refresh_series(&service, &series.id).await.expect("again");

    let joined = cat.find_episode(&s1.id, 2).await.expect("joined");
    assert_eq!(joined.id, row.id);
    assert!(joined.has_file);
    assert_eq!(server.hits(), hits, "the file brings no second download");
}

#[tokio::test]
async fn a_dropped_episode_goes_without_a_file_and_unmatches_with_one() {
    use moss_platform::db::dbtest;
    let server = crate::testing::MediaServer::start().await;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let library = moss_catalog::testing::show_library(&cat).await;
    let series = moss_catalog::testing::series(&cat, &library, "Rows", 2020).await;
    moss_catalog::testing::season(&cat, &series, 1).await;
    let (service, _) = rows_service(
        &cat,
        rows_provider(&server.url, &[(1, &[1, 2, 3]), (2, &[1])]),
        true,
    );
    refresh_series(&service, &series.id).await.expect("refresh");
    let s1 = cat.find_season(&series.id, 1).await.expect("season");
    let with_file = cat.find_episode(&s1.id, 3).await.expect("e3");
    moss_catalog::testing::episode_file(&cat, &library, &with_file, "three.mkv").await;
    let gone = cat.find_episode(&s1.id, 2).await.expect("e2");
    let gone_stills = cat
        .list_art(moss_catalog::OWNER_EPISODE, &gone.id)
        .await
        .expect("images");
    assert!(!gone_stills.is_empty());
    assert!(gone_stills
        .iter()
        .all(|i| i.owner_kind == moss_catalog::OWNER_METADATA));

    // The provider now lists only episode 1; season 2 is gone too.
    let (service, _) = rows_service(&cat, rows_provider(&server.url, &[(1, &[1])]), true);
    refresh_series(&service, &series.id).await.expect("refresh");

    assert_eq!(
        episode_rows(&cat, &series.id).await,
        vec![
            (1, 1, false, "matched".to_string()),
            (1, 3, true, "unmatched".to_string()),
        ]
    );
    // The guide no longer lists it, so its guide row and stills went too.
    for image in &gone_stills {
        assert!(cat
            .list_images(moss_catalog::OWNER_METADATA, &image.owner_id)
            .await
            .expect("images")
            .is_empty());
    }
    assert!(
        cat.find_season(&series.id, 2).await.is_err(),
        "the emptied season is deleted"
    );
}

#[tokio::test]
async fn a_provider_error_deletes_no_row() {
    use moss_platform::db::dbtest;
    let server = crate::testing::MediaServer::start().await;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let library = moss_catalog::testing::show_library(&cat).await;
    let series = moss_catalog::testing::series(&cat, &library, "Rows", 2020).await;
    moss_catalog::testing::season(&cat, &series, 1).await;
    let (service, _) = rows_service(&cat, rows_provider(&server.url, &[(1, &[1, 2])]), true);
    refresh_series(&service, &series.id).await.expect("refresh");
    let before = episode_rows(&cat, &series.id).await;

    let mut failing = rows_provider(&server.url, &[(1, &[1, 2])]);
    failing.season_fail = Some(Failure::Unavailable);
    let (service, _) = rows_service(&cat, failing, true);
    assert!(refresh_series(&service, &series.id).await.is_err());
    // A series the provider does not know leaves the rows alone as well.
    let (service, _) = rows_service(&cat, ScriptedProvider::new("tmdb"), true);
    let _ = refresh_series(&service, &series.id).await;
    assert_eq!(episode_rows(&cat, &series.id).await, before);
}

#[tokio::test]
async fn off_creates_no_rows_and_switching_to_off_deletes_them() {
    use moss_platform::db::dbtest;
    let server = crate::testing::MediaServer::start().await;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let library = moss_catalog::testing::show_library(&cat).await;

    // Off from the start: only the episode with a file has a row.
    let series = moss_catalog::testing::series(&cat, &library, "Rows", 2020).await;
    let s1 = moss_catalog::testing::season(&cat, &series, 1).await;
    let owned = moss_catalog::testing::episode(&cat, &s1, 1, "file one").await;
    moss_catalog::testing::episode_file(&cat, &library, &owned, "one.mkv").await;
    let (service, live) = rows_service(
        &cat,
        rows_provider(&server.url, &[(1, &[1, 2]), (2, &[1])]),
        false,
    );
    refresh_series(&service, &series.id).await.expect("refresh");
    assert_eq!(
        episode_rows(&cat, &series.id).await,
        vec![(1, 1, true, "matched".to_string())]
    );

    // Keep: rows appear. Then off: the rows without a file go, with their images.
    live.store(true);
    refresh_series(&service, &series.id).await.expect("keep");
    assert_eq!(episode_rows(&cat, &series.id).await.len(), 3);
    let s1_rows = cat.list_episodes(&s1.id).await.expect("episodes");
    let missing = s1_rows
        .iter()
        .find(|e| e.number == 2)
        .expect("e2")
        .id
        .clone();
    live.store(false);
    service.clean_episodes_without_files().await.expect("clean");
    assert_eq!(
        episode_rows(&cat, &series.id).await,
        vec![(1, 1, true, "matched".to_string())]
    );
    assert!(cat
        .list_images(moss_catalog::OWNER_EPISODE, &missing)
        .await
        .expect("images")
        .is_empty());
    assert!(cat.find_season(&series.id, 2).await.is_err());
}

#[tokio::test]
async fn a_cached_title_keeps_its_stills_on_the_guide_rows() {
    use moss_platform::db::dbtest;
    let server = crate::testing::MediaServer::start().await;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let (service, _) = rows_service(&cat, rows_provider(&server.url, &[(1, &[1, 2])]), true);
    let mut title = moss_catalog::TitleMetadata {
        kind: moss_catalog::TITLE_SERIES.to_string(),
        provider: "tmdb".to_string(),
        provider_id: "88".to_string(),
        title: "Rows".to_string(),
        ..moss_catalog::TitleMetadata::default()
    };
    cat.upsert_title_metadata(&mut title).await.expect("title");
    service.want_title(&title.id, &token()).await.expect("want");
    assert_eq!(
        count_rows(
            &db,
            "SELECT COUNT(*) AS n FROM images WHERE owner_kind = ?",
            moss_catalog::OWNER_METADATA
        )
        .await,
        4,
        "a thumb and a still per episode, owned by the guide rows"
    );
}

// --- the cache size cap ---------------------------------------------------

#[tokio::test]
async fn cache_size_cap_deletes_the_least_recently_used_titles() {
    use moss_platform::db::dbtest;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let data_dir = tempfile::tempdir().expect("data dir").keep();
    let service = Service::new(
        Arc::clone(&cat) as Arc<dyn MetadataStore>,
        vec![provider(ScriptedProvider::new("tmdb"))],
        super::ServiceConfig {
            data_dir: data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service");
    std::fs::create_dir_all(data_dir.join("images")).expect("images dir");

    // A cached title with one guide row and one 100 byte still. `viewed` is
    // the still's last view; `size` is what the row records.
    let add = |name: &'static str, viewed: i64, size: i64| {
        let cat = Arc::clone(&cat);
        let data_dir = data_dir.clone();
        let db = db.db().clone();
        async move {
            let mut title = moss_catalog::TitleMetadata {
                kind: moss_catalog::TITLE_SERIES.to_string(),
                provider: "tmdb".to_string(),
                provider_id: name.to_string(),
                title: name.to_string(),
                detailed: true,
                fetched_at: Timestamp(1),
                ..moss_catalog::TitleMetadata::default()
            };
            cat.upsert_title_metadata(&mut title).await.expect("title");
            let mut guide = moss_catalog::TitleMetadata {
                kind: moss_catalog::TITLE_EPISODE.to_string(),
                provider: "tmdb:guide".to_string(),
                provider_id: format!("{name}-g"),
                parent_id: title.id.clone(),
                title: name.to_string(),
                fetched_at: Timestamp(1),
                ..moss_catalog::TitleMetadata::default()
            };
            cat.upsert_title_metadata(&mut guide).await.expect("guide");
            let rel = format!("images/{name}.jpg");
            std::fs::write(data_dir.join(&rel), [0u8; 100]).expect("still file");
            db.query(
                "INSERT INTO images (id, owner_kind, owner_id, kind, file_path, created_at, \
                 last_viewed_at, size_bytes) VALUES (?, 'metadata', ?, 'thumb', ?, 1, ?, ?)",
            )
            .bind(format!("img-{name}"))
            .bind(guide.id.clone())
            .bind(rel)
            .bind(viewed)
            .bind(size)
            .execute(&db)
            .await
            .expect("image");
            title
        }
    };
    let old = add("old", 10, 100).await;
    let recent = add("recent", 30, 100).await;
    let middle = add("middle", 20, 100).await;
    // A title a library holds is never deleted, whatever it costs.
    let held = add("held", 1, 100).await;
    let mut library = moss_catalog::Library {
        name: "Shows".into(),
        kind: moss_catalog::KIND_SHOWS.into(),
        root_path: "/media/shows".into(),
        ..moss_catalog::Library::default()
    };
    cat.create_library(&mut library).await.expect("library");
    let mut ser = moss_catalog::Series {
        library_id: library.id.clone(),
        title: "Held".into(),
        sort_title: "held".into(),
        ..moss_catalog::Series::default()
    };
    cat.create_series(&mut ser).await.expect("series");
    cat.link_metadata(moss_catalog::OWNER_SERIES, &ser.id, &held.id, &[])
        .await
        .expect("link");

    // 300 bytes of cache (the held title does not count); no cap does nothing.
    assert_eq!(service.sweep_cache_size(0).await.expect("sweep"), 0);
    // A cap of 200 drops only the least recently used one.
    assert_eq!(service.sweep_cache_size(200).await.expect("sweep"), 1);
    assert!(cat.get_title_metadata(&old.id).await.is_err());
    cat.get_title_metadata(&middle.id).await.expect("middle");
    cat.get_title_metadata(&recent.id).await.expect("recent");
    cat.get_title_metadata(&held.id).await.expect("held");
    assert!(!data_dir.join("images/old.jpg").exists());
    assert!(data_dir.join("images/recent.jpg").exists());
    // The size the row did not record is read from the file now.
    let size: i64 = db
        .db()
        .query("SELECT size_bytes AS n FROM images WHERE id = 'img-recent'")
        .fetch_one(db.db())
        .await
        .expect("row")
        .get("n")
        .expect("size");
    assert_eq!(size, 100);
    // A cap of 1 byte drops the rest of the cache, not the held title.
    assert_eq!(service.sweep_cache_size(1).await.expect("sweep"), 2);
    cat.get_title_metadata(&held.id).await.expect("held");
    assert!(data_dir.join("images/held.jpg").exists());
}

/// Records the moves a refresh reports.
#[derive(Default)]
struct MoveSpy(std::sync::Mutex<Vec<Vec<moss_catalog::EpisodeMove>>>);

#[async_trait::async_trait]
impl moss_catalog::RegroupHook for MoveSpy {
    async fn regrouped(
        &self,
        _tx: &mut moss_platform::db::Tx,
        _series_id: &str,
        moves: &[moss_catalog::EpisodeMove],
    ) -> std::result::Result<(), moss_platform::db::Error> {
        self.0.lock().unwrap().push(moves.to_vec());
        Ok(())
    }
}

#[tokio::test]
async fn switching_the_episode_order_moves_the_rows_and_keeps_them() {
    use moss_platform::db::dbtest;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let library = moss_catalog::testing::show_library(&cat).await;
    let series = moss_catalog::testing::series(&cat, &library, "Folded", 2023).await;
    // TMDB folds six episodes into season 1; TVDB airs them as 3 + 3. The
    // library holds season 1 only, E4 with a file.
    let s1 = moss_catalog::testing::season(&cat, &series, 1).await;
    let mut ids = Vec::new();
    for n in 1..=6 {
        ids.push(moss_catalog::testing::episode(&cat, &s1, n, "").await.id);
    }
    let e4 = moss_catalog::testing::episode_file(
        &cat,
        &library,
        &moss_catalog::Episode {
            id: ids[3].clone(),
            ..moss_catalog::Episode::default()
        },
        "Folded/Season 01/Folded - S01E04.mkv",
    )
    .await;
    let info = SeriesInfo {
        provider: "tmdb".into(),
        external_id: "5".into(),
        title: "Folded".into(),
        year: 2023,
        other_ids: [("tvdb".to_string(), "99".to_string())].into(),
        seasons: vec![SeasonInfo {
            number: 1,
            ..SeasonInfo::default()
        }],
        ..SeriesInfo::default()
    };
    let listing = SeasonInfo {
        number: 1,
        episodes: (1..=6)
            .map(|n| EpisodeInfo {
                season_number: 1,
                number: n,
                title: format!("tmdb S1E{n}"),
                ..EpisodeInfo::default()
            })
            .collect(),
        ..SeasonInfo::default()
    };
    let p = Arc::new(tmdb_series_provider(info, vec![(1, listing)]));
    let guide = Arc::new(crate::testing::ScriptedGuide::new(
        "tvdb",
        vec![guide_season(1, "tvdb", 3), guide_season(2, "tvdb", 3)],
    ));
    let spy = Arc::new(MoveSpy::default());
    let data_dir = tempfile::tempdir().expect("data dir").keep();
    let service = Service::new(
        Arc::clone(&cat) as Arc<dyn MetadataStore>,
        vec![p as Arc<dyn Provider>],
        super::ServiceConfig {
            data_dir: data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service")
    .with_guide_provider(Arc::clone(&guide) as Arc<dyn super::GuideProvider>)
    .with_regroup_hook(Arc::clone(&spy) as Arc<dyn moss_catalog::RegroupHook>);

    // (season, number, title) of each row, by id.
    let rows = || {
        let db = db.db().clone();
        let ids = ids.clone();
        async move {
            let mut out = Vec::new();
            for id in &ids {
                let r = db
                    .query(
                        "SELECT se.number AS season, e.number, e.title FROM episodes e \
                         JOIN seasons se ON se.id = e.season_id WHERE e.id = ?",
                    )
                    .bind(id.as_str())
                    .fetch_one(&db)
                    .await
                    .expect("row kept");
                out.push((
                    r.get::<i64>("season").unwrap(),
                    r.get::<i64>("number").unwrap(),
                    r.get::<String>("title").unwrap(),
                ));
            }
            out
        }
    };
    let set_order = |order: &'static str| {
        let db = db.db().clone();
        let id = series.id.clone();
        async move {
            db.query("UPDATE series SET episode_order = ? WHERE id = ?")
                .bind(order)
                .bind(id.as_str())
                .execute(&db)
                .await
                .unwrap();
        }
    };
    let owner = || {
        let db = db.db().clone();
        let id = e4.id.clone();
        async move {
            db.query("SELECT owner_id FROM video_files WHERE id = ?")
                .bind(id.as_str())
                .fetch_one(&db)
                .await
                .unwrap()
                .get::<String>("owner_id")
                .unwrap()
        }
    };

    // Seasons order: the aired seasons, with TMDB's episode details.
    refresh_series(&service, &series.id).await.expect("refresh");
    let got = rows().await;
    assert_eq!((got[3].0, got[3].1), (2, 1), "{got:?}");
    assert_eq!(got[3].2, "tmdb S1E4");
    assert_eq!((got[2].0, got[2].1), (1, 3));
    assert_eq!(owner().await, ids[3]);
    assert!(spy
        .0
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .iter()
        .any(|m| m.id == ids[3] && m.from == (1, 4) && m.to == (2, 1)));

    // Absolute order: every episode in season 1 again.
    set_order("absolute").await;
    refresh_series(&service, &series.id).await.expect("refresh");
    let got = rows().await;
    for (i, r) in got.iter().enumerate() {
        assert_eq!((r.0, r.1), (1, i as i64 + 1), "{got:?}");
    }
    assert_eq!(got[3].2, "tmdb S1E4");
    assert_eq!(owner().await, ids[3]);
    let seasons = cat.list_seasons(&series.id).await.unwrap();
    assert_eq!(
        seasons.iter().map(|s| s.number).collect::<Vec<_>>(),
        vec![1],
        "season 2 goes"
    );

    // And back.
    set_order("seasons").await;
    refresh_series(&service, &series.id).await.expect("refresh");
    let got = rows().await;
    assert_eq!((got[3].0, got[3].1), (2, 1), "{got:?}");
    assert_eq!(owner().await, ids[3]);
    assert_eq!(
        spy.0.lock().unwrap().len(),
        3,
        "each switch reports its moves"
    );
}

fn photo_service(cat: &Arc<moss_catalog::Store>, data_dir: &std::path::Path) -> Service {
    Service::new(
        Arc::clone(cat) as Arc<dyn MetadataStore>,
        Vec::new(),
        super::ServiceConfig {
            data_dir: data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service")
}

fn person_credit(id: &str, url: &str, character: &str) -> moss_catalog::Credit {
    moss_catalog::Credit {
        provider: "tmdb".into(),
        provider_id: id.into(),
        credit_id: format!("{id}-{character}"),
        name: format!("Person {id}"),
        profile_url: url.into(),
        kind: "cast".into(),
        character: character.into(),
        ..moss_catalog::Credit::default()
    }
}

async fn profile_of(cat: &moss_catalog::Store, person_id: &str) -> Option<moss_catalog::Image> {
    cat.list_images(moss_catalog::OWNER_PERSON, person_id)
        .await
        .expect("images")
        .into_iter()
        .find(|i| i.kind == moss_catalog::IMAGE_PROFILE)
}

/// Home shows a title's poster, so it must not wait for the cast photos or
/// the seasons of the title.
#[tokio::test]
async fn a_title_gets_its_art_before_its_cast_and_seasons() {
    use moss_platform::db::dbtest;
    let server = crate::testing::MediaServer::start().await;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let shows = moss_catalog::testing::show_library(&cat).await;
    let series = moss_catalog::testing::series(&cat, &shows, "Lacking", 2020).await;
    moss_catalog::testing::season(&cat, &series, 1).await;
    let films = moss_catalog::testing::library(&cat).await;
    let movie = moss_catalog::testing::movie(&cat, &films, "Dune", 2021).await;

    let image = |path: &str| {
        vec![ImageRef {
            url: format!("{}/{path}", server.url),
            ..ImageRef::default()
        }]
    };
    let cast = |id: &str| {
        Some(vec![person_credit(
            id,
            &format!("{}/png?cast{id}", server.url),
            "Lead",
        )])
    };
    let mut p = tmdb_series_provider(
        SeriesInfo {
            provider: "tmdb".into(),
            external_id: "77".into(),
            title: "Lacking".into(),
            year: 2020,
            posters: image("poster?show"),
            credits: cast("1"),
            seasons: vec![SeasonInfo {
                number: 1,
                ..SeasonInfo::default()
            }],
            ..SeriesInfo::default()
        },
        vec![(
            1,
            SeasonInfo {
                number: 1,
                posters: image("poster?season"),
                ..SeasonInfo::default()
            },
        )],
    );
    let dune = tmdb_provider(vec![MovieInfo {
        external_id: "1".into(),
        title: "Dune".into(),
        year: 2021,
        posters: image("poster?film"),
        credits: cast("2"),
        ..MovieInfo::default()
    }]);
    (p.search, p.infos) = (dune.search, dune.infos);
    let data_dir = tempfile::tempdir().expect("data dir").keep();
    let service = Service::new(
        Arc::clone(&cat) as Arc<dyn MetadataStore>,
        vec![provider(p)],
        super::ServiceConfig {
            data_dir: data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(fixed_now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service");

    refresh_series(&service, &series.id).await.expect("series");
    refresh(&service, &movie.id).await.expect("film");
    assert_eq!(
        server.asked(),
        [
            "/poster?show",
            "/png?cast1",
            "/poster?season",
            "/poster?film",
            "/png?cast2"
        ]
    );
}

#[tokio::test]
async fn credits_store_each_photo_once_and_drop_a_cleared_one() {
    use moss_platform::db::dbtest;
    let server = crate::testing::MediaServer::start().await;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let dir = tempfile::tempdir().expect("data dir");
    let service = photo_service(&cat, dir.path());
    let photo = format!("{}/png?a", server.url);
    // One person credited twice, one without a photo.
    let credits = vec![
        person_credit("1", &photo, "First"),
        person_credit("1", &photo, "Second"),
        person_credit("2", "", "Other"),
    ];
    service
        .store_credits(moss_catalog::OWNER_MOVIE, "m1", "tmdb", &credits, &token())
        .await
        .expect("store");
    assert_eq!(server.hits(), 1, "a person credited twice is fetched once");
    let stored = cat
        .list_credits(moss_catalog::OWNER_MOVIE, "m1", "cast", 10)
        .await
        .expect("credits");
    let first = stored
        .iter()
        .find(|c| c.credit.provider_id == "1")
        .expect("person 1");
    let second = stored
        .iter()
        .find(|c| c.credit.provider_id == "2")
        .expect("person 2");
    assert!(first.has_photo);
    assert!(!second.has_photo);
    assert_eq!(first.credit.profile_url, photo);
    let image = profile_of(&cat, &first.person_id).await.expect("photo row");
    assert_eq!(image.source_url, photo);
    assert_eq!(
        image.file_path,
        format!("images/{}/profile.png", first.person_id)
    );
    let file = dir.path().join(&image.file_path);
    assert_eq!(std::fs::read(&file).expect("photo file"), b"PNG");
    assert_eq!(image.size_bytes, Some(3));

    // The same source on another title is not fetched again.
    service
        .store_credits(moss_catalog::OWNER_MOVIE, "m2", "tmdb", &credits, &token())
        .await
        .expect("again");
    assert_eq!(server.hits(), 1, "an unchanged photo is not fetched again");

    // A changed source is fetched; a cleared one loses row and file.
    let changed = format!("{}/poster", server.url);
    service
        .store_credits(
            moss_catalog::OWNER_MOVIE,
            "m1",
            "tmdb",
            &[person_credit("1", &changed, "First")],
            &token(),
        )
        .await
        .expect("changed");
    assert_eq!(server.hits(), 2);
    let image = profile_of(&cat, &first.person_id).await.expect("photo row");
    assert_eq!(
        image.file_path,
        format!("images/{}/profile.jpg", first.person_id)
    );
    assert!(
        !file.exists(),
        "the old file with another extension is gone"
    );
    let file = dir.path().join(&image.file_path);
    service
        .store_credits(
            moss_catalog::OWNER_MOVIE,
            "m1",
            "tmdb",
            &[person_credit("1", "", "First")],
            &token(),
        )
        .await
        .expect("cleared");
    assert!(profile_of(&cat, &first.person_id).await.is_none());
    assert!(!file.exists(), "the cleared photo's file is gone");
    let stored = cat
        .list_credits(moss_catalog::OWNER_MOVIE, "m1", "cast", 10)
        .await
        .expect("credits");
    assert!(!stored[0].has_photo);
}

#[tokio::test]
async fn credit_photos_stop_on_cancel_and_survive_a_failed_download() {
    use moss_platform::db::dbtest;
    let server = crate::testing::MediaServer::start().await;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let dir = tempfile::tempdir().expect("data dir");
    let service = photo_service(&cat, dir.path());

    let cancel = token();
    cancel.cancel();
    let error = service
        .store_credits(
            moss_catalog::OWNER_MOVIE,
            "m1",
            "tmdb",
            &[person_credit("1", &format!("{}/png", server.url), "A")],
            &cancel,
        )
        .await
        .expect_err("cancelled");
    assert!(error.is_canceled(), "{error}");
    assert_eq!(server.hits(), 0);
    let stored = cat
        .list_credits(moss_catalog::OWNER_MOVIE, "m1", "cast", 10)
        .await
        .expect("credits");
    assert_eq!(stored.len(), 1, "the credits are stored before the photos");

    // A failed download is logged; the credits and the next person go on.
    service
        .store_credits(
            moss_catalog::OWNER_MOVIE,
            "m1",
            "tmdb",
            &[
                person_credit("1", &format!("{}/missing", server.url), "A"),
                person_credit("2", &format!("{}/png", server.url), "B"),
            ],
            &token(),
        )
        .await
        .expect("a failed download does not fail the refresh");
    let stored = cat
        .list_credits(moss_catalog::OWNER_MOVIE, "m1", "cast", 10)
        .await
        .expect("credits");
    let photos: Vec<(String, bool)> = stored
        .iter()
        .map(|c| (c.credit.provider_id.clone(), c.has_photo))
        .collect();
    assert_eq!(
        photos,
        vec![("1".to_string(), false), ("2".to_string(), true)]
    );
}

#[tokio::test]
async fn series_refresh_stores_series_and_episode_credit_photos() {
    use moss_platform::db::dbtest;
    let server = crate::testing::MediaServer::start().await;
    let db = dbtest::open_test_db().await;
    let cat = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let library = moss_catalog::testing::show_library(&cat).await;
    let series = moss_catalog::testing::series(&cat, &library, "Rows", 2020).await;
    let s1 = moss_catalog::testing::season(&cat, &series, 1).await;
    let owned = moss_catalog::testing::episode(&cat, &s1, 1, "file one").await;
    moss_catalog::testing::episode_file(&cat, &library, &owned, "one.mkv").await;

    let mut p = rows_provider(&server.url, &[(1, &[1])]);
    let lead = person_credit("lead", &format!("{}/png?lead", server.url), "Lead");
    for info in p.series.values_mut() {
        info.credits = Some(vec![lead.clone()]);
    }
    let mut director = person_credit("dir", &format!("{}/png?dir", server.url), "");
    director.kind = "crew".into();
    director.job = "Director".into();
    p.episode_credits = Some(std::collections::BTreeMap::from([((1, 1), vec![director])]));
    let (service, _) = rows_service(&cat, p, true);
    refresh_series(&service, &series.id).await.expect("refresh");

    let cast = cat
        .list_credits(moss_catalog::OWNER_SERIES, &series.id, "cast", 10)
        .await
        .expect("series credits");
    assert!(cast[0].has_photo, "the series credit has its photo");
    let crew = cat
        .list_credits(moss_catalog::OWNER_EPISODE, &owned.id, "crew", 10)
        .await
        .expect("episode credits");
    assert!(crew[0].has_photo, "the episode credit has its photo");
}
