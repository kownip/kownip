//! The fixture of the download-client dependents tests: a test database, a
//! catalog with one movie library, the client store and the redownload job on
//! a scheduler. The admin routes over it are tested in moss
//! (admin/acquisition/client_dependents_tests.rs).

use std::sync::{Arc, Mutex};

use crate::client_redownload::{self, Plan, Redownload};
use crate::clients::model::{ClientSettings, Mode};
use crate::clients::store::{Store as ClientStore, Stored};
use crate::usenet_health::{Owner, Research};
use moss_catalog::{Library, Movie, VideoFile, KIND_MOVIES};
use moss_jobs::tasks::{JobState, Options, Scheduler, Store as TaskStore, TaskState};
use moss_platform::db::dbtest;
use moss_platform::secrets::Secret;
use moss_platform::timestamp::Timestamp;
use moss_vodengine::storage::stream::OnDemand;

pub const NOW: i64 = 1_700_000_000_000;
pub const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

/// Records the searches of the redownload job.
#[derive(Default)]
pub struct Searches(pub Mutex<Vec<Owner>>);

#[async_trait::async_trait]
impl Research for Searches {
    async fn search(&self, owner: &Owner) {
        self.0.lock().unwrap().push(owner.clone());
    }
}

pub struct Env {
    pub db: dbtest::TestDb,
    pub catalog: Arc<moss_catalog::Store>,
    pub clients: ClientStore,
    pub tasks: Arc<TaskStore>,
    /// The scheduler the redownload job is registered on; the admin routes
    /// start the job through it.
    pub scheduler: Arc<Scheduler>,
    pub searches: Arc<Searches>,
    pub redownload: Arc<Redownload>,
    pub library: Library,
    pub root: tempfile::TempDir,
}

pub async fn env() -> Env {
    let db = dbtest::open_test_db().await;
    let catalog = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let root = tempfile::tempdir().unwrap();
    let mut library = Library {
        name: "Films".into(),
        kind: KIND_MOVIES.into(),
        root_path: root.path().to_str().unwrap().into(),
        ..Library::default()
    };
    catalog.create_library(&mut library).await.unwrap();
    let tasks = Arc::new(TaskStore::new(db.db().clone()));
    let scheduler = Arc::new(Scheduler::new(Arc::clone(&tasks), Options::default()));
    let searches = Arc::new(Searches::default());
    let redownload = Arc::new(Redownload::new(
        Arc::clone(&catalog),
        None,
        Some(Arc::clone(&searches) as Arc<dyn Research>),
    ));
    client_redownload::register(&scheduler, Arc::clone(&redownload)).unwrap();
    Env {
        clients: ClientStore::new(db.db().clone()),
        redownload,
        catalog,
        tasks,
        scheduler,
        searches,
        library,
        root,
        db,
    }
}

/// A client `name` of `kind` on `host` as `username`. The built-in clients
/// are on demand; the Usenet one has one account (id `<name>-account`) on
/// `host` as `username`.
pub fn settings(name: &str, kind: &str, host: &str, username: &str) -> ClientSettings {
    if kind == "usenet" {
        let mut account = super::account(&format!("{name}-account"), host, 563, 4);
        account.username = username.into();
        return super::usenet_client(name, Mode::OnDemand, vec![account]);
    }
    let builtin = kind == "torrent";
    ClientSettings {
        name: name.into(),
        kind: kind.into(),
        host: host.into(),
        port: 563,
        use_tls: false,
        url_base: String::new(),
        username: username.into(),
        category: "kownip".into(),
        priority: 1,
        enabled: true,
        remove_completed: true,
        remove_failed: true,
        watch_folder: String::new(),
        completed_folder: String::new(),
        mode: builtin.then_some(Mode::OnDemand),
        accounts: Vec::new(),
        seed_ratio: None,
        seed_minutes: None,
        speed_limit_bytes_per_second: None,
        active_jobs: None,
        verify: None,
        repair: None,
        on_unhealthy: None,
        paused: false,
        resume_at: None,
        on_import_failure: None,
        redownload_failed: None,
        tags: Vec::new(),
        path_mappings: Vec::new(),
    }
}

impl Env {
    pub async fn client(&self, id: &str, s: &ClientSettings) -> Stored<ClientSettings> {
        self.clients
            .create_client(id, s, &Secret::new("p"), Timestamp(NOW))
            .await
            .unwrap()
    }

    pub async fn movie(&self, title: &str, monitored: bool) -> Movie {
        let mut movie = Movie {
            library_id: self.library.id.clone(),
            title: title.into(),
            sort_title: title.into(),
            year: 2021,
            ..Movie::default()
        };
        self.catalog.create_movie(&mut movie).await.unwrap();
        self.db
            .db()
            .query("UPDATE movies SET monitored = ? WHERE id = ?")
            .bind(monitored)
            .bind(movie.id.as_str())
            .execute(self.db.db())
            .await
            .unwrap();
        movie
    }

    /// A catalog file `<name>.mkv`, on-demand with `stream` (a `stream_sources`
    /// row) unless `None`.
    pub async fn file(
        &self,
        owner_kind: &str,
        owner_id: &str,
        name: &str,
        stream: Option<OnDemand>,
    ) -> String {
        let rel = format!("{name}.mkv");
        let mut file = VideoFile {
            owner_kind: owner_kind.into(),
            owner_id: owner_id.into(),
            library_id: self.library.id.clone(),
            rel_path: rel,
            size: 100,
            mtime: Timestamp(1_000),
            version: "v1".into(),
            ..VideoFile::default()
        };
        self.catalog
            .save_video_file(&mut file, &mut [])
            .await
            .unwrap();
        if let Some(stream) = stream {
            moss_vodengine::storage::stream_sources::record(self.db.db(), &file.id, &stream, NOW)
                .await
                .unwrap();
        }
        file.id
    }

    pub async fn sources(&self) -> Vec<(String, String, String)> {
        let rows = self
            .db
            .db()
            .query("SELECT file_id, kind, source_key FROM stream_sources ORDER BY file_id")
            .fetch_all(self.db.db())
            .await
            .unwrap();
        rows.iter()
            .map(|r| {
                (
                    r.get("file_id").unwrap(),
                    r.get("kind").unwrap(),
                    r.get("source_key").unwrap(),
                )
            })
            .collect()
    }

    pub async fn live(&self, id: &str) -> bool {
        self.catalog
            .get_video_file(id)
            .await
            .is_ok_and(|f| f.removed_at.is_zero())
    }

    /// The plan of the one redownload job, if one was started.
    pub async fn plan(&self) -> Option<Plan> {
        let jobs = self.tasks.list_jobs(&[JobState::Queued]).await.unwrap();
        let jobs: Vec<_> = jobs
            .into_iter()
            .filter(|j| j.kind == client_redownload::JOB)
            .collect();
        assert!(jobs.len() <= 1, "{jobs:?}");
        let job = jobs.first()?;
        let tasks = self
            .tasks
            .job_tasks(&job.id, TaskState::Pending, 0)
            .await
            .unwrap();
        assert_eq!(tasks.len(), 1);
        Some(serde_json::from_value(tasks[0].payload.clone().unwrap()).unwrap())
    }
}

pub fn usenet_stream(name: &str) -> OnDemand {
    OnDemand::Usenet {
        file_id: String::new(),
        layout_key: "0123456789abcdef01234567".into(),
        size: 10,
        name: name.into(),
        job: None,
        client: None,
    }
}

pub fn torrent_stream(name: &str) -> OnDemand {
    OnDemand::Torrent {
        hash: HASH.into(),
        file: 0,
        size: 10,
        name: name.into(),
        client: None,
    }
}
