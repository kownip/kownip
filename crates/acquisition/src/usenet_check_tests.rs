//! The full article check and the `usenet-check` command, against
//! InfiniDysk's loopback NNTP server.

use infinidysk_testkit::LoopbackServer;

use super::usenet_check::{run, Command, Input, Verdict};
use crate::clients::model::ClientSettings;
use crate::clients::store::Store;
use moss_download::usenet_testkit::{release, UNSAMPLED};
use moss_platform::db::dbtest;
use moss_platform::secrets::Secret;
use moss_platform::timestamp::Timestamp;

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
