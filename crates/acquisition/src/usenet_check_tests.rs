//! The full article check and the `usenet-check` command, against
//! the loopback NNTP server.

use super::usenet_check::{
    execute, run, run_bench, BenchOptions, Command, CommandReport, Input, Verdict,
};
use crate::clients::model::ClientSettings;
use crate::clients::store::Store;
use moss_download::usenet_testkit::{plain_layout, release, LoopbackServer, ARTICLE, UNSAMPLED};
use moss_platform::db::dbtest;
use moss_platform::secrets::Secret;
use moss_platform::timestamp::Timestamp;
use moss_vodengine::storage::stream::Marker;

fn test_usenet_settings(
    host: &str,
    port: u16,
    username: &str,
    connections: Option<u32>,
) -> ClientSettings {
    ClientSettings {
        name: "Usenet".into(),
        kind: "usenet".into(),
        host: host.into(),
        port,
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
        on_demand: true,
        seed_ratio: None,
        seed_minutes: None,
        connections,
        verify: None,
        on_unhealthy: None,
        on_import_failure: None,
        redownload_failed: None,
        repair: None,
        tags: Vec::new(),
        fast_start: Default::default(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_command_reports_on_an_nzb_with_the_configured_client() {
    let r = release("cm");
    let nntp = LoopbackServer::start(r.served(&[UNSAMPLED])).await.unwrap();
    let db = dbtest::open_test_db().await;
    let settings = ClientSettings {
        name: "Usenet".into(),
        kind: "usenet".into(),
        host: "127.0.0.1".into(),
        port: nntp.addr().port(),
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
        connections: Some(8),
        verify: None,
        on_unhealthy: None,
        on_import_failure: None,
        redownload_failed: None,
        repair: None,
        tags: Vec::new(),
        fast_start: Default::default(),
    };
    Store::new(db.db().clone())
        .create_client("u0", &settings, &Secret::new(""), Timestamp::now())
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("post.nzb");
    std::fs::write(&path, &r.nzb).unwrap();
    let cmd = Command::parse(
        [path.to_str().unwrap(), "--db", "x.db", "--connections", "2"].map(String::from),
    )
    .unwrap();
    assert_eq!(cmd.input, Input::Nzb(path.clone()));
    assert_eq!(cmd.connections, 2);
    let report = run(&cmd, db.db()).await.unwrap();
    assert_eq!(report.verdict, Verdict::Missing);
    assert_eq!(report.missing_ids, vec![r.video_id(UNSAMPLED)]);
    assert!(nntp.peak_connections() <= 2, "{}", nntp.peak_connections());
    // The JSON holds no provider details.
    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains("127.0.0.1"), "{json}");

    let healthy = LoopbackServer::start(r.served(&[])).await.unwrap();
    let mut settings = settings;
    settings.port = healthy.addr().port();
    Store::new(db.db().clone())
        .update_client("u0", &settings, None, Timestamp::now())
        .await
        .unwrap();
    let report = run(&cmd, db.db()).await.unwrap();
    assert_eq!(report.verdict, Verdict::Healthy, "{report:?}");
}

#[test]
fn parses_check_and_bench_cli_arguments_and_rejects_invalid_combinations() {
    let check_cmd = Command::parse(
        [
            "--file",
            "vf1",
            "--db",
            "moss.db",
            "--connections",
            "4",
            "--all",
        ]
        .map(String::from),
    )
    .unwrap();
    assert_eq!(check_cmd.input, Input::File("vf1".into()));
    assert_eq!(check_cmd.db, "moss.db");
    assert_eq!(check_cmd.connections, 4);
    assert_eq!(check_cmd.connections_override, Some(4));
    assert!(check_cmd.all);
    assert_eq!(check_cmd.bench, None);

    let bench_defaults =
        Command::parse(["--bench", "--file", "vf1", "--db", "moss.db"].map(String::from)).unwrap();
    assert_eq!(bench_defaults.input, Input::File("vf1".into()));
    assert_eq!(bench_defaults.connections_override, None);
    assert_eq!(
        bench_defaults.bench,
        Some(BenchOptions {
            seeks: 10,
            bytes: None,
            readers: 1,
            initial_ahead: None,
            max_ahead: None,
        })
    );

    let bench_custom = Command::parse(
        [
            "--bench",
            "--marker",
            "/tmp/movie.mkv.kownip-stream",
            "--db=moss.db",
            "--connections=16",
            "--seeks=0",
            "--bytes=1048576",
            "--readers=2",
            "--initial-ahead=4",
            "--max-ahead=32",
        ]
        .map(String::from),
    )
    .unwrap();
    assert_eq!(
        bench_custom.input,
        Input::Marker("/tmp/movie.mkv.kownip-stream".into())
    );
    assert_eq!(bench_custom.connections_override, Some(16));
    assert_eq!(
        bench_custom.bench,
        Some(BenchOptions {
            seeks: 0,
            bytes: Some(1_048_576),
            readers: 2,
            initial_ahead: Some(4),
            max_ahead: Some(32),
        })
    );

    let invalid_cases: &[&[&str]] = &[
        &["--bench", "post.nzb", "--db", "moss.db"],
        &["--bench", "--file", "vf1", "--db", "moss.db", "--all"],
        &[
            "--bench",
            "--file",
            "vf1",
            "--marker",
            "a.kownip-stream",
            "--db",
            "moss.db",
        ],
        &["--bench", "--db", "moss.db"],
        &["--marker", "a.kownip-stream", "--db", "moss.db"],
        &["post.nzb", "--db", "moss.db", "--seeks", "5"],
        &["post.nzb", "--db", "moss.db", "--bytes", "1024"],
        &["post.nzb", "--db", "moss.db", "--readers", "2"],
        &["post.nzb", "--db", "moss.db", "--initial-ahead", "4"],
        &["post.nzb", "--db", "moss.db", "--max-ahead", "16"],
        &[
            "--bench",
            "--file",
            "vf1",
            "--db",
            "moss.db",
            "--connections",
            "0",
        ],
        &[
            "--bench",
            "--file",
            "vf1",
            "--db",
            "moss.db",
            "--readers",
            "0",
        ],
        &[
            "--bench", "--file", "vf1", "--db", "moss.db", "--bytes", "0",
        ],
        &[
            "--bench",
            "--file",
            "vf1",
            "--db",
            "moss.db",
            "--initial-ahead",
            "0",
        ],
        &[
            "--bench",
            "--file",
            "vf1",
            "--db",
            "moss.db",
            "--max-ahead",
            "0",
        ],
        &[
            "--bench", "--file", "vf1", "--db", "moss.db", "--seeks", "-1",
        ],
        &[
            "--bench",
            "--file",
            "vf1",
            "--db",
            "moss.db",
            "--initial-ahead",
            "32",
            "--max-ahead",
            "16",
        ],
        &["--bench", "--file", "vf1"],
    ];
    for args in invalid_cases {
        let err = Command::parse(args.iter().map(|s| (*s).to_string())).unwrap_err();
        assert!(!err.is_empty(), "expected non-empty error for {args:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn benchmark_reads_catalog_file_marker_and_hides_provider_secrets() {
    let r = release("bench-file");
    let nntp = LoopbackServer::start(r.served(&[])).await.unwrap();
    let db = dbtest::open_test_db().await;
    let settings = test_usenet_settings(
        "127.0.0.1",
        nntp.addr().port(),
        "bench-sentinel-user",
        Some(8),
    );
    Store::new(db.db().clone())
        .create_client(
            "u0",
            &settings,
            &Secret::new("bench-sentinel-pass"),
            Timestamp::now(),
        )
        .await
        .unwrap();

    let lib_dir = tempfile::tempdir().unwrap();
    let rel_path = "The Movie (2021)/movie.mkv.kownip-stream";
    let marker_path = lib_dir.path().join(rel_path);
    std::fs::create_dir_all(marker_path.parent().unwrap()).unwrap();
    let video = &r.files[0];
    let layout = plain_layout(&video.articles, video.len, ARTICLE);
    let marker = Marker::Usenet {
        layout,
        size: video.len as u64,
        name: video.name.clone(),
        job: None,
    };
    std::fs::write(&marker_path, serde_json::to_string(&marker).unwrap()).unwrap();

    db.db()
        .query("INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES ('lib1', 'Movies', 'movies', ?1, 0)")
        .bind(lib_dir.path().to_str().unwrap())
        .execute(db.db())
        .await
        .unwrap();
    db.db()
        .execute("INSERT INTO movies (id, library_id, title, sort_title, added_at, updated_at) VALUES ('mv1', 'lib1', 'The Movie', 'movie', 0, 0)")
        .await
        .unwrap();
    db.db()
        .query(
            "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, version, added_at) \
             VALUES ('vf-bench', 'movie', 'mv1', 'lib1', ?1, ?2, 0, 'v1', 0)",
        )
        .bind(rel_path)
        .bind(video.len as i64)
        .execute(db.db())
        .await
        .unwrap();

    let cmd = Command::parse(
        [
            "--bench",
            "--file",
            "vf-bench",
            "--db",
            "x.db",
            "--connections",
            "4",
            "--seeks",
            "4",
        ]
        .map(String::from),
    )
    .unwrap();
    let CommandReport::Bench(report) = execute(&cmd, db.db()).await.unwrap() else {
        panic!("expected CommandReport::Bench");
    };

    assert_eq!(report.target, "file:vf-bench");
    assert_eq!(report.file_name, video.name);
    assert_eq!(report.file_size, video.len as u64);
    assert_eq!(report.connections, 4);
    assert_eq!(report.initial_ahead, 8);
    assert_eq!(report.max_ahead, 64);

    assert_eq!(report.sequential.readers, 1);
    assert_eq!(report.sequential.bytes_per_reader, video.len as u64);
    assert_eq!(report.sequential.total_bytes, video.len as u64);
    assert!(report.sequential.mb_per_s > 0.0, "{report:?}");
    assert!(report.sequential.first_byte_ms >= 0.0, "{report:?}");
    assert_eq!(report.sequential.per_reader_mb_per_s.len(), 1);

    assert_eq!(report.seek.seeks_count, 4);
    assert_eq!(report.seek.seeks.len(), 4);
    for sample in &report.seek.seeks {
        assert!(sample.offset > 0 && sample.offset < report.file_size);
        assert!(sample.first_byte_ms >= 0.0);
        assert!(sample.first_4mb_ms >= sample.first_byte_ms);
    }
    assert!(report.seek.median_first_byte_ms >= 0.0);
    assert!(report.seek.max_first_byte_ms >= report.seek.median_first_byte_ms);
    assert!(report.seek.median_first_4mb_ms >= 0.0);
    assert!(report.seek.max_first_4mb_ms >= report.seek.median_first_4mb_ms);
    assert!(nntp.peak_connections() <= 4, "{}", nntp.peak_connections());

    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains("127.0.0.1"), "{json}");
    assert!(!json.contains("bench-sentinel-user"), "{json}");
    assert!(!json.contains("bench-sentinel-pass"), "{json}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn benchmark_supports_marker_path_parallel_readers_and_window_overrides() {
    let r = release("bench-marker");
    let nntp = LoopbackServer::start(r.served(&[])).await.unwrap();
    let db = dbtest::open_test_db().await;
    let settings = test_usenet_settings(
        "127.0.0.1",
        nntp.addr().port(),
        "bench-sentinel-user",
        Some(6),
    );
    Store::new(db.db().clone())
        .create_client(
            "u0",
            &settings,
            &Secret::new("bench-sentinel-pass"),
            Timestamp::now(),
        )
        .await
        .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let marker_path = dir.path().join("secret-marker-dir/movie.mkv.kownip-stream");
    std::fs::create_dir_all(marker_path.parent().unwrap()).unwrap();
    let video = &r.files[0];
    let marker = Marker::Usenet {
        layout: plain_layout(&video.articles, video.len, ARTICLE),
        size: video.len as u64,
        name: video.name.clone(),
        job: None,
    };
    std::fs::write(&marker_path, serde_json::to_string(&marker).unwrap()).unwrap();

    let cmd = Command::parse(
        [
            "--bench",
            "--marker",
            marker_path.to_str().unwrap(),
            "--db",
            "x.db",
            "--readers",
            "2",
            "--bytes",
            "65536",
            "--seeks",
            "0",
            "--initial-ahead",
            "4",
            "--max-ahead",
            "16",
        ]
        .map(String::from),
    )
    .unwrap();
    let report = run_bench(&cmd, db.db()).await.unwrap();

    assert_eq!(report.target, "marker:movie.mkv.kownip-stream");
    assert_eq!(report.connections, 6);
    assert_eq!(report.initial_ahead, 4);
    assert_eq!(report.max_ahead, 16);
    assert_eq!(report.sequential.readers, 2);
    assert_eq!(report.sequential.bytes_per_reader, 65_536);
    assert_eq!(report.sequential.total_bytes, 2 * 65_536);
    assert_eq!(report.sequential.per_reader_mb_per_s.len(), 2);
    assert!(report.sequential.mb_per_s > 0.0, "{report:?}");
    assert_eq!(report.seek.seeks_count, 0);
    assert!(report.seek.seeks.is_empty());

    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains("127.0.0.1"), "{json}");
    assert!(!json.contains("bench-sentinel-user"), "{json}");
    assert!(!json.contains("bench-sentinel-pass"), "{json}");
    assert!(!json.contains("secret-marker-dir"), "{json}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn benchmark_errors_never_leak_provider_credentials() {
    let r = release("bench-err");
    let db = dbtest::open_test_db().await;
    let settings = test_usenet_settings(
        "sentinel-host.example.invalid",
        1,
        "sentinel-err-user",
        Some(4),
    );
    Store::new(db.db().clone())
        .create_client(
            "u0",
            &settings,
            &Secret::new("sentinel-err-pass"),
            Timestamp::now(),
        )
        .await
        .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let marker_path = dir.path().join("movie.mkv.kownip-stream");
    let video = &r.files[0];
    let marker = Marker::Usenet {
        layout: plain_layout(&video.articles, video.len, ARTICLE),
        size: video.len as u64,
        name: video.name.clone(),
        job: None,
    };
    std::fs::write(&marker_path, serde_json::to_string(&marker).unwrap()).unwrap();

    let cmd = Command::parse(
        [
            "--bench",
            "--marker",
            marker_path.to_str().unwrap(),
            "--db",
            "x.db",
            "--bytes",
            "1024",
            "--seeks",
            "0",
        ]
        .map(String::from),
    )
    .unwrap();
    let err = run_bench(&cmd, db.db()).await.unwrap_err();
    assert!(!err.contains("sentinel-host.example.invalid"), "{err}");
    assert!(!err.contains("sentinel-err-user"), "{err}");
    assert!(!err.contains("sentinel-err-pass"), "{err}");
}
