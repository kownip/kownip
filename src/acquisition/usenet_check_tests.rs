//! The full article check and the `usenet-check` command, against
//! InfiniDysk's loopback NNTP server.

use infinidysk_testkit::LoopbackServer;

use super::usenet_check::{check, nzb_segments, run, Command, Input, Verdict};
use crate::acquisition::clients::model::ClientSettings;
use crate::acquisition::clients::store::Store;
use crate::download::engine_usenet::{client_for, Server};
use crate::download::usenet_testkit::{release, UNSAMPLED, VIDEO_SEGMENTS};
use moss_platform::db::dbtest;
use moss_platform::secrets::Secret;
use moss_platform::timestamp::Timestamp;

fn server(port: u16) -> Server {
    Server {
        host: "127.0.0.1".into(),
        port,
        tls: false,
        username: String::new(),
        password: String::new(),
        connections: 4,
        fast_start: Default::default(),
    }
}

#[test]
fn the_nzb_segments_are_the_playable_files_only() {
    let r = release("ns");
    let ids = nzb_segments(&r.nzb).unwrap();
    assert_eq!(ids.len(), VIDEO_SEGMENTS, "no PAR2 segments");
    assert_eq!(ids[0], r.video_id(0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_check_finds_a_healthy_and_a_broken_post() {
    let r = release("ck");
    let ids = nzb_segments(&r.nzb).unwrap();
    let healthy = LoopbackServer::start(r.served(&[])).await.unwrap();
    let client = client_for(&server(healthy.addr().port())).unwrap();
    let report = check(&client, &ids, 16, true).await;
    assert_eq!(report.verdict, Verdict::Healthy);
    assert_eq!(
        (report.segments, report.checked),
        (VIDEO_SEGMENTS, VIDEO_SEGMENTS)
    );
    assert_eq!(report.missing, 0);

    let broken = LoopbackServer::start(r.served(&[UNSAMPLED, 120]))
        .await
        .unwrap();
    let client = client_for(&server(broken.addr().port())).unwrap();
    let report = check(&client, &ids, 16, false).await;
    assert_eq!(report.verdict, Verdict::Missing);
    assert_eq!(report.missing, 2);
    assert_eq!(report.checked, VIDEO_SEGMENTS);
    let mut gone = report.missing_ids.clone();
    gone.sort();
    assert_eq!(gone, vec![r.video_id(120), r.video_id(UNSAMPLED)]);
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
fn the_command_line_needs_one_input_and_a_db() {
    let parse = |a: &[&str]| Command::parse(a.iter().map(|s| s.to_string()));
    assert!(parse(&["a.nzb"]).is_err(), "no --db");
    assert!(parse(&["--db", "m.db"]).is_err(), "no input");
    assert!(parse(&["a.nzb", "--file", "f", "--db", "m.db"]).is_err());
    assert!(parse(&["a.nzb", "--db", "m.db", "--connections", "0"]).is_err());
    let cmd = parse(&["--file=f1", "--db=m.db", "--all"]).unwrap();
    assert_eq!(cmd.input, Input::File("f1".into()));
    assert_eq!(cmd.connections, 20);
    assert!(cmd.all);
}
