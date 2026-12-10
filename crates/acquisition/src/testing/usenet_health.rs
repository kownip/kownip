//! The fixture of the Usenet health tests: a monitored film with one Usenet
//! stream file, its grab and its `usenet_downloads` row, a fake NNTP server,
//! and the checker. The admin routes over it are tested in moss
//! (admin/titles/health_tests.rs).

use std::sync::{Arc, Mutex};

use base64::Engine as _;
use infinidysk_core::{FileMeta, NzbFile, Segment, Segments};
use infinidysk_testkit::LoopbackServer;
use serde_json::Value;

use crate::blocklist::Blocklist;
use crate::clients::model::ClientSettings;
use crate::clients::store::Store as ClientStore;
use crate::grab::{state as grab_state, GrabRecord, GrabStore};
use crate::usenet_health::*;
use moss_catalog::{Library, Movie, VideoFile, KIND_MOVIES, OWNER_MOVIE};
use moss_download::engine_usenet::{self, Server};
use moss_download::usenet_testkit::{release, Release, ARTICLE};
use moss_download::OnUnhealthy;
use moss_platform::db::dbtest;
use moss_platform::secrets::Secret;
use moss_platform::timestamp::Timestamp;
use moss_release::Protocol;
use moss_vodengine::storage::stream::{self, Marker};

pub const TITLE: &str = "The.Movie.2021.1080p.WEB-DL.H.264-GRP";
pub const JOB_ID: &str = "job1";
pub const POSTED: i64 = 1_700_000_000_000;
pub const MIN: i64 = 60_000;
pub const DAY: i64 = 24 * 60 * MIN;

/// Records the searches after a `research` removal.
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
    pub health: Arc<UsenetHealth>,
    pub searches: Arc<Searches>,
    pub release: Release,
    pub server: Server,
    pub layout: String,
    pub library: Library,
    pub movie: Movie,
    pub file_id: String,
    pub marker: std::path::PathBuf,
    pub root: tempfile::TempDir,
}

pub struct Setup<'a> {
    pub prefix: &'a str,
    /// Video segments the server does not serve.
    pub missing: &'a [usize],
    pub action: OnUnhealthy,
    /// `usenet_downloads.verify` of the import.
    pub verify: Option<&'a str>,
    /// The port the client uses; `None`: the fake server's.
    pub port: Option<u16>,
    pub connections: u32,
    /// Whether the client is enabled.
    pub enabled: bool,
}

impl<'a> Setup<'a> {
    pub fn new(prefix: &'a str) -> Setup<'a> {
        Setup {
            prefix,
            missing: &[],
            action: OnUnhealthy::Research,
            verify: None,
            port: None,
            connections: 4,
            enabled: true,
        }
    }
}

pub fn client(port: u16, action: OnUnhealthy, connections: u32) -> ClientSettings {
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
        connections: Some(connections),
        verify: None,
        on_unhealthy: Some(action),
        on_import_failure: None,
        redownload_failed: None,
        repair: None,
        tags: Vec::new(),
        fast_start: Default::default(),
    }
}

/// The video of `r` as a marker layout.
pub fn layout_of(r: &Release) -> String {
    let items = r.files[0]
        .articles
        .iter()
        .enumerate()
        .map(|(i, a)| Segment {
            id: a.message_id.clone(),
            size: ARTICLE.min(r.files[0].len - i * ARTICLE) as u32,
            fallbacks: Vec::new(),
        })
        .collect();
    let meta = FileMeta::Nzb(NzbFile {
        segments: Segments {
            items,
            sizes_trusted: true,
            missing: Vec::new(),
            corrupt: Vec::new(),
        },
        proof: None,
    });
    base64::engine::general_purpose::STANDARD
        .encode(infinidysk_core::blob::encode_meta(&meta).unwrap())
}

/// A monitored film with one Usenet stream file, its grab and its
/// `usenet_downloads` row, a fake server, and the checker.
pub async fn env(setup: Setup<'_>) -> Env {
    let folder: &'static tempfile::TempDir = Box::leak(Box::new(tempfile::tempdir().unwrap()));
    engine_usenet::configure(folder.path().to_path_buf());
    let r = release(setup.prefix);
    let nntp = LoopbackServer::start(r.served(setup.missing))
        .await
        .unwrap();
    let nntp: &'static LoopbackServer = Box::leak(Box::new(nntp));
    let port = setup.port.unwrap_or(nntp.addr().port());

    let db = dbtest::open_test_db().await;
    let settings = ClientSettings {
        enabled: setup.enabled,
        ..client(port, setup.action, setup.connections)
    };
    let secret = Secret::new("");
    ClientStore::new(db.db().clone())
        .create_client("u0", &settings, &secret, Timestamp::now())
        .await
        .unwrap();
    let server = Server::of(&settings.connection(&secret));

    let catalog = Arc::new(moss_catalog::Store::new(db.db().clone()));
    let root = tempfile::tempdir().unwrap();
    let mut library = Library {
        name: "Films".into(),
        kind: KIND_MOVIES.into(),
        root_path: root.path().to_str().unwrap().into(),
        ..Library::default()
    };
    catalog.create_library(&mut library).await.unwrap();
    let mut movie = Movie {
        library_id: library.id.clone(),
        title: "The Movie".into(),
        sort_title: "The Movie".into(),
        year: 2021,
        ..Movie::default()
    };
    catalog.create_movie(&mut movie).await.unwrap();
    db.db()
        .query("UPDATE movies SET monitored = TRUE WHERE id = ?")
        .bind(movie.id.as_str())
        .execute(db.db())
        .await
        .unwrap();

    let layout = layout_of(&r);
    let rel = format!("The Movie (2021)/{TITLE}{}", stream::MARKER_EXTENSION);
    let marker = root.path().join(&rel);
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    let body = Marker::Usenet {
        server: server.key(),
        layout: layout.clone(),
        size: r.files[0].len as u64,
        name: r.files[0].name.clone(),
        job: Some(JOB_ID.into()),
    };
    std::fs::write(&marker, serde_json::to_string(&body).unwrap()).unwrap();
    let mut file = VideoFile {
        owner_kind: OWNER_MOVIE.into(),
        owner_id: movie.id.clone(),
        library_id: library.id.clone(),
        rel_path: rel,
        size: 100,
        mtime: Timestamp(1_000),
        version: "v1".into(),
        ..VideoFile::default()
    };
    catalog.save_video_file(&mut file, &mut []).await.unwrap();

    let now = Timestamp::now();
    GrabStore::new(db.db().clone())
        .insert(&GrabRecord {
            custom_formats: Vec::new(),
            languages: Vec::new(),
            id: "g1".into(),
            client_id: Some("u0".into()),
            client_name: "Usenet".into(),
            client_item_id: JOB_ID.into(),
            protocol: Protocol::Usenet,
            indexer_id: Some("i1".into()),
            release_title: TITLE.into(),
            guid: TITLE.into(),
            info_hash: None,
            size: None,
            quality: None,
            target: None,
            state: grab_state::IMPORTED.into(),
            message: None,
            created_at: now,
            updated_at: now,
            request_id: None,
        })
        .await
        .unwrap();
    db.db()
        .query(
            "INSERT INTO usenet_downloads (download_id, grab_id, release_title, posted_at, \
             created_at, verify) VALUES (?, 'g1', ?, ?, ?, ?)",
        )
        .bind(JOB_ID)
        .bind(TITLE)
        .bind(POSTED)
        .bind(now.0)
        .bind(setup.verify)
        .execute(db.db())
        .await
        .unwrap();

    let searches = Arc::new(Searches::default());
    let health = Arc::new(
        UsenetHealth::new(
            db.db().clone(),
            Arc::clone(&catalog),
            None,
            &moss_platform::background::Background::new(),
        )
        .with_research(Arc::clone(&searches) as Arc<dyn Research>),
    );
    Env {
        db,
        catalog,
        health,
        searches,
        release: r,
        server,
        layout,
        library,
        movie,
        file_id: file.id,
        marker,
        root,
    }
}

#[derive(Debug)]
pub struct Row {
    pub state: String,
    pub misses: i64,
    pub missing_count: i64,
    pub last_check_at: Option<i64>,
    pub next_check_at: i64,
    pub posted_at: Option<i64>,
    pub last_error: Option<String>,
}

impl Env {
    pub async fn row(&self) -> Option<Row> {
        let r = self
            .db
            .db()
            .query(
                "SELECT state, misses, missing_count, last_check_at, next_check_at, posted_at, \
                 last_error FROM usenet_health WHERE file_id = ?",
            )
            .bind(self.file_id.as_str())
            .fetch_optional(self.db.db())
            .await
            .unwrap()?;
        Some(Row {
            state: r.get("state").unwrap(),
            misses: r.get("misses").unwrap(),
            missing_count: r.get("missing_count").unwrap(),
            last_check_at: r.get("last_check_at").unwrap(),
            next_check_at: r.get("next_check_at").unwrap(),
            posted_at: r.get("posted_at").unwrap(),
            last_error: r.get("last_error").unwrap(),
        })
    }

    pub async fn set(&self, sql: &str) {
        self.db
            .db()
            .query(&format!("UPDATE usenet_health SET {sql} WHERE file_id = ?"))
            .bind(self.file_id.as_str())
            .execute(self.db.db())
            .await
            .unwrap();
    }

    /// The `health_check_failed` events, as their `data`.
    pub async fn events(&self) -> Vec<Value> {
        self.db
            .db()
            .query("SELECT data FROM title_history WHERE event = ?")
            .bind(moss_catalog::history::event::HEALTH_CHECK_FAILED)
            .fetch_all(self.db.db())
            .await
            .unwrap()
            .iter()
            .map(|r| serde_json::from_str(&r.get::<String>("data").unwrap()).unwrap())
            .collect()
    }

    pub async fn removed(&self) -> bool {
        let r = self
            .db
            .db()
            .query("SELECT removed_at FROM video_files WHERE id = ?")
            .bind(self.file_id.as_str())
            .fetch_one(self.db.db())
            .await
            .unwrap();
        r.get::<Option<i64>>("removed_at").unwrap().unwrap_or(0) > 0
    }

    pub async fn blocked(&self) -> Vec<crate::blocklist::BlockEntry> {
        Blocklist::new(self.db.db().clone()).list().await.unwrap()
    }
}

pub fn now() -> i64 {
    Timestamp::now().0
}
