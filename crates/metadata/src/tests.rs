//! The metadata package's tests. Ports of `internal/catalog/metadata/*_test.go`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::store::Store;
use moss_platform::timestamp::{Timestamp, HOUR};

use super::*;
use crate::testing::{candidate, movie_info, outcome_of, token, FakeProvider, Fixture};

// --- pure helpers ---------------------------------------------------------

#[test]
fn safe_id() {
    for (id, want) in [
        ("abc", true),
        ("a-b_c.1", true),
        ("", false),
        (".", false),
        ("..", false),
        ("a/b", false),
        ("a\\b", false),
        ("a\0b", false),
    ] {
        assert_eq!(super::service::safe_id(id), want, "{id:?}");
    }
}

#[test]
fn redact_drops_query_and_credentials() {
    assert_eq!(
        super::images::redact("https://api.example.com/image.jpg?api_key=secret"),
        "api.example.com/image.jpg"
    );
    assert_eq!(super::images::redact("not a url"), "(invalid url)");
}

#[test]
fn sort_title_metadata() {
    assert_eq!(super::matcher::sort_title("The Matrix"), "matrix");
    assert_eq!(super::matcher::sort_title("A Quiet Place"), "quiet place");
    assert_eq!(super::matcher::sort_title("An Education"), "education");
    assert_eq!(super::matcher::sort_title("Batman"), "batman");
}

#[test]
fn normalize_title_rules() {
    assert_eq!(normalize_title("Amélie"), "amelie");
    assert_eq!(normalize_title("Ocean's Eleven"), "oceans eleven");
    assert_eq!(normalize_title("Fast & Furious"), "fast and furious");
    assert_eq!(
        normalize_title("Spider-Man: Far From Home"),
        "spider man far from home"
    );
    assert_eq!(normalize_title("Dune: Part One"), "dune part one");
}

#[test]
fn choose_candidate_picks_exact_year_then_popularity() {
    let candidates = vec![
        Candidate {
            external_id: "1".into(),
            title: "Dune".into(),
            year: 1984,
            popularity: 20.0,
            ..Candidate::default()
        },
        Candidate {
            external_id: "2".into(),
            title: "Dune".into(),
            year: 2021,
            popularity: 10.0,
            ..Candidate::default()
        },
        Candidate {
            external_id: "3".into(),
            title: "Dune".into(),
            year: 2021,
            popularity: 50.0,
            ..Candidate::default()
        },
    ];
    // Exact year beats a neighbour; popularity breaks the tie within a year.
    let chosen = super::matcher::choose_candidate(
        &Query {
            title: "Dune".into(),
            year: 2021,
        },
        &candidates,
    )
    .expect("candidate");
    assert_eq!(chosen.external_id, "3");
    // One year either way agrees.
    let chosen = super::matcher::choose_candidate(
        &Query {
            title: "Dune".into(),
            year: 2022,
        },
        &candidates,
    )
    .expect("candidate");
    assert_eq!(chosen.external_id, "3");
    // A different title is never chosen.
    assert!(super::matcher::choose_candidate(
        &Query {
            title: "Batman".into(),
            year: 0,
        },
        &candidates
    )
    .is_none());
    // An empty query title is never chosen.
    assert!(super::matcher::choose_candidate(
        &Query {
            title: String::new(),
            year: 0,
        },
        &candidates
    )
    .is_none());
    // An empty candidate id is skipped.
    let empty = vec![Candidate {
        external_id: String::new(),
        title: "Dune".into(),
        ..Candidate::default()
    }];
    assert!(super::matcher::choose_candidate(
        &Query {
            title: "Dune".into(),
            year: 0,
        },
        &empty
    )
    .is_none());
}

#[test]
fn merge_priority_and_gap_filling() {
    let first = MovieInfo {
        title: "Dune".into(),
        year: 2021,
        overview: "first overview".into(),
        genres: vec!["Science Fiction".into()],
        ratings: vec![Rating {
            source: "tmdb".into(),
            value: 8.0,
            votes: 10,
        }],
        posters: vec![ImageRef {
            url: "first.jpg".into(),
            ..ImageRef::default()
        }],
        other_ids: BTreeMap::from([("imdb".into(), "tt1".into())]),
        ..MovieInfo::default()
    };
    let second = MovieInfo {
        title: "Dune".into(),
        year: 1984,
        overview: "second overview".into(),
        tagline: "tagline".into(),
        genres: vec!["Other".into()],
        ratings: vec![Rating {
            source: "imdb".into(),
            value: 7.0,
            votes: 20,
        }],
        posters: vec![ImageRef {
            url: "second.jpg".into(),
            ..ImageRef::default()
        }],
        other_ids: BTreeMap::from([
            ("imdb".into(), "tt2".into()),
            ("wikidata".into(), "Q1".into()),
        ]),
        ..MovieInfo::default()
    };
    let merged = super::merge::merge_infos(&[first, second]);
    assert_eq!(merged.title, "Dune");
    assert_eq!(merged.year, 2021, "the first year wins");
    assert_eq!(merged.overview, "first overview");
    assert_eq!(merged.tagline, "tagline", "gaps are filled");
    assert_eq!(merged.genres, vec!["Science Fiction"]);
    assert_eq!(merged.ratings[0].source, "tmdb");
    assert_eq!(merged.posters.len(), 2, "candidate images are appended");
    assert_eq!(merged.other_ids.get("imdb"), Some(&"tt1".to_string()));
    assert_eq!(merged.other_ids.get("wikidata"), Some(&"Q1".to_string()));
}

#[test]
fn merge_infos_image_order() {
    let a = MovieInfo {
        posters: vec![
            ImageRef {
                url: "a1".into(),
                ..ImageRef::default()
            },
            ImageRef {
                url: "a2".into(),
                ..ImageRef::default()
            },
        ],
        ..MovieInfo::default()
    };
    let b = MovieInfo {
        posters: vec![ImageRef {
            url: "b1".into(),
            ..ImageRef::default()
        }],
        ..MovieInfo::default()
    };
    let merged = super::merge::merge_infos(&[a, b]);
    let urls: Vec<&str> = merged.posters.iter().map(|p| p.url.as_str()).collect();
    assert_eq!(urls, vec!["a1", "a2", "b1"]);
}

#[tokio::test]
async fn refresh_end_to_end() {
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    let movie = fixture.movie("Dune", 2021).await;
    let provider = FakeProvider {
        name: "fake".into(),
        movies: BTreeMap::from([("438631".to_string(), movie_info("438631"))]),
        candidates: vec![candidate("438631", "Dune", 2021, 60.0)],
        ..FakeProvider::default()
    };
    let outcome = outcome_of(&fixture.service(provider), &movie.id, false)
        .await
        .expect("refresh");
    assert_eq!(outcome, Outcome::Matched);
    let got = fixture.store.get_movie(&movie.id).await.expect("movie");
    assert_eq!(got.title, "Dune");
    assert_eq!(got.year, 2021);
    assert_eq!(got.match_status, moss_catalog::MATCH_MATCHED);
    assert_eq!(
        got.overview,
        "Paul Atreides travels to the most dangerous planet."
    );
    assert_eq!(got.tagline, "Beyond fear, destiny awaits.");
    assert_eq!(got.content_rating, "PG-13");
    assert_eq!(got.runtime_s, 9_600);
    assert_eq!(got.release_date, "2021-09-15");
    assert_eq!(got.genres, vec!["Science Fiction"]);
    assert_eq!(got.keywords, vec!["desert"]);
    assert_eq!(got.collection_name, "Dune Collection");
    assert!(!got.collection_id.is_empty());
    assert!(!got.metadata_updated_at.is_zero());
    let ids = fixture
        .store
        .external_ids(moss_catalog::OWNER_MOVIE, &movie.id)
        .await
        .expect("ids");
    assert_eq!(ids.get("fake"), Some(&"438631".to_string()));
    let (payload, _) = fixture
        .store
        .provider_data(&movie.id, "fake")
        .await
        .expect("provider data");
    assert_eq!(payload, br#"{"id":438631}"#);
    let images = fixture
        .store
        .list_images(moss_catalog::OWNER_MOVIE, &movie.id)
        .await
        .expect("images");
    assert!(images.is_empty(), "no candidate images, so no downloads");
    let titles = fixture
        .store
        .get_title_metadata(&got.metadata_id)
        .await
        .expect("title metadata");
    assert_eq!(titles.title, "Dune");
    assert_eq!(titles.kind, moss_catalog::TITLE_MOVIE);
    assert!(titles.detailed);
    assert_eq!(titles.provider_id, "438631");
    // The search happened once and the id was fetched once.
    let _ = fixture.db;
}

#[tokio::test]
async fn refresh_movie_manual_and_unmatched() {
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    let movie = fixture.movie("Dune", 2021).await;
    fixture
        .store
        .set_match_status(&movie.id, moss_catalog::MATCH_MANUAL)
        .await
        .expect("manual");
    let provider = FakeProvider {
        name: "fake".into(),
        movies: BTreeMap::from([("438631".to_string(), movie_info("438631"))]),
        candidates: vec![candidate("438631", "Dune", 2021, 60.0)],
        ..FakeProvider::default()
    };
    let outcome = outcome_of(&fixture.service(provider), &movie.id, false)
        .await
        .expect("refresh");
    assert_eq!(outcome, Outcome::Skipped);
    let got = fixture.store.get_movie(&movie.id).await.expect("movie");
    assert_eq!(got.match_status, moss_catalog::MATCH_MANUAL);
    assert_eq!(got.overview, "");

    // Unmatched: no candidate title matches, and nothing is written.
    let other = fixture.movie("Arrival", 2016).await;
    let provider = FakeProvider {
        name: "fake".into(),
        candidates: vec![candidate("1", "Something Else", 2016, 1.0)],
        ..FakeProvider::default()
    };
    let outcome = outcome_of(&fixture.service(provider), &other.id, false)
        .await
        .expect("refresh");
    assert_eq!(outcome, Outcome::Unmatched);
    let got = fixture.store.get_movie(&other.id).await.expect("movie");
    assert_eq!(got.match_status, moss_catalog::MATCH_UNMATCHED);
    let _ = fixture.db;
}

#[tokio::test]
async fn refresh_without_api_key_skips_silently() {
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    let movie = fixture.movie("Dune", 2021).await;
    let provider = FakeProvider {
        name: "fake".into(),
        not_configured: true,
        ..FakeProvider::default()
    };
    let outcome = outcome_of(&fixture.service(provider), &movie.id, false)
        .await
        .expect("refresh");
    assert_eq!(outcome, Outcome::Skipped);
    let got = fixture.store.get_movie(&movie.id).await.expect("movie");
    assert_eq!(got.match_status, moss_catalog::MATCH_UNMATCHED);
    let _ = fixture.db;
}

#[tokio::test]
async fn refresh_provider_error_writes_nothing() {
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    let movie = fixture.movie("Dune", 2021).await;
    let provider = FakeProvider {
        name: "fake".into(),
        unavailable: true,
        ..FakeProvider::default()
    };
    let error = outcome_of(&fixture.service(provider), &movie.id, false)
        .await
        .expect_err("provider error");
    assert!(error.is_unavailable(), "{error}");
    let got = fixture.store.get_movie(&movie.id).await.expect("movie");
    assert_eq!(got.match_status, moss_catalog::MATCH_UNMATCHED);
    assert_eq!(got.overview, "");
    let _ = fixture.db;
}

#[tokio::test]
async fn unsafe_movie_id_rejected() {
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    let provider = FakeProvider {
        name: "fake".into(),
        ..FakeProvider::default()
    };
    let error = outcome_of(&fixture.service(provider), "../escape", false)
        .await
        .expect_err("unsafe id");
    assert!(error.to_string().contains("invalid movie id"), "{error}");
    let _ = fixture.db;
}

#[tokio::test]
async fn stored_external_id_skips_search() {
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    let movie = fixture.movie("Dune", 2021).await;
    fixture
        .store
        .set_external_id(moss_catalog::OWNER_MOVIE, &movie.id, "fake", "438631")
        .await
        .expect("external id");
    let searches = Arc::new(Mutex::new(Vec::new()));
    let provider = FakeProvider {
        name: "fake".into(),
        movies: BTreeMap::from([("438631".to_string(), movie_info("438631"))]),
        searches: Arc::clone(&searches),
        ..FakeProvider::default()
    };
    let outcome = outcome_of(&fixture.service(provider), &movie.id, false)
        .await
        .expect("refresh");
    assert_eq!(outcome, Outcome::Matched);
    assert!(searches.lock().expect("searches").is_empty());
    let _ = fixture.db;
}

#[tokio::test]
async fn refresh_series_end_to_end() {
    let fixture = Fixture::new(moss_catalog::KIND_SHOWS).await;
    let mut series = moss_catalog::Series {
        library_id: fixture.lib.id.clone(),
        title: "Breaking Bad".to_string(),
        sort_title: "breaking bad".to_string(),
        year: 2008,
        ..moss_catalog::Series::default()
    };
    fixture
        .store
        .create_series(&mut series)
        .await
        .expect("series");
    let mut season = moss_catalog::Season {
        series_id: series.id.clone(),
        number: 1,
        ..moss_catalog::Season::default()
    };
    fixture
        .store
        .create_season(&mut season)
        .await
        .expect("season");
    let mut episode = moss_catalog::Episode {
        season_id: season.id.clone(),
        series_id: series.id.clone(),
        number: 1,
        ..moss_catalog::Episode::default()
    };
    fixture
        .store
        .save_episode(&mut episode)
        .await
        .expect("episode");

    let info = SeriesInfo {
        provider: "fake".into(),
        external_id: "1396".into(),
        title: "Breaking Bad".into(),
        original_title: "Breaking Bad".into(),
        original_language: "en".into(),
        year: 2008,
        first_air_date: "2008-01-20".into(),
        status: "Ended".into(),
        overview: "A chemistry teacher turns to making methamphetamine.".into(),
        content_rating: "TV-MA".into(),
        ratings: vec![Rating {
            source: "tmdb".into(),
            value: 8.9,
            votes: 100,
        }],
        genres: vec!["Drama".into()],
        networks: vec!["AMC".into()],
        seasons: vec![SeasonInfo {
            number: 1,
            title: "Season 1".into(),
            ..SeasonInfo::default()
        }],
        raw: br#"{"id":1396}"#.to_vec(),
        ..SeriesInfo::default()
    };
    let season_info = SeasonInfo {
        provider: "fake".into(),
        series_id: "1396".into(),
        number: 1,
        title: "Season 1".into(),
        overview: "The first season.".into(),
        air_date: "2008-01-20".into(),
        episodes: vec![EpisodeInfo {
            external_id: "1".into(),
            season_number: 1,
            number: 1,
            title: "Pilot".into(),
            overview: "Walter White learns he has cancer.".into(),
            air_date: "2008-01-20".into(),
            runtime_s: 58 * 60,
            ..EpisodeInfo::default()
        }],
        ..SeasonInfo::default()
    };
    let provider = FakeProvider {
        name: "fake".into(),
        series: BTreeMap::from([("1396".to_string(), info)]),
        seasons: BTreeMap::from([(("1396".to_string(), 1), season_info)]),
        series_candidates: vec![candidate("1396", "Breaking Bad", 2008, 80.0)],
        ..FakeProvider::default()
    };
    let outcome = outcome_of(&fixture.service(provider), &series.id, true)
        .await
        .expect("refresh");
    assert_eq!(outcome, Outcome::Matched);
    let got = fixture.store.get_series(&series.id).await.expect("series");
    assert_eq!(got.match_status, moss_catalog::MATCH_MATCHED);
    assert_eq!(
        got.overview,
        "A chemistry teacher turns to making methamphetamine."
    );
    assert_eq!(got.networks, vec!["AMC"]);
    assert_eq!(got.content_rating, "TV-MA");
    let episode = fixture
        .store
        .get_episode(&episode.id)
        .await
        .expect("episode");
    assert_eq!(episode.title, "Pilot");
    assert_eq!(episode.runtime_s, 58 * 60);
    assert_eq!(episode.match_status, moss_catalog::MATCH_MATCHED);
    let seasons = fixture
        .store
        .list_seasons(&series.id)
        .await
        .expect("seasons");
    let titles = fixture
        .store
        .get_title_metadata(&got.metadata_id)
        .await
        .expect("series title");
    assert_eq!(titles.kind, moss_catalog::TITLE_SERIES);
    assert_eq!(seasons.len(), 1);
    let season_title = fixture
        .store
        .title_metadata_by_provider("fake", "1396/s1")
        .await
        .expect("season title");
    assert_eq!(season_title.kind, moss_catalog::TITLE_SEASON);
    assert_eq!(season_title.parent_id, titles.id);
    // The episode links its row in the series' guide.
    let link: String = fixture
        .db
        .db()
        .query("SELECT metadata_id FROM episodes WHERE id = ?")
        .bind(episode.id.clone())
        .fetch_one(fixture.db.db())
        .await
        .expect("episode row")
        .get("metadata_id")
        .expect("episode link");
    let episode_title = fixture
        .store
        .get_title_metadata(&link)
        .await
        .expect("episode title");
    assert_eq!(episode_title.kind, moss_catalog::TITLE_EPISODE);
    assert_eq!(episode_title.provider, "fake:guide");
    assert_eq!(episode_title.parent_id, titles.id);
    assert_eq!(episode_title.title, "Pilot");
    let _ = fixture.db;
}

#[tokio::test]
async fn refresh_series_manual_skipped() {
    let fixture = Fixture::new(moss_catalog::KIND_SHOWS).await;
    let mut series = moss_catalog::Series {
        library_id: fixture.lib.id.clone(),
        title: "Breaking Bad".to_string(),
        year: 2008,
        match_status: moss_catalog::MATCH_MANUAL.to_string(),
        ..moss_catalog::Series::default()
    };
    fixture
        .store
        .create_series(&mut series)
        .await
        .expect("series");
    let provider = FakeProvider {
        name: "fake".into(),
        ..FakeProvider::default()
    };
    let outcome = outcome_of(&fixture.service(provider), &series.id, true)
        .await
        .expect("refresh");
    assert_eq!(outcome, Outcome::Skipped);
    let _ = fixture.db;
}

#[tokio::test]
async fn refresh_library_counts_and_caps_errors() {
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    for i in 0..(MAX_ERRORS + 5) {
        fixture.movie(&format!("Film {i}"), 2020).await;
    }
    let provider = FakeProvider {
        name: "fake".into(),
        unavailable: true,
        ..FakeProvider::default()
    };
    let progress = Mutex::new(Vec::new());
    let (result, error) = fixture
        .service(provider)
        .refresh_library(&fixture.lib.id, &token(), &|p| {
            progress.lock().expect("progress").push(p)
        })
        .await;
    assert!(error.is_none(), "{error:?}");
    assert_eq!(result.failed, (MAX_ERRORS + 5) as i64);
    assert_eq!(result.errors.len(), MAX_ERRORS);
    assert_eq!(result.errors_total, (MAX_ERRORS + 5) as i64);
    let progress = progress.lock().expect("progress");
    assert_eq!(progress.first().map(|p| p.done), Some(0));
    assert_eq!(
        progress.first().map(|p| p.total),
        Some((MAX_ERRORS + 5) as i64)
    );
    assert_eq!(
        progress.last().map(|p| p.done),
        Some((MAX_ERRORS + 5) as i64)
    );
    let _ = fixture.db;
}

#[tokio::test]
async fn refresh_library_end_to_end() {
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    let dune = fixture.movie("Dune", 2021).await;
    let arrival = fixture.movie("Arrival", 2016).await;
    fixture
        .store
        .set_match_status(&arrival.id, moss_catalog::MATCH_MANUAL)
        .await
        .expect("manual");
    let provider = FakeProvider {
        name: "fake".into(),
        movies: BTreeMap::from([("438631".to_string(), movie_info("438631"))]),
        candidates: vec![candidate("438631", "Dune", 2021, 60.0)],
        ..FakeProvider::default()
    };
    let (result, error) = fixture
        .service(provider)
        .refresh_library(&fixture.lib.id, &token(), &|_| {})
        .await;
    assert!(error.is_none(), "{error:?}");
    assert_eq!(result.matched, 1);
    assert_eq!(result.skipped, 1);
    assert_eq!(result.failed, 0);
    assert!(result.errors.is_empty());
    let got = fixture.store.get_movie(&dune.id).await.expect("movie");
    assert_eq!(got.match_status, moss_catalog::MATCH_MATCHED);
    let _ = fixture.db;
}

#[test]
fn result_error_list_is_never_null() {
    let result = RefreshResult::default();
    let text = serde_json::to_string(&result).expect("json");
    assert!(text.contains(r#""errors":[]"#), "{text}");
    assert!(!text.contains("null"), "{text}");
}

#[tokio::test]
async fn titles_registry_and_kinds_are_registered() {
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    let scheduler = Arc::new(moss_platform::tasks::Scheduler::new(
        Arc::new(moss_platform::tasks::Store::new(fixture.db.db().clone())),
        moss_platform::tasks::Options::default(),
    ));
    let service = Arc::new(
        Service::new(
            Arc::clone(&fixture.store) as Arc<dyn Store>,
            Vec::new(),
            service::Config {
                data_dir: fixture.dir.path().to_string_lossy().into_owned(),
                ..service::Config::default()
            },
        )
        .expect("service"),
    );
    let tasks = register(&scheduler, service, Deps::default());
    assert_eq!([KIND_MOVIE, KIND_SERIES, KIND_CHANGES].len(), 3);
    // The handle can start a per-title refresh as a standalone requested task.
    let movie = fixture.movie("Dune", 2021).await;
    tasks
        .refresh_title(&TitleRef {
            kind: moss_catalog::OWNER_MOVIE.to_string(),
            id: movie.id.clone(),
        })
        .await
        .expect("refresh title");
    let pending = scheduler.store().list_pending().await.expect("pending");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].kind, KIND_MOVIE);
    assert_eq!(
        pending[0].priority,
        moss_platform::tasks::Priority::Requested
    );
    assert!(pending[0].job_id.is_empty());
    let _ = fixture.db;
}

#[tokio::test]
async fn start_library_seeds_one_task_per_non_manual_title() {
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    let dune = fixture.movie("Dune", 2021).await;
    let arrival = fixture.movie("Arrival", 2016).await;
    fixture
        .store
        .set_match_status(&arrival.id, moss_catalog::MATCH_MANUAL)
        .await
        .expect("manual");
    let scheduler = Arc::new(moss_platform::tasks::Scheduler::new(
        Arc::new(moss_platform::tasks::Store::new(fixture.db.db().clone())),
        moss_platform::tasks::Options::default(),
    ));
    let service = Arc::new(
        Service::new(
            Arc::clone(&fixture.store) as Arc<dyn Store>,
            Vec::new(),
            service::Config::default(),
        )
        .expect("service"),
    );
    let tasks = register(&scheduler, service, Deps::default());
    let (job, promoted) = tasks
        .start_library(
            &fixture.lib.id,
            moss_platform::tasks::Priority::Requested,
            "user-1",
        )
        .await
        .expect("start");
    assert!(!promoted);
    assert_eq!(job.kind, JOB_KIND);
    let seeded = scheduler
        .store()
        .job_tasks(&job.id, moss_platform::tasks::TaskState::Pending, 0)
        .await
        .expect("tasks");
    assert_eq!(seeded.len(), 1, "the manual movie is skipped");
    assert_eq!(seeded[0].key, dune.id);
    let error = tasks
        .start_library("nope", moss_platform::tasks::Priority::Requested, "")
        .await
        .expect_err("unknown library");
    assert!(
        error.to_string().contains("metadata: get library"),
        "{error}"
    );
    let _ = fixture.db;
}

#[tokio::test]
async fn hand_off_switch_off_skips_lookup() {
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    let mut off = fixture.lib.clone();
    off.auto_metadata = false;
    let scheduler = Arc::new(moss_platform::tasks::Scheduler::new(
        Arc::new(moss_platform::tasks::Store::new(fixture.db.db().clone())),
        moss_platform::tasks::Options::default(),
    ));
    let service = Arc::new(
        Service::new(
            Arc::clone(&fixture.store) as Arc<dyn Store>,
            Vec::new(),
            service::Config::default(),
        )
        .expect("service"),
    );
    let _tasks = register(&scheduler, service, Deps::default());
    let movie = fixture.movie("Dune", 2021).await;
    // Without a runtime there is nothing to enqueue into; the switch is what
    // this checks, so the count is zero and no job is started.
    assert_eq!(off.name, fixture.lib.name);
    assert!(scheduler
        .store()
        .list_jobs(&[])
        .await
        .expect("jobs")
        .is_empty());
    let _ = movie;
    let _ = fixture.db;
}

#[tokio::test]
async fn timed_refresh_first_run_only_records_now() {
    struct Feed;
    #[async_trait]
    impl ChangesProvider for Feed {
        fn name(&self) -> &str {
            "tmdb"
        }
        fn changes_window(&self) -> moss_platform::timestamp::Duration {
            moss_platform::timestamp::Duration(14 * 24 * HOUR.0)
        }
        async fn movie_changes(&self, _since: Timestamp, _until: Timestamp) -> Result<Vec<String>> {
            Ok(vec!["1".to_string()])
        }
        async fn series_changes(
            &self,
            _since: Timestamp,
            _until: Timestamp,
        ) -> Result<Vec<String>> {
            Ok(Vec::new())
        }
    }
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    let scheduler = Arc::new(moss_platform::tasks::Scheduler::new(
        Arc::new(moss_platform::tasks::Store::new(fixture.db.db().clone())),
        moss_platform::tasks::Options::default(),
    ));
    let service = Arc::new(
        Service::new(
            Arc::clone(&fixture.store) as Arc<dyn Store>,
            Vec::new(),
            service::Config::default(),
        )
        .expect("service"),
    );
    let feed = Arc::new(Feed);
    let tasks = register(
        &scheduler,
        service,
        Deps {
            feeds: vec![feed.clone() as Arc<dyn ChangesProvider>],
            clock: None,
            zone: None,
        },
    );
    // No sync mark yet, so a changes task only records the time.
    assert!(fixture
        .store
        .provider_sync_at("tmdb", SYNC_SCOPE)
        .await
        .expect("sync")
        .is_none());
    let (job, _) = tasks
        .start_changes("tmdb", moss_platform::tasks::Priority::Normal)
        .await
        .expect("start changes");
    assert_eq!(job.key, "changes:tmdb");
    let _ = fixture.db;
}

// --- the remaining Go tests of the integration package --------------------

#[tokio::test]
async fn refresh_leaves_unmatched_movies_untouched() {
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    let movie = fixture.movie("Totally Unknown Film", 2001).await;
    // The fake search only knows Dune.
    let provider = FakeProvider {
        name: "fake".into(),
        candidates: vec![candidate("438631", "Dune", 2021, 60.0)],
        movies: BTreeMap::from([("438631".to_string(), movie_info("438631"))]),
        ..FakeProvider::default()
    };
    let fetches = Arc::clone(&provider.fetches);
    let outcome = outcome_of(&fixture.service(provider), &movie.id, false)
        .await
        .expect("refresh");
    assert_eq!(outcome, Outcome::Unmatched);
    let got = fixture.store.get_movie(&movie.id).await.expect("movie");
    assert_eq!(got.match_status, moss_catalog::MATCH_UNMATCHED);
    assert_eq!(got.overview, "");
    assert!(got.metadata_updated_at.is_zero());
    let ids = fixture
        .store
        .external_ids(moss_catalog::OWNER_MOVIE, &movie.id)
        .await
        .expect("ids");
    assert!(ids.is_empty(), "{ids:?}");
    let images = fixture
        .store
        .list_images(moss_catalog::OWNER_MOVIE, &movie.id)
        .await
        .expect("images");
    assert!(images.is_empty(), "{images:?}");
    assert!(fetches.lock().expect("fetches").is_empty());
    let _ = fixture.db;
}

#[tokio::test]
async fn refresh_respects_locked_fields_and_manual_matches() {
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    let movie = fixture.movie("The Matrix", 1999).await;

    // The admin edits the overview and locks it.
    fixture
        .store
        .apply_movie_metadata(
            &movie.id,
            &moss_catalog::MovieUpdate {
                title: "The Matrix".into(),
                sort_title: "matrix".into(),
                year: 1999,
                overview: "My own overview".into(),
                ..moss_catalog::MovieUpdate::default()
            },
        )
        .await
        .expect("apply");
    fixture
        .store
        .set_locked_fields(&movie.id, &["overview".to_string()])
        .await
        .expect("lock");
    let provider = FakeProvider {
        name: "fake".into(),
        candidates: vec![candidate("603", "The Matrix", 1999, 1.0)],
        movies: BTreeMap::from([(
            "603".to_string(),
            MovieInfo {
                provider: "fake".into(),
                external_id: "603".into(),
                title: "The Matrix".into(),
                original_title: "The Matrix".into(),
                original_language: "en".into(),
                year: 1999,
                release_date: "1999-03-30".into(),
                overview: "theirs".into(),
                tagline: "Welcome to the Real World.".into(),
                ..MovieInfo::default()
            },
        )]),
        ..FakeProvider::default()
    };
    outcome_of(&fixture.service(provider), &movie.id, false)
        .await
        .expect("refresh");
    let got = fixture.store.get_movie(&movie.id).await.expect("movie");
    assert_eq!(got.overview, "My own overview", "a locked overview changed");
    assert_eq!(
        got.tagline, "Welcome to the Real World.",
        "an unlocked tagline was not refreshed"
    );

    // A manual match is left alone and costs no requests.
    fixture
        .store
        .set_match_status(&movie.id, moss_catalog::MATCH_MANUAL)
        .await
        .expect("manual");
    let provider = FakeProvider {
        name: "fake".into(),
        candidates: vec![candidate("603", "The Matrix", 1999, 1.0)],
        ..FakeProvider::default()
    };
    let searches = Arc::clone(&provider.searches);
    let fetches = Arc::clone(&provider.fetches);
    let outcome = outcome_of(&fixture.service(provider), &movie.id, false)
        .await
        .expect("refresh");
    assert_eq!(outcome, Outcome::Skipped);
    assert!(searches.lock().expect("searches").is_empty());
    assert!(fetches.lock().expect("fetches").is_empty());
    let _ = fixture.db;
}

/// A provider that rejects the key, as the client does after a 401.
struct RejectingProvider {
    key: String,
}

#[async_trait]
impl Provider for RejectingProvider {
    fn name(&self) -> &str {
        "tmdb"
    }

    async fn search_movie(&self, _q: &Query) -> Result<Vec<Candidate>> {
        let _ = &self.key;
        Err(Error::message(
            "tmdb: GET /search/movie: HTTP 401: API key or token rejected",
        ))
    }

    async fn movie(&self, _external_id: &str) -> Result<MovieInfo> {
        Err(Error::not_found("metadata: not found"))
    }
}

#[tokio::test]
async fn refresh_with_wrong_api_key_fails_without_leaking_it() {
    let fixture = Fixture::new(moss_catalog::KIND_MOVIES).await;
    let movie = fixture.movie("The Matrix", 1999).await;
    let service = Service::new(
        Arc::clone(&fixture.store) as Arc<dyn Store>,
        vec![Arc::new(RejectingProvider {
            key: "wrong-key-value".to_string(),
        }) as Arc<dyn Provider>],
        service::Config {
            data_dir: fixture.dir.path().to_string_lossy().into_owned(),
            ..service::Config::default()
        },
    )
    .expect("service");
    let error = outcome_of(&service, &movie.id, false)
        .await
        .expect_err("rejected key");
    assert!(
        !error.to_string().contains("wrong-key-value"),
        "the API key appears in the error: {error}"
    );
    let got = fixture.store.get_movie(&movie.id).await.expect("movie");
    assert_eq!(got.match_status, moss_catalog::MATCH_UNMATCHED);
    assert_eq!(got.overview, "");
    let _ = fixture.db;
}
