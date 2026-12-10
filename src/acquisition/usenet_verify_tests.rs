//! A grab through the built-in Usenet engine, end to end through the
//! poller: `full` verify fails and blocklists a post with one segment gone
//! that the 5% sample misses; `sample` imports it, and the PAR2 set is
//! stored.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use infinidysk_testkit::LoopbackServer;

use super::blocklist::Blocklist;
use super::grab::{state, GrabRecord, GrabStore};
use super::import::{Importer, Libraries, LibraryRoot, Target};
use super::poll::Poller;
use super::streams::EngineStreams;
use super::usenet_release::UsenetReleases;
use crate::acquisition::clients::model::ClientSettings;
use crate::acquisition::clients::store::Store;
use crate::acquisition::naming::Store as NamingStore;
use crate::acquisition::quality::Store as QualityStore;
use crate::download::usenet_testkit::{release, UNSAMPLED};
use crate::download::{self, engine_usenet, ClientKind, Grab, GrabSource, ItemStatus, Verify};
use moss_platform::db::dbtest;
use moss_platform::secrets::Secret;
use moss_platform::timestamp::Timestamp;
use moss_release::Protocol;
use moss_vodengine::storage::stream::Marker;

const TITLE: &str = "The.Movie.2021.1080p.WEB-DL.H.264-GRP";

struct Libs(String);

#[async_trait]
impl Libraries for Libs {
    async fn library_root(&self, _: &str) -> Result<Option<LibraryRoot>, String> {
        Ok(Some(LibraryRoot {
            root_path: self.0.clone(),
            kind: "movies".into(),
        }))
    }
}

fn client(port: u16, verify: Option<Verify>) -> ClientSettings {
    ClientSettings {
        name: "Usenet".into(),
        kind: "usenet".into(),
        host: "127.0.0.1".into(),
        port,
        use_tls: false,
        url_base: String::new(),
        username: String::new(),
        category: "kownip".into(),
        priority: 1,
        enabled: true,
        remove_completed: true,
        remove_failed: true,
        watch_folder: String::new(),
        completed_folder: String::new(),
        on_demand: true,
        seed_ratio: None,
        seed_minutes: None,
        connections: Some(4),
        verify,
        on_unhealthy: None,
        on_import_failure: None,
        redownload_failed: None,
        repair: None,
        tags: Vec::new(),
        fast_start: Default::default(),
    }
}

struct Run {
    grabs: GrabStore,
    blocklist: Blocklist,
    db: dbtest::TestDb,
    library: tempfile::TempDir,
    job: String,
}

/// Grabs the test release with one unsampled segment gone, through a
/// `usenet` client with `verify`, and polls until the grab is done.
async fn grab_and_poll(prefix: &str, verify: Option<Verify>) -> Run {
    // The engines' folder is set once per process.
    let folder: &'static tempfile::TempDir = Box::leak(Box::new(tempfile::tempdir().unwrap()));
    engine_usenet::configure(folder.path().to_path_buf());

    let r = release(prefix);
    let nntp = LoopbackServer::start(r.served(&[UNSAMPLED])).await.unwrap();
    // The server lives as long as the test.
    let nntp: &'static LoopbackServer = Box::leak(Box::new(nntp));
    let db = dbtest::open_test_db().await;
    let settings = client(nntp.addr().port(), verify);
    let secret = Secret::new("");
    let store = Store::new(db.db().clone());
    store
        .create_client("u0", &settings, &secret, Timestamp::now())
        .await
        .unwrap();
    let adapter = download::build(
        ClientKind::BuiltinUsenet,
        settings.connection(&secret),
        reqwest::Client::new(),
    );
    let job = adapter
        .add(&Grab {
            name: TITLE.into(),
            source: GrabSource::File {
                file_name: format!("{TITLE}.nzb"),
                bytes: r.nzb.clone(),
            },
            info_hash: None,
        })
        .await
        .unwrap();

    let now = Timestamp::now();
    let grabs = GrabStore::new(db.db().clone());
    grabs
        .insert(&GrabRecord {
            custom_formats: Vec::new(),
            languages: Vec::new(),
            id: "g1".into(),
            client_id: Some("u0".into()),
            client_name: "Usenet".into(),
            client_item_id: job.clone(),
            protocol: Protocol::Usenet,
            indexer_id: Some("i1".into()),
            release_title: TITLE.into(),
            guid: TITLE.into(),
            info_hash: None,
            size: None,
            quality: None,
            target: Some(
                serde_json::to_value(Target::Movie {
                    title_id: None,
                    library_id: "lm".into(),
                    title: "The Movie".into(),
                    year: Some(2021),
                    imdb_id: None,
                    tmdb_id: None,
                    folder: None,
                    tags: Vec::new(),
                    client_id: None,
                })
                .unwrap(),
            ),
            state: state::GRABBED.into(),
            message: None,
            created_at: now,
            updated_at: now,
            request_id: None,
        })
        .await
        .unwrap();

    // Wait for the engine's import and check.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let items = adapter.items().await.unwrap();
        let item = items
            .iter()
            .find(|i| i.id == job)
            .expect("the job is listed");
        if matches!(item.status, ItemStatus::Completed | ItemStatus::Failed) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the job did not finish"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let library = tempfile::tempdir().unwrap();
    let importer = Importer::new(
        Arc::new(Libs(library.path().to_str().unwrap().into())),
        NamingStore::new(db.db().clone()),
        QualityStore::new(db.db().clone()),
        None,
    )
    .with_streams(Arc::new(EngineStreams));
    let blocklist = Blocklist::new(db.db().clone());
    let poller = Poller::new(
        grabs.clone(),
        store,
        blocklist.clone(),
        importer,
        crate::acquisition::poll::PollWaker::default(),
    );
    let report = poller.poll_once().await;
    assert!(report.client_errors.is_empty(), "{report:?}");
    Run {
        grabs,
        blocklist,
        db,
        library,
        job,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn full_verify_fails_and_blocklists_a_post_the_sample_would_import() {
    // No `verify` sent: a client saved before the setting checks in full.
    let run = grab_and_poll("pf", None).await;
    let grab = run.grabs.get("g1").await.unwrap().unwrap();
    assert_eq!(grab.state, state::FAILED, "{:?}", grab.message);
    let blocked = run.blocklist.list().await.unwrap();
    assert_eq!(blocked.len(), 1);
    assert_eq!(blocked[0].release_title, TITLE);
    assert_eq!(blocked[0].grab_id.as_deref(), Some("g1"));
    let stored = UsenetReleases::new(run.db.db().clone());
    assert_eq!(stored.get(&run.job).await.unwrap(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sample_verify_imports_the_post_and_stores_its_par2_set() {
    let run = grab_and_poll("ps", Some(Verify::Sample)).await;
    let grab = run.grabs.get("g1").await.unwrap().unwrap();
    assert_eq!(grab.state, state::IMPORTED, "{:?}", grab.message);
    assert!(run.blocklist.list().await.unwrap().is_empty());

    let stored = UsenetReleases::new(run.db.db().clone())
        .get(&run.job)
        .await
        .unwrap()
        .expect("the PAR2 set is stored");
    assert_eq!(stored.grab_id.as_deref(), Some("g1"));
    assert_eq!(stored.release_title, TITLE);
    assert_eq!(stored.release.posted_at, Some(1_700_000_000_000));
    let names: Vec<&str> = stored
        .release
        .par2
        .iter()
        .map(|v| v.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "The.Movie.2021.1080p.WEB-DL.H.264-GRP.par2",
            "The.Movie.2021.1080p.WEB-DL.H.264-GRP.vol00+02.PAR2"
        ]
    );
    let volume = &stored.release.par2[1];
    assert_eq!(volume.size, Some(40_000));
    let ids: Vec<&str> = volume.segments.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["psq-0@loopback", "psq-1@loopback", "psq-2@loopback"]);
    let sizes: Vec<Option<u32>> = volume.segments.iter().map(|s| s.size).collect();
    assert_eq!(
        sizes,
        [Some(16_384), Some(16_384), Some(40_000 - 2 * 16_384)]
    );

    // The marker names the job, so a catalog file finds the stored set.
    let mut markers = Vec::new();
    let mut stack = vec![run.library.path().to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            if e.path().is_dir() {
                stack.push(e.path());
            } else {
                markers.push(e.path());
            }
        }
    }
    assert_eq!(markers.len(), 1, "{markers:?}");
    let marker: Marker =
        serde_json::from_str(&std::fs::read_to_string(&markers[0]).unwrap()).unwrap();
    let Marker::Usenet { job, .. } = marker else {
        panic!("a Usenet marker")
    };
    assert_eq!(job.as_deref(), Some(run.job.as_str()));
}
