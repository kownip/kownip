//! Adapter tests against a local fake HTTP server, plus the path mapping and
//! info hash helpers.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http::{Method, StatusCode};

use super::*;
use crate::mock::http::{ok, FakeHttp as Fake, Reply, Seen};

trait Connect {
    fn connection(&self, secret: &str) -> Connection;
}

impl Connect for Fake {
    fn connection(&self, secret: &str) -> Connection {
        Connection {
            host: "127.0.0.1".into(),
            port: self.port,
            tls: false,
            url_base: String::new(),
            username: "admin".into(),
            secret: secret.into(),
            category: String::new(),
            ..Connection::default()
        }
    }
}

// --- SABnzbd ---------------------------------------------------------------

const SAB_KEY: &str = "sabkey";

fn sab_responder(seen: &Seen) -> Reply {
    if seen.path != "/api" {
        return (StatusCode::NOT_FOUND, vec![], "no".into());
    }
    if seen.q("mode") != "version" && seen.q("apikey") != SAB_KEY {
        return ok(r#"{"status": false, "error": "API Key Incorrect"}"#);
    }
    match (seen.q("mode"), seen.q("name")) {
        ("version", _) => ok(r#"{"version": "4.5.1"}"#),
        ("get_config", _) => ok(r#"{"config": {
            "misc": {"complete_dir": "/downloads/complete", "download_dir": "/downloads/incomplete"},
            "categories": [{"name": "*", "dir": ""}, {"name": "kownip", "dir": "kownip"}]
        }}"#),
        ("addurl", _) | ("addfile", _) => ok(r#"{"status": true, "nzo_ids": ["SABnzbd_nzo_abc"]}"#),
        ("queue", "delete") | ("history", "delete") => ok(r#"{"status": true}"#),
        ("queue", _) => ok(r#"{"queue": {"paused": false, "slots": [
            {"nzo_id": "SABnzbd_nzo_1", "filename": "The.Movie.2021.1080p.WEB-DL-GRP", "cat": "kownip",
             "status": "Downloading", "mb": "1024.00", "mbleft": "512.00", "timeleft": "0:10:00"},
            {"nzo_id": "SABnzbd_nzo_2", "filename": "Waiting", "cat": "kownip",
             "status": "Queued", "mb": "100", "mbleft": "100", "timeleft": "0:00:00"},
            {"nzo_id": "SABnzbd_nzo_3", "filename": "Held", "cat": "kownip",
             "status": "Paused", "mb": 10, "mbleft": 10},
            {"nzo_id": "SABnzbd_nzo_x", "filename": "Not ours", "cat": "tv",
             "status": "Downloading", "mb": "1", "mbleft": "1"}
        ]}}"#),
        ("history", _) => ok(r#"{"history": {"slots": [
            {"nzo_id": "SABnzbd_nzo_4", "name": "Done.Movie", "category": "kownip", "status": "Completed",
             "bytes": 2147483648, "storage": "/downloads/complete/kownip/Done.Movie", "fail_message": ""},
            {"nzo_id": "SABnzbd_nzo_5", "name": "Broken.Movie", "category": "kownip", "status": "Failed",
             "bytes": 1000, "storage": null, "fail_message": "Unpacking failed, archive requires a password"},
            {"nzo_id": "SABnzbd_nzo_6", "name": "Unpacking.Movie", "category": "kownip",
             "status": "Extracting", "bytes": 5000, "storage": ""}
        ]}}"#),
        _ => ok(r#"{"status": false, "error": "not implemented"}"#),
    }
}

#[tokio::test]
async fn sabnzbd_test_reads_version_and_category_folder() {
    let fake = Fake::start(sab_responder).await;
    let sab = build(ClientKind::Sabnzbd, fake.connection(SAB_KEY), http_client());
    let status = sab.test().await.unwrap();
    assert_eq!(status.version, "4.5.1");
    assert_eq!(status.output_dirs, ["/downloads/complete/kownip"]);
    let seen = fake.seen();
    assert_eq!(seen[1].q("mode"), "get_config");
    assert_eq!(seen[1].q("output"), "json");
}

#[tokio::test]
async fn sabnzbd_refuses_a_wrong_key() {
    let fake = Fake::start(sab_responder).await;
    let sab = build(ClientKind::Sabnzbd, fake.connection("wrong"), http_client());
    assert_eq!(sab.test().await, Err(Error::Auth));
    assert_eq!(sab.items().await, Err(Error::Auth));
}

#[tokio::test]
async fn sabnzbd_old_text_errors_are_read() {
    let fake = Fake::start(|_| ok("error: API Key Required\n")).await;
    let sab = build(ClientKind::Sabnzbd, fake.connection(SAB_KEY), http_client());
    assert_eq!(sab.items().await, Err(Error::Auth));
    let fake = Fake::start(|_| ok("error: queue is broken")).await;
    let sab = build(ClientKind::Sabnzbd, fake.connection(SAB_KEY), http_client());
    assert_eq!(
        sab.items().await,
        Err(Error::Refused("queue is broken".into()))
    );
}

#[tokio::test]
async fn sabnzbd_adds_a_url_and_a_file() {
    let fake = Fake::start(sab_responder).await;
    let mut connection = fake.connection(SAB_KEY);
    connection.category = "films".into();
    let sab = build(ClientKind::Sabnzbd, connection, http_client());
    let id = sab
        .add(&Grab {
            name: "The.Movie.2021".into(),
            source: GrabSource::Url("https://indexer.example/get?id=1&apikey=x".into()),
            info_hash: None,
        })
        .await
        .unwrap();
    assert_eq!(id, "SABnzbd_nzo_abc");
    let id = sab
        .add(&Grab {
            name: "The.Movie.2021".into(),
            source: GrabSource::File {
                file_name: "The.Movie.2021.nzb".into(),
                bytes: b"<nzb>data</nzb>".to_vec(),
            },
            info_hash: None,
        })
        .await
        .unwrap();
    assert_eq!(id, "SABnzbd_nzo_abc");
    let err = sab
        .add(&Grab {
            name: "x".into(),
            source: GrabSource::Magnet("magnet:?xt=urn:btih:x".into()),
            info_hash: None,
        })
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Refused(_)));

    let seen = fake.seen();
    assert_eq!(seen.len(), 2, "the magnet never reached the server");
    let url = &seen[0];
    assert_eq!(url.method, Method::GET);
    assert_eq!(url.q("mode"), "addurl");
    assert_eq!(url.q("name"), "https://indexer.example/get?id=1&apikey=x");
    assert_eq!(url.q("nzbname"), "The.Movie.2021");
    assert_eq!(url.q("cat"), "films");
    let file = &seen[1];
    assert_eq!(file.method, Method::POST);
    assert_eq!(file.q("mode"), "addfile");
    assert_eq!(file.q("cat"), "films");
    let body = file.body_text();
    assert!(
        body.contains("name=\"name\"; filename=\"The.Movie.2021.nzb\""),
        "{body}"
    );
    assert!(body.contains("<nzb>data</nzb>"));
}

#[tokio::test]
async fn sabnzbd_add_without_an_id_is_refused() {
    let fake = Fake::start(|_| ok(r#"{"status": true, "nzo_ids": []}"#)).await;
    let sab = build(ClientKind::Sabnzbd, fake.connection(SAB_KEY), http_client());
    let grab = Grab {
        name: "x".into(),
        source: GrabSource::Url("https://x/y.nzb".into()),
        info_hash: None,
    };
    assert!(matches!(sab.add(&grab).await, Err(Error::Refused(_))));
}

#[tokio::test]
async fn sabnzbd_items_map_queue_and_history() {
    let fake = Fake::start(sab_responder).await;
    let sab = build(ClientKind::Sabnzbd, fake.connection(SAB_KEY), http_client());
    let items = sab.items().await.unwrap();
    let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "SABnzbd_nzo_1",
            "SABnzbd_nzo_2",
            "SABnzbd_nzo_3",
            "SABnzbd_nzo_4",
            "SABnzbd_nzo_5",
            "SABnzbd_nzo_6"
        ],
        "the item in another category is left out"
    );
    let active = &items[0];
    assert_eq!(active.status, ItemStatus::Downloading);
    assert_eq!(active.total_bytes, Some(1024 * 1024 * 1024));
    assert_eq!(active.remaining_bytes, Some(512 * 1024 * 1024));
    assert_eq!(active.eta, Some(Duration::from_secs(600)));
    assert_eq!(items[1].status, ItemStatus::Queued);
    assert_eq!(items[1].eta, None);
    assert_eq!(items[2].status, ItemStatus::Paused);
    let done = &items[3];
    assert_eq!(done.status, ItemStatus::Completed);
    assert_eq!(
        done.output_path.as_deref(),
        Some("/downloads/complete/kownip/Done.Movie")
    );
    assert_eq!(done.total_bytes, Some(2_147_483_648));
    assert_eq!(done.remaining_bytes, Some(0));
    let failed = &items[4];
    assert_eq!(failed.status, ItemStatus::Failed);
    assert_eq!(
        failed.message.as_deref(),
        Some("Unpacking failed, archive requires a password")
    );
    assert_eq!(failed.output_path, None);
    assert_eq!(items[5].status, ItemStatus::Downloading, "post-processing");
    assert_eq!(items[5].output_path, None, "an empty storage is no path");

    let seen = fake.seen();
    assert_eq!(seen[0].q("mode"), "queue");
    assert_eq!(seen[0].q("cat"), "kownip");
    assert_eq!(seen[1].q("mode"), "history");
    assert_eq!(seen[1].q("cat"), "kownip");
}

#[tokio::test]
async fn sabnzbd_paused_queue_pauses_every_item() {
    let fake = Fake::start(|seen| match seen.q("mode") {
        "queue" => ok(r#"{"queue": {"paused": true, "slots": [
            {"nzo_id": "a", "filename": "A", "cat": "kownip", "status": "Downloading", "mb": "1", "mbleft": "1"},
            {"nzo_id": "b", "filename": "B", "cat": "kownip", "status": "Queued", "mb": "1", "mbleft": "1"}
        ]}}"#),
        _ => ok(r#"{"history": {"slots": []}}"#),
    })
    .await;
    let sab = build(ClientKind::Sabnzbd, fake.connection(SAB_KEY), http_client());
    let items = sab.items().await.unwrap();
    assert!(items.iter().all(|i| i.status == ItemStatus::Paused));
}

#[tokio::test]
async fn sabnzbd_remove_deletes_from_queue_and_history() {
    let fake = Fake::start(sab_responder).await;
    let sab = build(ClientKind::Sabnzbd, fake.connection(SAB_KEY), http_client());
    sab.remove("SABnzbd_nzo_4", true).await.unwrap();
    let seen = fake.seen();
    assert_eq!(seen.len(), 2);
    for (s, mode) in seen.iter().zip(["queue", "history"]) {
        assert_eq!(s.q("mode"), mode);
        assert_eq!(s.q("name"), "delete");
        assert_eq!(s.q("value"), "SABnzbd_nzo_4");
        assert_eq!(s.q("del_files"), "1");
    }
}

#[tokio::test]
async fn sabnzbd_bad_answers_and_http_errors() {
    let fake = Fake::start(|_| ok("<html>login</html>")).await;
    let sab = build(ClientKind::Sabnzbd, fake.connection(SAB_KEY), http_client());
    assert!(matches!(sab.test().await, Err(Error::Answer(_))));

    let fake = Fake::start(|_| (StatusCode::INTERNAL_SERVER_ERROR, vec![], String::new())).await;
    let sab = build(ClientKind::Sabnzbd, fake.connection(SAB_KEY), http_client());
    assert_eq!(sab.test().await, Err(Error::Http(500)));

    let mut connection = fake.connection(SAB_KEY);
    connection.url_base = "/sabnzbd/".into();
    let fake = Fake::start(sab_responder).await;
    connection.port = fake.port;
    let sab = build(ClientKind::Sabnzbd, connection, http_client());
    assert_eq!(sab.test().await, Err(Error::Http(404)));
    assert_eq!(fake.seen()[0].path, "/sabnzbd/api", "the URL base is used");
}

#[tokio::test]
async fn an_unreachable_client_is_a_connect_error() {
    let port = crate::mock::http::closed_port().await;
    let connection = Connection {
        host: "127.0.0.1".into(),
        port,
        tls: false,
        url_base: String::new(),
        username: String::new(),
        secret: "secret-key-123".into(),
        category: String::new(),
        ..Connection::default()
    };
    let err = build(ClientKind::Sabnzbd, connection, http_client())
        .test()
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Connect(_)), "{err:?}");
    assert!(
        !err.to_string().contains("secret-key-123"),
        "the key must not leak: {err}"
    );
}

// --- qBittorrent -----------------------------------------------------------

const QB_PASS: &str = "qbpass";
const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

fn qb_responder(sid: &'static str) -> impl Fn(&Seen) -> Reply + Send + Sync {
    move |seen: &Seen| {
        if seen.path == "/api/v2/auth/login" {
            let body = seen.body_text();
            return if body.contains(&format!("password={QB_PASS}"))
                && body.contains("username=admin")
            {
                (
                    StatusCode::OK,
                    vec![("set-cookie", format!("SID={sid}; HttpOnly; path=/"))],
                    "Ok.".into(),
                )
            } else {
                ok("Fails.")
            };
        }
        let cookie = seen
            .headers
            .get("cookie")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if cookie != format!("SID={sid}") {
            return (StatusCode::FORBIDDEN, vec![], "Forbidden".into());
        }
        match seen.path.as_str() {
            "/api/v2/app/version" => ok("v5.0.2"),
            "/api/v2/app/preferences" => ok(r#"{"save_path": "/downloads/"}"#),
            "/api/v2/torrents/categories" => ok(r#"{"tv": {"name": "tv", "savePath": "/tv"}}"#),
            "/api/v2/torrents/createCategory" => ok(""),
            "/api/v2/torrents/add" => ok("Ok."),
            "/api/v2/torrents/delete" => ok(""),
            // qBittorrent 5 names; version 4 answers 404 to them.
            "/api/v2/torrents/stop" | "/api/v2/torrents/start" => ok(""),
            "/api/v2/torrents/info" => ok(format!(
                r#"[
                {{"hash": "{}", "name": "The.Movie.2021.2160p", "category": "kownip", "state": "downloading",
                  "total_size": 1000, "amount_left": 400, "eta": 120, "save_path": "/downloads/",
                  "content_path": "/downloads/The.Movie.2021.2160p"}},
                {{"hash": "b", "name": "Seeding", "category": "kownip", "state": "stalledUP",
                  "size": 50, "amount_left": 0, "eta": 8640000, "save_path": "/downloads"}},
                {{"hash": "c", "name": "Stopped", "category": "kownip", "state": "stoppedUP",
                  "total_size": 5, "amount_left": 0, "eta": 0, "content_path": "/downloads/Stopped"}},
                {{"hash": "d", "name": "Stalled", "category": "kownip", "state": "stalledDL"}},
                {{"hash": "e", "name": "Meta", "category": "kownip", "state": "metaDL"}},
                {{"hash": "f", "name": "Held", "category": "kownip", "state": "pausedDL"}},
                {{"hash": "g", "name": "Broken", "category": "kownip", "state": "error"}},
                {{"hash": "h", "name": "Other", "category": "kownip-tv", "state": "downloading"}}
                ]"#,
                HASH.to_uppercase()
            )),
            _ => (StatusCode::NOT_FOUND, vec![], String::new()),
        }
    }
}

#[tokio::test]
async fn qbittorrent_test_signs_in_creates_the_category_and_reads_folders() {
    let fake = Fake::start(qb_responder("s1")).await;
    let qb = build(
        ClientKind::Qbittorrent,
        fake.connection(QB_PASS),
        http_client(),
    );
    let status = qb.test().await.unwrap();
    assert_eq!(status.version, "v5.0.2");
    assert_eq!(status.output_dirs, ["/downloads/"]);
    let paths: Vec<String> = fake.seen().iter().map(|s| s.path.clone()).collect();
    assert_eq!(
        paths,
        [
            "/api/v2/auth/login",
            "/api/v2/app/version",
            "/api/v2/torrents/categories",
            "/api/v2/torrents/createCategory",
            "/api/v2/app/preferences"
        ]
    );
    let create = &fake.seen()[3];
    assert!(create.body_text().contains("category=kownip"));
    assert!(create.headers.get("referer").is_some());
}

#[tokio::test]
async fn qbittorrent_refuses_a_wrong_password() {
    let fake = Fake::start(qb_responder("s1")).await;
    let qb = build(
        ClientKind::Qbittorrent,
        fake.connection("nope"),
        http_client(),
    );
    assert_eq!(qb.test().await, Err(Error::Auth));
    let fake = Fake::start(|_| (StatusCode::FORBIDDEN, vec![], String::new())).await;
    let qb = build(
        ClientKind::Qbittorrent,
        fake.connection(QB_PASS),
        http_client(),
    );
    assert_eq!(qb.test().await, Err(Error::Auth), "a banned address");
}

#[tokio::test]
async fn qbittorrent_signs_in_again_when_the_session_ends() {
    // The first session's cookie is refused; the second sign-in works.
    let calls = Arc::new(Mutex::new(0u32));
    let counter = Arc::clone(&calls);
    let fake = Fake::start(move |seen| {
        if seen.path == "/api/v2/auth/login" {
            let mut n = counter.lock().unwrap();
            *n += 1;
            return (
                StatusCode::OK,
                vec![("set-cookie", format!("SID=s{n}; path=/"))],
                "Ok.".into(),
            );
        }
        let cookie = seen.headers.get("cookie").and_then(|v| v.to_str().ok());
        if cookie == Some("SID=s2") {
            ok("")
        } else {
            (StatusCode::FORBIDDEN, vec![], String::new())
        }
    })
    .await;
    let qb = build(
        ClientKind::Qbittorrent,
        fake.connection(QB_PASS),
        http_client(),
    );
    qb.remove(HASH, false).await.unwrap();
    assert_eq!(*calls.lock().unwrap(), 2);
    let paths: Vec<String> = fake.seen().iter().map(|s| s.path.clone()).collect();
    assert_eq!(
        paths,
        [
            "/api/v2/auth/login",
            "/api/v2/torrents/delete",
            "/api/v2/auth/login",
            "/api/v2/torrents/delete"
        ]
    );
}

#[tokio::test]
async fn qbittorrent_adds_magnets_urls_and_files() {
    let fake = Fake::start(qb_responder("s1")).await;
    let qb = build(
        ClientKind::Qbittorrent,
        fake.connection(QB_PASS),
        http_client(),
    );

    let magnet = format!("magnet:?xt=urn:btih:{}&dn=The.Movie", HASH.to_uppercase());
    let id = qb
        .add(&Grab {
            name: "The.Movie".into(),
            source: GrabSource::Magnet(magnet.clone()),
            info_hash: None,
        })
        .await
        .unwrap();
    assert_eq!(id, HASH);

    let id = qb
        .add(&Grab {
            name: "The.Movie".into(),
            source: GrabSource::Url("https://tracker.example/dl/1.torrent".into()),
            info_hash: Some(HASH.to_uppercase()),
        })
        .await
        .unwrap();
    assert_eq!(id, HASH);

    let torrent = b"d8:announce3:url4:infod4:name4:file6:lengthi5eee".to_vec();
    let id = qb
        .add(&Grab {
            name: "The.Movie".into(),
            source: GrabSource::File {
                file_name: "The.Movie.torrent".into(),
                bytes: torrent.clone(),
            },
            info_hash: None,
        })
        .await
        .unwrap();
    assert_eq!(id, info_hash_of_file(&torrent).unwrap());

    let err = qb
        .add(&Grab {
            name: "x".into(),
            source: GrabSource::Url("https://tracker.example/dl/2.torrent".into()),
            info_hash: None,
        })
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Refused(_)), "no hash, no add");

    let adds: Vec<Seen> = fake
        .seen()
        .into_iter()
        .filter(|s| s.path == "/api/v2/torrents/add")
        .collect();
    assert_eq!(adds.len(), 3);
    assert!(adds[0].body_text().contains(&magnet));
    assert!(adds[0].body_text().contains("kownip"));
    assert!(adds[1]
        .body_text()
        .contains("https://tracker.example/dl/1.torrent"));
    let file = adds[2].body_text();
    assert!(
        file.contains("name=\"torrents\"; filename=\"The.Movie.torrent\""),
        "{file}"
    );
}

#[tokio::test]
async fn qbittorrent_add_failure_is_refused() {
    let fake = Fake::start(|seen| {
        if seen.path.ends_with("login") {
            ok("Ok.")
        } else {
            ok("Fails.")
        }
    })
    .await;
    let qb = build(
        ClientKind::Qbittorrent,
        fake.connection(QB_PASS),
        http_client(),
    );
    let grab = Grab {
        name: "x".into(),
        source: GrabSource::Magnet(format!("magnet:?xt=urn:btih:{HASH}")),
        info_hash: None,
    };
    assert!(matches!(qb.add(&grab).await, Err(Error::Refused(_))));
    // No cookie came back (an address that needs no sign-in): no Cookie header.
    assert!(fake.seen()[1].headers.get("cookie").is_none());
}

#[tokio::test]
async fn qbittorrent_items_map_states() {
    let fake = Fake::start(qb_responder("s1")).await;
    let qb = build(
        ClientKind::Qbittorrent,
        fake.connection(QB_PASS),
        http_client(),
    );
    let items = qb.items().await.unwrap();
    assert_eq!(items.len(), 7, "the other category is left out");
    let by_id: HashMap<&str, &DownloadItem> = items.iter().map(|i| (i.id.as_str(), i)).collect();

    let active = by_id[HASH];
    assert_eq!(active.status, ItemStatus::Downloading);
    assert_eq!(active.total_bytes, Some(1000));
    assert_eq!(active.remaining_bytes, Some(400));
    assert_eq!(active.eta, Some(Duration::from_secs(120)));
    assert_eq!(
        active.output_path.as_deref(),
        Some("/downloads/The.Movie.2021.2160p")
    );

    let seeding = by_id["b"];
    assert_eq!(seeding.status, ItemStatus::Completed);
    assert!(seeding.seeding);
    assert_eq!(seeding.eta, None, "8640000 means unknown");
    assert_eq!(seeding.total_bytes, Some(50));
    assert_eq!(seeding.output_path.as_deref(), Some("/downloads/Seeding"));

    assert_eq!(by_id["c"].status, ItemStatus::Completed);
    assert!(!by_id["c"].seeding);
    assert_eq!(by_id["d"].status, ItemStatus::Warning);
    assert!(by_id["d"].message.is_some());
    assert_eq!(by_id["e"].status, ItemStatus::Queued);
    assert_eq!(by_id["f"].status, ItemStatus::Paused);
    assert_eq!(by_id["g"].status, ItemStatus::Warning);

    let info = fake
        .seen()
        .into_iter()
        .find(|s| s.path == "/api/v2/torrents/info")
        .unwrap();
    assert_eq!(info.q("category"), "kownip");
}

#[tokio::test]
async fn qbittorrent_remove_sends_the_hash() {
    let fake = Fake::start(qb_responder("s1")).await;
    let qb = build(
        ClientKind::Qbittorrent,
        fake.connection(QB_PASS),
        http_client(),
    );
    qb.remove(&HASH.to_uppercase(), true).await.unwrap();
    let delete = fake.seen().pop().unwrap();
    assert_eq!(delete.path, "/api/v2/torrents/delete");
    let body = delete.body_text();
    assert!(body.contains(&format!("hashes={HASH}")), "{body}");
    assert!(body.contains("deleteFiles=true"), "{body}");
}

#[tokio::test]
async fn qbittorrent_5_stops_and_starts() {
    let fake = Fake::start(qb_responder("s1")).await;
    let qb = build(
        ClientKind::Qbittorrent,
        fake.connection(QB_PASS),
        http_client(),
    );
    qb.pause(&HASH.to_uppercase()).await.unwrap();
    let stop = fake.seen().pop().unwrap();
    assert_eq!(stop.method, Method::POST);
    assert_eq!(stop.path, "/api/v2/torrents/stop");
    assert_eq!(stop.body_text(), format!("hashes={HASH}"));
    qb.resume(HASH).await.unwrap();
    let start = fake.seen().pop().unwrap();
    assert_eq!(start.path, "/api/v2/torrents/start");
    assert_eq!(start.body_text(), format!("hashes={HASH}"));
}

#[tokio::test]
async fn qbittorrent_4_pauses_and_resumes() {
    let v5 = qb_responder("s1");
    let fake = Fake::start(move |seen: &Seen| match seen.path.as_str() {
        "/api/v2/torrents/stop" | "/api/v2/torrents/start" => {
            (StatusCode::NOT_FOUND, vec![], String::new())
        }
        "/api/v2/torrents/pause" | "/api/v2/torrents/resume" => ok(""),
        _ => v5(seen),
    })
    .await;
    let qb = build(
        ClientKind::Qbittorrent,
        fake.connection(QB_PASS),
        http_client(),
    );
    qb.pause(HASH).await.unwrap();
    let paths: Vec<String> = fake.seen().into_iter().map(|s| s.path).collect();
    assert!(
        paths.ends_with(&[
            "/api/v2/torrents/stop".into(),
            "/api/v2/torrents/pause".into()
        ]),
        "{paths:?}"
    );
    assert_eq!(
        fake.seen().pop().unwrap().body_text(),
        format!("hashes={HASH}")
    );
    qb.resume(HASH).await.unwrap();
    let paths: Vec<String> = fake.seen().into_iter().map(|s| s.path).collect();
    assert!(
        paths.ends_with(&[
            "/api/v2/torrents/start".into(),
            "/api/v2/torrents/resume".into()
        ]),
        "{paths:?}"
    );

    // Another HTTP error is not a reason to try the old name.
    let fake = Fake::start(move |seen: &Seen| match seen.path.as_str() {
        "/api/v2/auth/login" => (
            StatusCode::OK,
            vec![("set-cookie", "SID=s1; path=/".into())],
            "Ok.".into(),
        ),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, vec![], String::new()),
    })
    .await;
    let qb = build(
        ClientKind::Qbittorrent,
        fake.connection(QB_PASS),
        http_client(),
    );
    assert_eq!(qb.pause(HASH).await, Err(Error::Http(500)));
    assert_eq!(fake.seen().len(), 2, "sign-in and stop only");
}

#[tokio::test]
async fn sabnzbd_pauses_and_resumes_a_job() {
    let fake = Fake::start(|seen: &Seen| match (seen.q("mode"), seen.q("name")) {
        ("queue", "pause") | ("queue", "resume") => {
            ok(r#"{"status": true, "nzo_ids": ["SABnzbd_nzo_1"]}"#)
        }
        _ => ok(r#"{"status": false, "error": "not implemented"}"#),
    })
    .await;
    let sab = build(ClientKind::Sabnzbd, fake.connection(SAB_KEY), http_client());
    sab.pause("SABnzbd_nzo_1").await.unwrap();
    sab.resume("SABnzbd_nzo_1").await.unwrap();
    let seen = fake.seen();
    assert_eq!(seen.len(), 2);
    for (s, name) in seen.iter().zip(["pause", "resume"]) {
        assert_eq!(s.path, "/api");
        assert_eq!(s.q("mode"), "queue");
        assert_eq!(s.q("name"), name);
        assert_eq!(s.q("value"), "SABnzbd_nzo_1");
        assert_eq!(s.q("apikey"), SAB_KEY);
    }
}

#[tokio::test]
async fn blackholes_and_the_usenet_engine_cannot_pause() {
    for kind in [
        ClientKind::UsenetBlackhole,
        ClientKind::TorrentBlackhole,
        ClientKind::BuiltinUsenet,
    ] {
        assert!(!kind.can_pause(), "{kind:?}");
        let client = build(kind, Connection::default(), http_client());
        assert!(
            matches!(client.pause("x").await, Err(Error::Unsupported(_))),
            "{kind:?}"
        );
        assert!(
            matches!(client.resume("x").await, Err(Error::Unsupported(_))),
            "{kind:?}"
        );
    }
    for kind in [
        ClientKind::Sabnzbd,
        ClientKind::Nzbget,
        ClientKind::Qbittorrent,
        ClientKind::Transmission,
        ClientKind::Deluge,
        ClientKind::BuiltinTorrent,
    ] {
        assert!(kind.can_pause(), "{kind:?}");
    }
}

// --- helpers ---------------------------------------------------------------

#[test]
fn kinds_round_trip() {
    for kind in ClientKind::ALL {
        assert_eq!(ClientKind::from_key(kind.key()), Some(kind));
    }
    assert_eq!(ClientKind::from_key("rtorrent"), None);
    assert_eq!(
        ClientKind::Sabnzbd.protocol(),
        crate::release::Protocol::Usenet
    );
    assert_eq!(
        ClientKind::Qbittorrent.protocol(),
        crate::release::Protocol::Torrent
    );
}

#[test]
fn base_url_and_category() {
    let mut c = Connection {
        host: "sab.lan".into(),
        port: 8080,
        tls: false,
        url_base: String::new(),
        username: String::new(),
        secret: Secret::default(),
        category: " ".into(),
        ..Connection::default()
    };
    assert_eq!(c.base_url(), "http://sab.lan:8080");
    assert_eq!(c.category(), "kownip");
    c.tls = true;
    c.url_base = "/sabnzbd/".into();
    assert_eq!(c.base_url(), "https://sab.lan:8080/sabnzbd");
    c.host = "::1".into();
    c.url_base = "x".into();
    assert_eq!(c.base_url(), "https://[::1]:8080/x");
    c.category = "films".into();
    assert_eq!(c.category(), "films");
}

#[test]
fn grab_source_debug_hides_links() {
    let url = GrabSource::Url("https://x/get?apikey=secret".into());
    assert_eq!(format!("{url:?}"), "Url([redacted])");
    let file = GrabSource::File {
        file_name: "a.nzb".into(),
        bytes: vec![1, 2, 3],
    };
    assert_eq!(format!("{file:?}"), "File(\"a.nzb\", 3 bytes)");
}

fn mapping(host: &str, remote: &str, local: &str) -> RemotePathMapping {
    RemotePathMapping {
        host: host.into(),
        remote_path: remote.into(),
        local_path: local.into(),
    }
}

#[test]
fn path_mapping_picks_the_longest_folder_for_the_host() {
    let maps = [
        mapping("sab.lan", "/downloads", "/mnt/dl"),
        mapping("sab.lan", "/downloads/complete/", "/mnt/done/"),
        mapping("other", "/downloads/complete", "/elsewhere"),
    ];
    assert_eq!(
        map_path(&maps, "SAB.lan", "/downloads/complete/Movie/a.mkv"),
        "/mnt/done/Movie/a.mkv"
    );
    assert_eq!(
        map_path(&maps, "sab.lan", "/downloads/incomplete/x"),
        "/mnt/dl/incomplete/x"
    );
    assert_eq!(
        map_path(&maps, "sab.lan", "/downloads/complete"),
        "/mnt/done"
    );
    assert_eq!(
        map_path(&maps, "sab.lan", "/downloads/complete/"),
        "/mnt/done"
    );
    assert_eq!(
        map_path(&maps, "sab.lan", "/downloadsX/a"),
        "/downloadsX/a",
        "whole folder names only"
    );
    assert_eq!(
        map_path(&maps, "nas", "/downloads/a"),
        "/downloads/a",
        "no host match"
    );
    assert_eq!(map_path(&[], "sab.lan", "/a"), "/a");
}

#[test]
fn path_mapping_handles_windows_and_root() {
    let maps = [
        mapping("win", "D:\\Downloads\\", "/mnt/win"),
        mapping("root", "/", "/srv/root"),
        mapping("tolinux", "/data", "Z:\\data"),
    ];
    assert_eq!(
        map_path(&maps, "win", "d:\\downloads\\Movie\\a.mkv"),
        "/mnt/win/Movie/a.mkv"
    );
    assert_eq!(map_path(&maps, "root", "/x/y"), "/srv/root/x/y");
    assert_eq!(map_path(&maps, "tolinux", "/data/a/b"), "Z:\\data\\a\\b");
}

#[test]
fn info_hash_of_a_torrent_file() {
    // The info dictionary is `d4:name4:file6:lengthi5ee`.
    let torrent = b"d8:announce3:url4:infod4:name4:file6:lengthi5eee";
    let want = {
        use sha1::{Digest, Sha1};
        hex::encode(Sha1::digest(b"d4:name4:file6:lengthi5ee"))
    };
    assert_eq!(info_hash_of_file(torrent).as_deref(), Some(want.as_str()));
    // Nested lists before the info key are skipped.
    let nested = b"d13:announce-listll3:urlee4:infod4:name4:file6:lengthi5eee";
    assert_eq!(info_hash_of_file(nested).as_deref(), Some(want.as_str()));
    for bad in [
        &b""[..],
        b"le",
        b"d8:announce3:urle",
        b"d4:infoi5ee",
        b"d4:infod4:name",
        b"d99:x",
    ] {
        assert_eq!(
            info_hash_of_file(bad),
            None,
            "{:?}",
            String::from_utf8_lossy(bad)
        );
    }
}

#[test]
fn info_hash_of_a_magnet_link() {
    assert_eq!(
        info_hash_of_magnet(&format!("magnet:?dn=x&xt=urn:btih:{}", HASH.to_uppercase()))
            .as_deref(),
        Some(HASH)
    );
    assert_eq!(
        info_hash_of_magnet(&format!("magnet:?xt=urn%3Abtih%3A{HASH}")).as_deref(),
        Some(HASH)
    );
    // Base32 of 20 zero bytes is 32 'A's.
    assert_eq!(
        info_hash_of_magnet(&format!("magnet:?xt=urn:btih:{}", "A".repeat(32))).as_deref(),
        Some("0000000000000000000000000000000000000000")
    );
    assert_eq!(info_hash_of_magnet("magnet:?xt=urn:btih:short"), None);
    assert_eq!(info_hash_of_magnet("https://x"), None);
}
