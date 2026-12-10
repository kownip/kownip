//! How the poller fails a grab: blocklisted for a fault of the release,
//! not for an outage of the Usenet provider.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::{GrabEvents, Poller};
use crate::acquisition::blocklist::Blocklist;
use crate::acquisition::clients::model::ClientSettings;
use crate::acquisition::clients::store::Store as ClientStore;
use crate::acquisition::grab::{state, GrabRecord, GrabStore};
use crate::acquisition::import::Importer;
use crate::admin::naming::store::Store as NamingStore;
use crate::admin::quality::store::Store as QualityStore;
use crate::download::{self, ClientKind, ClientStatus, DownloadClient, DownloadItem, ItemStatus};
use crate::platform::db::dbtest;
use crate::release::Protocol;
use crate::timestamp::Timestamp;

struct NoClient;

#[async_trait]
impl DownloadClient for NoClient {
    fn kind(&self) -> ClientKind {
        ClientKind::Sabnzbd
    }
    async fn test(&self) -> Result<ClientStatus, download::Error> {
        unreachable!()
    }
    async fn add(&self, _: &download::Grab) -> Result<String, download::Error> {
        unreachable!()
    }
    async fn items(&self) -> Result<Vec<DownloadItem>, download::Error> {
        Ok(Vec::new())
    }
    async fn remove(&self, _: &str, _: bool) -> Result<(), download::Error> {
        Ok(())
    }
}

/// The `failed` events: `(grab, research, transient)`.
#[derive(Default)]
struct Events(Mutex<Vec<(String, bool, bool)>>);

#[async_trait]
impl GrabEvents for Events {
    async fn imported(&self, _: &str) {}
    async fn failed(&self, grab_id: &str, _: &str, research: bool, transient: bool) {
        self.0
            .lock()
            .unwrap()
            .push((grab_id.to_string(), research, transient));
    }
    async fn import_failed(&self, _: &str, _: &str) {}
    async fn removed(&self, _: &str, _: bool) {}
}

fn settings() -> ClientSettings {
    ClientSettings {
        name: "Built-in".into(),
        kind: "sabnzbd".into(),
        host: "127.0.0.1".into(),
        port: 1,
        use_tls: false,
        url_base: String::new(),
        username: String::new(),
        category: "kownip".into(),
        priority: 1,
        enabled: true,
        remove_completed: true,
        remove_failed: false,
        watch_folder: String::new(),
        completed_folder: String::new(),
        on_demand: false,
        seed_ratio: None,
        seed_minutes: None,
        connections: None,
        verify: None,
        on_unhealthy: None,
        on_import_failure: None,
        redownload_failed: None,
        repair: None,
        tags: Vec::new(),
        fast_start: Default::default(),
    }
}

fn grab(id: &str, title: &str) -> GrabRecord {
    let now = Timestamp::now();
    GrabRecord {
        custom_formats: Vec::new(),
        languages: Vec::new(),
        id: id.into(),
        client_id: None,
        client_name: "Built-in".into(),
        client_item_id: format!("item-{id}"),
        protocol: Protocol::Usenet,
        indexer_id: None,
        release_title: title.into(),
        guid: title.into(),
        info_hash: None,
        size: None,
        quality: None,
        target: None,
        state: state::DOWNLOADING.into(),
        message: None,
        created_at: now,
        updated_at: now,
        request_id: None,
    }
}

fn failed_item(id: &str, message: &str, retryable: bool) -> DownloadItem {
    DownloadItem {
        id: id.into(),
        title: id.into(),
        category: "kownip".into(),
        status: ItemStatus::Failed,
        total_bytes: None,
        remaining_bytes: None,
        eta: None,
        output_path: None,
        message: Some(message.into()),
        seeding: false,
        step: None,
        step_percent: None,
        finished_at: None,
        retryable,
    }
}

#[tokio::test]
async fn an_outage_fails_the_grab_without_a_blocklist_but_missing_articles_do_not() {
    let db = dbtest::open_test_db().await;
    let grabs = GrabStore::new(db.db().clone());
    let blocklist = Blocklist::new(db.db().clone());
    let catalog = Arc::new(crate::catalog::Store::new(db.db().clone()));
    let importer = Importer::new(
        catalog,
        NamingStore::new(db.db().clone()),
        QualityStore::new(db.db().clone()),
        None,
    );
    let events = Arc::new(Events::default());
    let poller = Poller::new(
        grabs.clone(),
        ClientStore::new(db.db().clone()),
        blocklist.clone(),
        importer,
        crate::acquisition::poll::PollWaker::default(),
    )
    .with_events(Arc::clone(&events) as Arc<dyn GrabEvents>);
    let down = grab("g_down", "Show.S01E01.720p.WEB-DL.H.264-DOWN");
    let gone = grab("g_gone", "Show.S01E02.720p.WEB-DL.H.264-GONE");
    for g in [&down, &gone] {
        grabs.insert(g).await.unwrap();
    }

    let item = failed_item(
        &down.client_item_id,
        "the Usenet provider is unavailable",
        true,
    );
    poller.fail(&down, &item, &NoClient, &settings()).await;
    let got = grabs.get("g_down").await.unwrap().unwrap();
    assert_eq!(got.state, state::FAILED);
    assert!(
        blocklist.list().await.unwrap().is_empty(),
        "the release is not at fault"
    );

    let item = failed_item(&gone.client_item_id, "articles are missing", false);
    poller.fail(&gone, &item, &NoClient, &settings()).await;
    let blocked = blocklist.list().await.unwrap();
    assert_eq!(blocked.len(), 1);
    assert_eq!(blocked[0].grab_id.as_deref(), Some("g_gone"));

    assert_eq!(
        *events.0.lock().unwrap(),
        [
            ("g_down".to_string(), true, true),
            ("g_gone".to_string(), true, false)
        ]
    );
}

/// The refresh job on a running scheduler, over a fresh database.
struct Refresh {
    db: dbtest::TestDb,
    grabs: GrabStore,
    scheduler: Arc<crate::platform::tasks::Scheduler>,
    cancel: tokio_util::sync::CancellationToken,
    run: tokio::task::JoinHandle<()>,
}

impl Refresh {
    async fn new() -> Refresh {
        let db = dbtest::open_test_db().await;
        let grabs = GrabStore::new(db.db().clone());
        let importer = Importer::new(
            Arc::new(crate::catalog::Store::new(db.db().clone())),
            NamingStore::new(db.db().clone()),
            QualityStore::new(db.db().clone()),
            None,
        );
        let poller = Arc::new(Poller::new(
            grabs.clone(),
            ClientStore::new(db.db().clone()),
            Blocklist::new(db.db().clone()),
            importer,
            crate::acquisition::poll::PollWaker::default(),
        ));
        let scheduler = Arc::new(crate::platform::tasks::Scheduler::new(
            Arc::new(crate::platform::tasks::Store::new(db.db().clone())),
            crate::platform::tasks::Options::default(),
        ));
        poller.register(&scheduler).unwrap();
        let cancel = tokio_util::sync::CancellationToken::new();
        let run = {
            let (scheduler, token) = (Arc::clone(&scheduler), cancel.clone());
            tokio::spawn(async move { scheduler.run(token).await.unwrap() })
        };
        Refresh {
            db,
            grabs,
            scheduler,
            cancel,
            run,
        }
    }

    /// `n` timed refreshes, one after another, as the timer runs them.
    async fn timed(&self, n: usize) {
        for _ in 0..n {
            super::REFRESH
                .run_timed(&self.scheduler, &self.cancel)
                .await;
        }
    }

    async fn jobs(&self) -> Vec<crate::platform::tasks::Job> {
        self.scheduler.store().list_jobs(&[]).await.unwrap()
    }

    async fn stop(self) {
        self.cancel.cancel();
        self.run.await.unwrap();
        self.scheduler.close().await;
    }
}

#[tokio::test]
async fn an_idle_hour_of_refreshes_adds_no_finished_job() {
    let r = Refresh::new().await;
    r.timed(60).await;
    assert!(r.jobs().await.is_empty());
    r.stop().await;
}

#[tokio::test]
async fn a_download_client_that_stays_down_adds_one_failed_job() {
    let r = Refresh::new().await;
    let client = ClientStore::new(r.db.db().clone())
        .create_client(
            "c1",
            &settings(),
            &crate::platform::secrets::Secret::new(""),
            Timestamp::now(),
        )
        .await
        .unwrap();
    let mut open = grab("g1", "Show.S01E01.720p.WEB-DL.H.264-DOWN");
    open.client_id = Some(client.id.clone());
    r.grabs.insert(&open).await.unwrap();
    r.timed(30).await;
    let jobs = r.jobs().await;
    assert_eq!(jobs.len(), 1, "the same failure is kept once");
    assert_eq!(jobs[0].tasks_failed, 1);
    let (admin, _) = super::REFRESH
        .start_for(&r.scheduler, "admin".into())
        .await
        .unwrap();
    r.scheduler.until_job_done(&admin.id).await;
    assert_eq!(
        r.jobs().await.len(),
        2,
        "a refresh a person started is kept"
    );
    r.stop().await;
}
