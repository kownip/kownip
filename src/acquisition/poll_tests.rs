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
use crate::acquisition::naming::Store as NamingStore;
use crate::acquisition::quality::Store as QualityStore;
use moss_download::{ClientKind, ClientStatus, DownloadClient, DownloadItem, ItemStatus};
use moss_platform::db::dbtest;
use moss_platform::timestamp::Timestamp;
use moss_release::Protocol;

struct NoClient;

#[async_trait]
impl DownloadClient for NoClient {
    fn kind(&self) -> ClientKind {
        ClientKind::Sabnzbd
    }
    async fn test(&self) -> Result<ClientStatus, moss_download::Error> {
        unreachable!()
    }
    async fn add(&self, _: &moss_download::Grab) -> Result<String, moss_download::Error> {
        unreachable!()
    }
    async fn items(&self) -> Result<Vec<DownloadItem>, moss_download::Error> {
        Ok(Vec::new())
    }
    async fn remove(&self, _: &str, _: bool) -> Result<(), moss_download::Error> {
        Ok(())
    }
}

/// The `failed` events: `(grab, research, transient)`.
#[derive(Default)]
struct Events(Mutex<Vec<(String, bool, bool)>>, ImportFailed);

/// The grabs of the `import_failed` events.
#[derive(Default)]
struct ImportFailed(Mutex<Vec<String>>);

#[async_trait]
impl GrabEvents for Events {
    async fn imported(&self, _: &str) {}
    async fn failed(&self, grab_id: &str, _: &str, research: bool, transient: bool) {
        self.0
            .lock()
            .unwrap()
            .push((grab_id.to_string(), research, transient));
    }
    async fn import_failed(&self, grab_id: &str, _: &str) {
        self.1 .0.lock().unwrap().push(grab_id.to_string());
    }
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

/// A poller over `db` that reports to the returned events.
fn poller(db: &dbtest::TestDb) -> (Poller, Arc<Events>) {
    let importer = Importer::new(
        Arc::new(moss_catalog::Store::new(db.db().clone())),
        NamingStore::new(db.db().clone()),
        QualityStore::new(db.db().clone()),
        None,
    );
    let events = Arc::new(Events::default());
    let poller = Poller::new(
        GrabStore::new(db.db().clone()),
        ClientStore::new(db.db().clone()),
        Blocklist::new(db.db().clone()),
        importer,
        crate::acquisition::poll::PollWaker::default(),
    )
    .with_events(Arc::clone(&events) as Arc<dyn GrabEvents>);
    (poller, events)
}

#[tokio::test]
async fn an_outage_fails_the_grab_without_a_blocklist_but_missing_articles_do_not() {
    let db = dbtest::open_test_db().await;
    let grabs = GrabStore::new(db.db().clone());
    let blocklist = Blocklist::new(db.db().clone());
    let (poller, events) = poller(&db);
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

fn completed_item(id: &str, output: &std::path::Path) -> DownloadItem {
    DownloadItem {
        status: ItemStatus::Completed,
        output_path: Some(output.to_str().unwrap().into()),
        message: None,
        ..failed_item(id, "", false)
    }
}

#[tokio::test]
async fn a_transition_moves_only_from_the_states_it_names() {
    let db = dbtest::open_test_db().await;
    let grabs = GrabStore::new(db.db().clone());
    grabs.insert(&grab("g1", "Show.S01E01-GRP")).await.unwrap();
    let now = Timestamp::now();
    let moved = grabs
        .transition("g1", &[state::GRABBED], state::LOST, None, now)
        .await
        .unwrap();
    assert!(!moved, "the grab is downloading, not grabbed");
    assert_eq!(
        grabs.get("g1").await.unwrap().unwrap().state,
        state::DOWNLOADING
    );
    let moved = grabs
        .transition("g1", &state::OPEN, state::REMOVED, Some("gone"), now)
        .await
        .unwrap();
    assert!(moved);
    let got = grabs.get("g1").await.unwrap().unwrap();
    assert_eq!(got.state, state::REMOVED);
    assert_eq!(got.message.as_deref(), Some("gone"));
    let moved = grabs
        .transition("nope", &state::ALL, state::REMOVED, None, now)
        .await
        .unwrap();
    assert!(!moved, "no such grab");
}

/// A pass reads a grab, an administrator removes it, then the pass acts on
/// what it read: the remove stands, and nothing that follows the pass's
/// move (blocklist, events, import) happens.
#[tokio::test]
async fn a_pass_that_read_the_grab_before_a_remove_leaves_it_removed() {
    let db = dbtest::open_test_db().await;
    let grabs = GrabStore::new(db.db().clone());
    let blocklist = Blocklist::new(db.db().clone());
    let (poller, events) = poller(&db);
    let failing = grab("g_fail", "Show.S01E01.720p.WEB-DL-BAD");
    let mut done = grab("g_done", "Show.S01E02.720p.WEB-DL-DONE");
    done.state = state::COMPLETED.into();
    let busy = grab("g_busy", "Show.S01E03.720p.WEB-DL-BUSY");
    for g in [&failing, &done, &busy] {
        grabs.insert(g).await.unwrap();
    }
    // The pass's read.
    let read = grabs.open().await.unwrap();
    assert_eq!(read.len(), 3);
    // The remove commits.
    for g in &read {
        let moved = grabs
            .transition(
                &g.id,
                &state::ACTIVE,
                state::REMOVED,
                Some("removed"),
                Timestamp::now(),
            )
            .await
            .unwrap();
        assert!(moved);
    }
    // The pass writes.
    let by_id = |id: &str| read.iter().find(|g| g.id == id).unwrap();
    let item = failed_item(&failing.client_item_id, "articles are missing", false);
    assert!(
        !poller
            .fail(by_id("g_fail"), &item, &NoClient, &settings())
            .await
    );
    let dir = tempfile::tempdir().unwrap();
    let item = completed_item(&done.client_item_id, dir.path());
    let mappings = [];
    assert!(
        !poller
            .complete(by_id("g_done"), &item, &NoClient, &mappings, &settings())
            .await
    );
    assert!(
        !poller
            .set(
                by_id("g_busy"),
                state::DOWNLOADING,
                state::DOWNLOADING,
                None
            )
            .await
    );

    for id in ["g_fail", "g_done", "g_busy"] {
        let got = grabs.get(id).await.unwrap().unwrap();
        assert_eq!(got.state, state::REMOVED, "{id}");
        assert_eq!(got.message.as_deref(), Some("removed"), "{id}");
    }
    assert!(blocklist.list().await.unwrap().is_empty());
    assert!(events.0.lock().unwrap().is_empty());
    assert!(
        events.1 .0.lock().unwrap().is_empty(),
        "no import was tried"
    );
}

/// Two passes that both read a completed grab: only the first imports it.
#[tokio::test]
async fn only_one_of_two_passes_imports_a_completed_grab() {
    let db = dbtest::open_test_db().await;
    let grabs = GrabStore::new(db.db().clone());
    let (poller, events) = poller(&db);
    let mut done = grab("g_done", "Show.S01E02.720p.WEB-DL-DONE");
    done.state = state::COMPLETED.into();
    grabs.insert(&done).await.unwrap();
    let first = grabs.get("g_done").await.unwrap().unwrap();
    let second = first.clone();
    // An empty folder: the import fails and the grab waits for an
    // administrator.
    let dir = tempfile::tempdir().unwrap();
    let item = completed_item(&done.client_item_id, dir.path());
    assert!(
        !poller
            .complete(&first, &item, &NoClient, &[], &settings())
            .await
    );
    assert_eq!(
        grabs.get("g_done").await.unwrap().unwrap().state,
        state::IMPORT_FAILED
    );
    assert!(
        !poller
            .complete(&second, &item, &NoClient, &[], &settings())
            .await
    );
    assert_eq!(
        grabs.get("g_done").await.unwrap().unwrap().state,
        state::IMPORT_FAILED
    );
    assert_eq!(*events.1 .0.lock().unwrap(), ["g_done".to_string()]);
}

/// The refresh job on a running scheduler, over a fresh database.
struct Refresh {
    db: dbtest::TestDb,
    grabs: GrabStore,
    scheduler: Arc<moss_platform::tasks::Scheduler>,
    cancel: tokio_util::sync::CancellationToken,
    run: tokio::task::JoinHandle<()>,
}

impl Refresh {
    async fn new() -> Refresh {
        let db = dbtest::open_test_db().await;
        let grabs = GrabStore::new(db.db().clone());
        let importer = Importer::new(
            Arc::new(moss_catalog::Store::new(db.db().clone())),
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
        let scheduler = Arc::new(moss_platform::tasks::Scheduler::new(
            Arc::new(moss_platform::tasks::Store::new(db.db().clone())),
            moss_platform::tasks::Options::default(),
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

    async fn jobs(&self) -> Vec<moss_platform::tasks::Job> {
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
            &moss_platform::secrets::Secret::new(""),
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
