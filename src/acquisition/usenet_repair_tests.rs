//! PAR2 repair against the fake NNTP server with a generated PAR2 set:
//! a repair and its byte-exact read (also after a restart), too few
//! blocks, a gone or unreachable PAR2 download, `repair` off, the request
//! bound, the stream pause, and patch removal with the file.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration as StdDuration;

use base64::Engine as _;
use infinidysk_core::{FileMeta, NzbFile, Segment, Segments};
use infinidysk_testkit::{Article, LoopbackServer};
use md5::{Digest as _, Md5};
use tokio::io::AsyncReadExt as _;

use super::*;
use crate::acquisition::clients::model::ClientSettings;
use crate::acquisition::clients::store::Store as ClientStore;
use crate::acquisition::usenet_health::{state, UsenetHealth};
use crate::acquisition::usenet_release::UsenetReleases;
use crate::catalog::history::event;
use crate::catalog::{Library, Movie, VideoFile, KIND_MOVIES, OWNER_MOVIE};
use crate::download::engine_usenet::{
    self, DataFile, Par2Segment, Server, UsenetEngine, UsenetRelease,
};
use crate::download::usenet_testkit::{counting_proxy, nzb_bytes, posted, Posted, ARTICLE};
use crate::download::{OnUnhealthy, Repair as RepairSetting};
use crate::platform::db::dbtest;
use crate::platform::secrets::Secret;
use crate::storage::stream::{self, Marker};

const TITLE: &str = "The.Movie.2021.1080p.WEB-DL.H.264-GRP";
/// Slices of 1.5 articles, so slices and articles straddle.
const SLICE: usize = 24_576;
const VIDEO_ARTICLES: usize = 40;
const LEN: usize = VIDEO_ARTICLES * ARTICLE - 1000;
/// Articles 5 and 17 lie in slices 3 and 11.
const GONE: &[usize] = &[5, 17];

/// Repair tests share the stream signals and the one-at-a-time lock.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

// ---- a PAR2 encoder ----

struct Gf {
    exp: Vec<u16>,
    log: Vec<u16>,
}

impl Gf {
    fn new() -> Gf {
        let mut exp = vec![0u16; 65_535];
        let mut log = vec![0u16; 65_536];
        let mut v = 1u32;
        for (i, e) in exp.iter_mut().enumerate() {
            *e = v as u16;
            log[v as usize] = i as u16;
            v <<= 1;
            if v & 0x1_0000 != 0 {
                v ^= 0x1_100b;
            }
        }
        Gf { exp, log }
    }

    fn mul(&self, a: u16, b: u16) -> u16 {
        if a == 0 || b == 0 {
            return 0;
        }
        self.exp[(self.log[a as usize] as usize + self.log[b as usize] as usize) % 65_535]
    }

    fn pow(&self, a: u16, e: u32) -> u16 {
        if e == 0 {
            return 1;
        }
        self.exp[(self.log[a as usize] as u64 * e as u64 % 65_535) as usize]
    }

    /// The input constants of the first `n` slices.
    fn constants(&self, n: usize) -> Vec<u16> {
        (1..65_535usize)
            .filter(|n| n % 3 != 0 && n % 5 != 0 && n % 17 != 0 && n % 257 != 0)
            .take(n)
            .map(|n| self.exp[n])
            .collect()
    }
}

fn md5(data: &[u8]) -> [u8; 16] {
    let d = Md5::digest(data);
    let mut out = [0u8; 16];
    out.copy_from_slice(&d);
    out
}

fn packet(set: &[u8; 16], kind: &[u8; 16], body: &[u8]) -> Vec<u8> {
    let mut tail = Vec::with_capacity(32 + body.len());
    tail.extend_from_slice(set);
    tail.extend_from_slice(kind);
    tail.extend_from_slice(body);
    let mut p = b"PAR2\0PKT".to_vec();
    p.extend_from_slice(&((32 + tail.len()) as u64).to_le_bytes());
    p.extend_from_slice(&md5(&tail));
    p.extend_from_slice(&tail);
    p
}

/// The index file and one volume per entry of `blocks` (named
/// `<name>.volNN+MM.par2`), protecting `data` named `name`.
fn par2_files(name: &str, data: &[u8], blocks: &[u32]) -> Vec<(String, Vec<u8>)> {
    let hash_16k = infinidysk_par2::hash_16k(data);
    let mut id_in = hash_16k.to_vec();
    id_in.extend_from_slice(&(data.len() as u64).to_le_bytes());
    id_in.extend_from_slice(name.as_bytes());
    let file_id = md5(&id_in);
    let mut main = (SLICE as u64).to_le_bytes().to_vec();
    main.extend_from_slice(&1u32.to_le_bytes());
    main.extend_from_slice(&file_id);
    let set = md5(&main);
    let mut desc = file_id.to_vec();
    desc.extend_from_slice(&md5(data));
    desc.extend_from_slice(&hash_16k);
    desc.extend_from_slice(&(data.len() as u64).to_le_bytes());
    desc.extend_from_slice(name.as_bytes());
    while !desc.len().is_multiple_of(4) {
        desc.push(0);
    }
    let mut ifsc = file_id.to_vec();
    for chunk in data.chunks(SLICE) {
        let c = infinidysk_par2::Slice::checksum(SLICE as u64, chunk).unwrap();
        ifsc.extend_from_slice(&c.md5);
        ifsc.extend_from_slice(&c.crc32.to_le_bytes());
    }
    let mut meta = packet(&set, b"PAR 2.0\0Main\0\0\0\0", &main);
    meta.extend(packet(&set, b"PAR 2.0\0FileDesc", &desc));
    meta.extend(packet(&set, b"PAR 2.0\0IFSC\0\0\0\0", &ifsc));

    let gf = Gf::new();
    let slices: Vec<Vec<u8>> = data
        .chunks(SLICE)
        .map(|c| {
            let mut s = c.to_vec();
            s.resize(SLICE, 0);
            s
        })
        .collect();
    let constants = gf.constants(slices.len());
    let mut out = vec![(format!("{name}.par2"), meta.clone())];
    let mut exponent = 0u32;
    for &count in blocks {
        let mut vol = meta.clone();
        let first = exponent;
        for _ in 0..count {
            let mut words = vec![0u16; SLICE / 2];
            for (s, c) in slices.iter().zip(&constants) {
                let f = gf.pow(*c, exponent);
                for (w, pair) in words.iter_mut().zip(s.as_chunks::<2>().0) {
                    *w ^= gf.mul(f, u16::from_le_bytes([pair[0], pair[1]]));
                }
            }
            let mut body = exponent.to_le_bytes().to_vec();
            for w in words {
                body.extend_from_slice(&w.to_le_bytes());
            }
            vol.extend(packet(&set, b"PAR 2.0\0RecvSlic", &body));
            exponent += 1;
        }
        out.push((format!("{name}.vol{first:02}+{count:02}.par2"), vol));
    }
    out
}

#[test]
fn the_test_encoder_makes_a_set_the_decoder_reads() {
    let data: Vec<u8> = (0..LEN as u32).map(|i| (i * 7 % 253) as u8).collect();
    let files = par2_files("x.mkv", &data, &[1, 2]);
    let mut reader = Reader::default();
    for (_, bytes) in &files {
        reader.push(bytes);
        reader.end_volume();
    }
    let set = reader.sets()[0];
    let rs = reader.repair_set(set).unwrap();
    assert_eq!(rs.sources()[0].file.length, LEN as u64);
    assert_eq!(rs.recovery().len(), 3);
    let missing = [3usize, 11];
    let mut repair = Repair::new(
        SLICE,
        rs.inputs().unwrap(),
        &missing,
        rs.recovery(),
        WORKSPACE_BYTES,
        || false,
    )
    .unwrap();
    for (i, chunk) in data.chunks(SLICE).enumerate() {
        if !missing.contains(&i) {
            repair.feed(i, chunk, || false).unwrap();
        }
    }
    let got = repair.finish(|| false).unwrap();
    assert_eq!(got[0].data, &data[3 * SLICE..4 * SLICE]);
    assert_eq!(got[1].data, &data[11 * SLICE..12 * SLICE]);
}

#[test]
fn volume_names_group_and_count_blocks() {
    assert_eq!(base_name("A.B.par2"), "a.b");
    assert_eq!(base_name("A.B.vol03+04.PAR2"), "a.b");
    assert_eq!(base_name("A.vol.par2"), "a.vol");
    assert_eq!(blocks_of("03+04"), Some(4));
    assert_eq!(blocks_of("x+04"), None);
}

// ---- fixture ----

struct Env {
    db: dbtest::TestDb,
    catalog: Arc<crate::catalog::Store>,
    health: UsenetHealth,
    server: Server,
    job: String,
    data: Vec<u8>,
    layout: String,
    name: String,
    file_id: String,
    client_id: String,
    settings: ClientSettings,
    video: Vec<String>,
    peak: Option<Arc<std::sync::atomic::AtomicUsize>>,
    _root: tempfile::TempDir,
}

struct Setup<'a> {
    job: &'a str,
    blocks: &'a [u32],
    /// Video articles the server does not serve.
    missing: &'a [usize],
    /// PAR2 files (index 1.. in post order) whose articles are all gone.
    gone_par2: &'a [usize],
    repair: RepairSetting,
    /// The port the client uses; `None`: the fake server's.
    port: Option<u16>,
    connections: u32,
    /// Puts a request-counting proxy in front of the server.
    count: bool,
}

impl<'a> Setup<'a> {
    fn new(job: &'a str) -> Setup<'a> {
        Setup {
            job,
            blocks: &[1, 2],
            missing: GONE,
            gone_par2: &[],
            repair: RepairSetting::On,
            port: None,
            connections: 4,
            count: false,
        }
    }
}

fn client(port: u16, repair: RepairSetting, connections: u32) -> ClientSettings {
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
        on_unhealthy: Some(OnUnhealthy::Remove),
        on_import_failure: None,
        redownload_failed: None,
        repair: Some(repair),
        tags: Vec::new(),
        fast_start: Default::default(),
    }
}

fn segments(p: &Posted) -> Vec<Par2Segment> {
    p.articles
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let payload = ARTICLE.min(p.len - i * ARTICLE);
            Par2Segment {
                id: a.message_id.clone(),
                bytes: nzb_bytes(payload) as u32,
                size: Some(payload as u32),
            }
        })
        .collect()
}

fn layout_of(video: &Posted) -> String {
    let items = video
        .articles
        .iter()
        .enumerate()
        .map(|(i, a)| Segment {
            id: a.message_id.clone(),
            size: ARTICLE.min(video.len - i * ARTICLE) as u32,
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

/// A film with one Usenet stream file whose release kept a PAR2 set, a
/// fake server that lacks `missing`, and the checker. The file's row
/// already has one miss, so the next check is the second.
async fn env(setup: Setup<'_>) -> Env {
    let folder: &'static tempfile::TempDir = Box::leak(Box::new(tempfile::tempdir().unwrap()));
    engine_usenet::configure(folder.path().to_path_buf());
    let job = setup.job;
    let data: Vec<u8> = (0..LEN as u64)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    let name = format!("{TITLE}.mkv");
    let mut files = vec![posted(&format!("{job}v"), &name, &data, 1_700_000_100)];
    for (i, (n, bytes)) in par2_files(&name, &data, setup.blocks)
        .into_iter()
        .enumerate()
    {
        files.push(posted(&format!("{job}p{i}"), &n, &bytes, 1_700_000_000));
    }
    let mut served: Vec<Article> = Vec::new();
    for (fi, f) in files.iter().enumerate() {
        for (i, a) in f.articles.iter().enumerate() {
            if (fi == 0 && setup.missing.contains(&i)) || setup.gone_par2.contains(&fi) {
                continue;
            }
            served.push(a.clone());
        }
    }
    let nntp = LoopbackServer::start(served).await.unwrap();
    let nntp: &'static LoopbackServer = Box::leak(Box::new(nntp));
    let mut peak = None;
    let mut port = setup.port.unwrap_or(nntp.addr().port());
    if setup.count {
        let proxy = counting_proxy(nntp.addr(), StdDuration::from_millis(2)).await;
        port = proxy.addr.port();
        peak = Some(proxy.peak);
    }

    let db = dbtest::open_test_db().await;
    let settings = client(port, setup.repair, setup.connections);
    let secret = Secret::new("");
    let stored = ClientStore::new(db.db().clone())
        .create_client("u0", &settings, &secret, Timestamp::now())
        .await
        .unwrap();
    let server = Server::of(&settings.connection(&secret));

    let catalog = Arc::new(crate::catalog::Store::new(db.db().clone()));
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

    let layout = layout_of(&files[0]);
    let rel = format!("The Movie (2021)/{TITLE}{}", stream::MARKER_EXTENSION);
    let marker = root.path().join(&rel);
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    let body = Marker::Usenet {
        server: server.key(),
        layout: layout.clone(),
        size: LEN as u64,
        name: name.clone(),
        job: Some(job.into()),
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

    let release = UsenetRelease {
        posted_at: Some(1_700_000_000_000),
        par2: files[1..]
            .iter()
            .map(|p| Par2Volume {
                name: p.name.clone(),
                size: Some(p.len as u64),
                segments: segments(p),
            })
            .collect(),
        files: vec![DataFile {
            name: name.clone(),
            segments: segments(&files[0]),
        }],
    };
    UsenetReleases::new(db.db().clone())
        .save(job, None, TITLE, &release, Timestamp::now())
        .await
        .unwrap();

    let health = UsenetHealth::new(
        db.db().clone(),
        Arc::clone(&catalog),
        None,
        &crate::platform::background::Background::new(),
    );
    health.seed(Timestamp::now().0).await.unwrap();
    db.db()
        .query("UPDATE usenet_health SET state = 'suspect', misses = 1 WHERE file_id = ?")
        .bind(file.id.as_str())
        .execute(db.db())
        .await
        .unwrap();
    Env {
        db,
        catalog,
        health,
        server,
        job: job.into(),
        data,
        layout,
        name,
        file_id: file.id,
        client_id: stored.id,
        settings,
        video: files[0]
            .articles
            .iter()
            .map(|a| a.message_id.clone())
            .collect(),
        peak,
        _root: root,
    }
}

impl Env {
    async fn state(&self) -> Option<String> {
        self.db
            .db()
            .query("SELECT state FROM usenet_health WHERE file_id = ?")
            .bind(self.file_id.as_str())
            .fetch_optional(self.db.db())
            .await
            .unwrap()
            .map(|r| r.get("state").unwrap())
    }

    async fn events(&self, kind: &str) -> Vec<serde_json::Value> {
        self.db
            .db()
            .query("SELECT data FROM title_history WHERE event = ?")
            .bind(kind)
            .fetch_all(self.db.db())
            .await
            .unwrap()
            .iter()
            .map(|r| serde_json::from_str(&r.get::<String>("data").unwrap()).unwrap())
            .collect()
    }

    async fn patch_rows(&self) -> i64 {
        self.db
            .db()
            .query("SELECT COUNT(*) AS n FROM usenet_patches WHERE job_id = ?")
            .bind(self.job.as_str())
            .fetch_one(self.db.db())
            .await
            .unwrap()
            .get("n")
            .unwrap()
    }

    async fn removed(&self) -> bool {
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

    fn patch_dir(&self) -> std::path::PathBuf {
        engine_usenet::patches_dir()
            .unwrap()
            .join(engine_usenet::safe(&self.job))
    }

    /// The second miss: checks (the file is `repairing`), then waits for
    /// the repair and answers the state.
    async fn check_and_wait(&self) -> Option<String> {
        let h = self.health.check(&self.file_id).await.unwrap().unwrap();
        assert_eq!(h.state, state::REPAIRING);
        tokio::time::timeout(
            StdDuration::from_secs(120),
            self.health.repairs().wait(&self.file_id),
        )
        .await
        .expect("the repair ends");
        let state = self.state().await;
        if state.as_deref() == Some(state::REPAIRING) {
            let error: Option<String> = self
                .db
                .db()
                .query("SELECT last_error FROM usenet_health WHERE file_id = ?")
                .bind(self.file_id.as_str())
                .fetch_one(self.db.db())
                .await
                .unwrap()
                .get("last_error")
                .unwrap();
            eprintln!("still repairing: {error:?}");
        }
        state
    }

    async fn read_all(&self, engine: &UsenetEngine) -> Vec<u8> {
        let mut reader = engine
            .open_marker(&self.layout, &self.name, Some(&self.job))
            .unwrap();
        let mut buf = Vec::new();
        reader.read_to_end(&mut buf).await.unwrap();
        buf
    }
}

// ---- repair ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_missing_articles_are_repaired_and_read_byte_exact_also_after_a_restart() {
    let _serial = SERIAL.lock().await;
    let e = env(Setup::new("rp1")).await;
    assert_eq!(e.check_and_wait().await.as_deref(), Some(state::REPAIRED));
    assert!(!e.removed().await);
    assert!(e.events(event::HEALTH_CHECK_FAILED).await.is_empty());
    let repaired = e.events(event::HEALTH_CHECK_REPAIRED).await;
    assert_eq!(repaired.len(), 1, "{repaired:?}");
    assert_eq!(repaired[0]["segments"], 2);
    assert_eq!(repaired[0]["reason"], "Repaired from PAR2, 2 segments");
    assert_eq!(e.patch_rows().await, 2);
    for &n in GONE {
        assert!(engine_usenet::patched(&e.video[n]));
    }

    let engine = engine_usenet::engine(&e.server).await.unwrap();
    assert!(e.read_all(&engine).await == e.data, "the read differs");

    // A restart: the served patches are gone from memory, a new engine
    // and checker run on the same database and data folder.
    engine_usenet::forget_patches(&e.job);
    assert!(!engine_usenet::patched(&e.video[GONE[0]]));
    let folder = engine_usenet::patches_dir().unwrap();
    let fresh = UsenetEngine::start(&e.server, folder.parent().unwrap().to_path_buf())
        .await
        .unwrap();
    assert!(
        e.read_all(&fresh).await == e.data,
        "the read after a restart differs"
    );
    engine_usenet::forget_patches(&e.job);
    let health = UsenetHealth::new(
        e.db.db().clone(),
        Arc::clone(&e.catalog),
        None,
        &crate::platform::background::Background::new(),
    );
    let h = health.check(&e.file_id).await.unwrap().unwrap();
    assert_eq!(h.state, state::REPAIRED);
    assert!(!e.health.repairs().pending(&e.file_id));
    assert_eq!(e.events(event::HEALTH_CHECK_REPAIRED).await.len(), 1);
    assert_eq!(e.patch_rows().await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn too_few_blocks_run_the_action() {
    let _serial = SERIAL.lock().await;
    let e = env(Setup {
        blocks: &[1],
        ..Setup::new("rp2")
    })
    .await;
    assert_eq!(e.check_and_wait().await, None, "the row went with the file");
    assert!(e.removed().await);
    let failed = e.events(event::HEALTH_CHECK_FAILED).await;
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0]["missing"], 2);
    assert_eq!(failed[0]["action"], "remove");
    assert!(e.events(event::HEALTH_CHECK_REPAIRED).await.is_empty());
    assert_eq!(e.patch_rows().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_gone_recovery_volume_runs_the_action() {
    let _serial = SERIAL.lock().await;
    // The names promise 3 blocks, but the 2-block volume is gone.
    let e = env(Setup {
        gone_par2: &[3],
        ..Setup::new("rp3")
    })
    .await;
    assert_eq!(e.check_and_wait().await, None);
    assert!(e.removed().await);
    assert_eq!(e.events(event::HEALTH_CHECK_FAILED).await.len(), 1);
    assert_eq!(e.patch_rows().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unreachable_provider_keeps_the_repair_for_later() {
    let _serial = SERIAL.lock().await;
    let e = env(Setup::new("rp4")).await;
    // Hold the repair, then point the client at a closed port.
    let held = e.health.repairs().run.lock().await;
    let h = e.health.check(&e.file_id).await.unwrap().unwrap();
    assert_eq!(h.state, state::REPAIRING);
    let mut moved = e.settings.clone();
    moved.port = crate::mock::http::closed_port().await;
    ClientStore::new(e.db.db().clone())
        .update_client(&e.client_id, &moved, None, Timestamp::now())
        .await
        .unwrap();
    drop(held);
    tokio::time::timeout(
        StdDuration::from_secs(120),
        e.health.repairs().wait(&e.file_id),
    )
    .await
    .expect("the repair ends");
    assert_eq!(e.state().await.as_deref(), Some(state::REPAIRING));
    let row =
        e.db.db()
            .query("SELECT last_error, next_check_at FROM usenet_health WHERE file_id = ?")
            .bind(e.file_id.as_str())
            .fetch_one(e.db.db())
            .await
            .unwrap();
    let error: Option<String> = row.get("last_error").unwrap();
    let error = error.expect("an error");
    assert!(!error.contains("127.0.0.1"), "{error}");
    let next: i64 = row.get("next_check_at").unwrap();
    assert!(next > Timestamp::now().0 + 25 * 60_000, "due again later");
    assert!(!e.removed().await);
    assert!(e.events(event::HEALTH_CHECK_FAILED).await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repair_off_runs_the_action() {
    let _serial = SERIAL.lock().await;
    let e = env(Setup {
        repair: RepairSetting::Off,
        ..Setup::new("rp5")
    })
    .await;
    assert_eq!(e.health.check(&e.file_id).await.unwrap(), None);
    assert!(!e.health.repairs().pending(&e.file_id));
    assert!(e.removed().await);
    assert_eq!(e.events(event::HEALTH_CHECK_FAILED).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repair_keeps_at_most_ten_requests_in_flight() {
    let _serial = SERIAL.lock().await;
    // 20 connections × 4 pipelined: the pool alone would allow 80.
    let e = env(Setup {
        connections: 20,
        count: true,
        ..Setup::new("rp6")
    })
    .await;
    assert_eq!(e.check_and_wait().await.as_deref(), Some(state::REPAIRED));
    let peak = e.peak.as_ref().unwrap().load(Ordering::SeqCst);
    assert!((2..=MAX_IN_FLIGHT).contains(&peak), "peak {peak}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repair_waits_while_a_stream_is_open() {
    let _serial = SERIAL.lock().await;
    let e = env(Setup::new("rp7")).await;
    let open = engine_usenet::engine(&e.server).await.unwrap().activity();
    let h = e.health.check(&e.file_id).await.unwrap().unwrap();
    assert_eq!(h.state, state::REPAIRING);
    tokio::time::sleep(StdDuration::from_millis(1500)).await;
    assert!(e.health.repairs().pending(&e.file_id));
    assert_eq!(e.state().await.as_deref(), Some(state::REPAIRING));
    assert!(!e.patch_dir().exists());
    drop(open);
    tokio::time::timeout(
        StdDuration::from_secs(120),
        e.health.repairs().wait(&e.file_id),
    )
    .await
    .expect("the repair ends");
    assert_eq!(e.state().await.as_deref(), Some(state::REPAIRED));
}

/// Adds a second client with a provider of its own, whose engine does not
/// run yet.
async fn second_provider(e: &Env, enabled: bool) -> Server {
    let nntp = LoopbackServer::start(Vec::new()).await.unwrap();
    let nntp: &'static LoopbackServer = Box::leak(Box::new(nntp));
    let settings = ClientSettings {
        name: "Usenet B".into(),
        enabled,
        ..client(nntp.addr().port(), RepairSetting::On, 2)
    };
    let secret = Secret::new("");
    ClientStore::new(e.db.db().clone())
        .create_client("u1", &settings, &secret, Timestamp::now())
        .await
        .unwrap();
    Server::of(&settings.connection(&secret))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repair_waits_for_a_stream_on_an_engine_that_started_after_it() {
    let _serial = SERIAL.lock().await;
    let e = env(Setup::new("rp7b")).await;
    let other = second_provider(&e, true).await;
    let own = engine_usenet::engine(&e.server).await.unwrap().activity();
    let h = e.health.check(&e.file_id).await.unwrap().unwrap();
    assert_eq!(h.state, state::REPAIRING);
    // The repair waits for the first stream. The other provider's engine
    // starts only now, and its stream holds the repair after the first ends.
    assert!(engine_usenet::running(&other.key()).await.is_none());
    let late = engine_usenet::engine(&other).await.unwrap().activity();
    drop(own);
    tokio::time::sleep(StdDuration::from_millis(1500)).await;
    assert!(e.health.repairs().pending(&e.file_id));
    assert_eq!(e.state().await.as_deref(), Some(state::REPAIRING));
    assert!(!e.patch_dir().exists());
    drop(late);
    tokio::time::timeout(
        StdDuration::from_secs(120),
        e.health.repairs().wait(&e.file_id),
    )
    .await
    .expect("the repair ends");
    assert_eq!(e.state().await.as_deref(), Some(state::REPAIRED));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn patches_go_with_the_file() {
    let _serial = SERIAL.lock().await;
    let e = env(Setup::new("rp8")).await;
    assert_eq!(e.check_and_wait().await.as_deref(), Some(state::REPAIRED));
    assert!(e.patch_dir().join(engine_usenet::PATCH_LIST).exists());
    assert_eq!(e.patch_rows().await, 2);
    e.db.db()
        .query("UPDATE video_files SET removed_at = ? WHERE id = ?")
        .bind(Timestamp::now().0)
        .bind(e.file_id.as_str())
        .execute(e.db.db())
        .await
        .unwrap();
    e.health.seed(Timestamp::now().0).await.unwrap();
    assert_eq!(e.patch_rows().await, 0);
    assert!(!e.patch_dir().exists());
    assert!(!engine_usenet::patched(&e.video[GONE[0]]));
}

#[tokio::test]
async fn two_repair_queues_do_not_share_state() {
    let background = crate::platform::background::Background::new();
    let a = Arc::new(Repairs::new(background.clone()));
    let b = Arc::new(Repairs::new(background.clone()));
    let (go, hold) = tokio::sync::oneshot::channel::<()>();
    assert!(a.spawn("f", move |_| async move {
        let _ = hold.await;
    }));
    assert!(a.pending("f"));
    assert!(!b.pending("f"), "the other service's queue");
    let (ran, done) = tokio::sync::oneshot::channel::<()>();
    assert!(b.spawn("f", move |_| async move {
        let _ = ran.send(());
    }));
    tokio::time::timeout(StdDuration::from_secs(5), done)
        .await
        .expect("the other service's repair does not wait for this one")
        .unwrap();
    let _ = go.send(());
    a.wait("f").await;
    assert!(!a.pending("f"));
    background.close(StdDuration::from_secs(5)).await;
}
