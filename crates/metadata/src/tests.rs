//! The metadata package's tests. Ports of `internal/catalog/metadata/*_test.go`.

use std::sync::Arc;

use async_trait::async_trait;

use super::store::Store;

use super::*;
use crate::testing::{outcome_of, Fixture};

// --- pure helpers ---------------------------------------------------------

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
    let scheduler = Arc::new(moss_jobs::tasks::Scheduler::new(
        Arc::new(moss_jobs::tasks::Store::new(fixture.db.db().clone())),
        moss_jobs::tasks::Options::default(),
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
            moss_jobs::tasks::Priority::Requested,
            "user-1",
        )
        .await
        .expect("start");
    assert!(!promoted);
    assert_eq!(job.kind, JOB_KIND);
    let seeded = scheduler
        .store()
        .job_tasks(&job.id, moss_jobs::tasks::TaskState::Pending, 0)
        .await
        .expect("tasks");
    assert_eq!(seeded.len(), 1, "the manual movie is skipped");
    assert_eq!(seeded[0].key, dune.id);
    let error = tasks
        .start_library("nope", moss_jobs::tasks::Priority::Requested, "")
        .await
        .expect_err("unknown library");
    assert!(
        error.to_string().contains("metadata: get library"),
        "{error}"
    );
    let _ = fixture.db;
}

// --- the remaining Go tests of the integration package --------------------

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
