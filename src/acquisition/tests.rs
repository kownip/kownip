//! Search tests against fake Newznab and Torznab feeds.

use std::sync::{Arc, Mutex};

use serde_json::json;

use super::search::*;
use crate::acquisition::clients::model::IndexerSettings;
use crate::acquisition::clients::store::Store as IndexerStore;
use crate::admin::quality::store::Store as QualityStore;
use crate::indexer::Query;
use crate::mock::http::{closed_port, ok, FakeHttp, Seen};
use crate::platform::db::dbtest;
use crate::platform::secrets::Secret;
use crate::release::{Blocked, Profile, Protocol};
use crate::timestamp::Timestamp;

const GIB: u64 = 1 << 30;

const CAPS: &str = r#"<caps><limits max="100"/><searching>
  <search available="yes" supportedParams="q"/>
  <movie-search available="yes" supportedParams="q,imdbid,tmdbid"/>
  <tv-search available="yes" supportedParams="q,tvdbid,season,ep"/>
</searching></caps>"#;

fn item(title: &str, size: u64, extra: &str) -> String {
    format!(
        r#"<item><title>{title}</title><guid>{title}</guid>
        <link>https://feed.example/get/{title}</link>
        <pubDate>Tue, 14 Nov 2023 22:13:20 +0000</pubDate>
        <newznab:attr name="size" value="{size}"/>{extra}</item>"#
    )
}

fn feed(items: &[String]) -> String {
    format!(
        r#"<rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel>{}</channel></rss>"#,
        items.join("")
    )
}

fn newznab(seen: &Seen) -> crate::mock::http::Reply {
    match seen.q("t") {
        "caps" => ok(CAPS),
        _ => ok(feed(&[
            item("The.Movie.2021.1080p.WEB-DL.H.264-GRP", 4 * GIB, ""),
            item("The.Movie.2021.CAM-GRP", GIB, ""),
            item("The.Movie.2021.1080p.WEB-DL.H.264-BAD", 4 * GIB, ""),
        ])),
    }
}

fn torznab(seen: &Seen) -> crate::mock::http::Reply {
    let seeders = |n: u32| format!(r#"<newznab:attr name="seeders" value="{n}"/>"#);
    match seen.q("t") {
        "caps" => ok(CAPS),
        _ => ok(feed(&[
            item(
                "The.Movie.2021.720p.WEB-DL.H.264-SEED",
                2 * GIB,
                &seeders(10),
            ),
            item(
                "The.Movie.2021.720p.WEB-DL.H.264-DEAD",
                2 * GIB,
                &seeders(0),
            ),
        ])),
    }
}

fn profile() -> Profile {
    serde_json::from_value(json!({
        "name": "HD",
        "items": [
            {"qualities": ["webdl-720p"], "allowed": true},
            {"qualities": ["webdl-1080p"], "allowed": true},
        ],
        "cutoff": 1,
        "upgrade_allowed": true,
        "formats": {"min": 0, "cutoff": 0, "min_upgrade": 1},
    }))
    .unwrap()
}

fn settings(name: &str, kind: &str, url: &str) -> IndexerSettings {
    IndexerSettings {
        name: name.into(),
        kind: kind.into(),
        base_url: url.into(),
        api_path: "/api".into(),
        categories: vec![2000],
        extra_query: String::new(),
        priority: 25,
        enable_automatic_search: true,
        enable_interactive_search: true,
        minimum_seeders: 1,
        query_limit: None,
        grab_limit: None,
        limit_period: Default::default(),
        search_pages: 3,
        // Off, so a test that changes the fake indexer between searches
        // sees the change; the cache tests turn it on.
        cache_minutes: 0,
        download_client_id: None,
        tags: Vec::new(),
        rss: true,
    }
}

struct Setup {
    searcher: Searcher,
    indexers: IndexerStore,
    _db: dbtest::TestDb,
}

async fn setup() -> Setup {
    let db = dbtest::open_test_db().await;
    let indexers = IndexerStore::new(db.db().clone());
    let quality = QualityStore::new(db.db().clone());
    quality
        .create_profile("p1", &profile(), Timestamp::now())
        .await
        .unwrap();
    Setup {
        searcher: Searcher::new(indexers.clone(), quality, crate::indexer::Outbound::new()),
        indexers,
        _db: db,
    }
}

fn movie_input() -> SearchInput {
    SearchInput {
        query: Query::Movie {
            title: "The Movie".into(),
            year: Some(2021),
            imdb_id: Some("tt0133093".into()),
            tmdb_id: Some(603),
        },
        profile_id: "p1".into(),
        runtime_minutes: Some(100.0),
        anime: false,
        interactive: true,
        refresh: false,
        held: None,
        tags: None,
        blocklist: vec![Blocked {
            title: "The.Movie.2021.1080p.WEB-DL.H.264-BAD".into(),
            info_hash: None,
        }],
    }
}

#[tokio::test]
async fn a_search_merges_judges_and_ranks_every_indexer() {
    let nzb = FakeHttp::start(newznab).await;
    let tor = FakeHttp::start(torznab).await;
    let off_calls = Arc::new(Mutex::new(0u32));
    let counter = Arc::clone(&off_calls);
    let off = FakeHttp::start(move |_| {
        *counter.lock().unwrap() += 1;
        ok(CAPS)
    })
    .await;
    let down = closed_port().await;

    let s = setup().await;
    let key = Secret::new("k");
    let now = Timestamp::now();
    s.indexers
        .create_indexer(
            "i1",
            &settings("Usenet", "newznab", &nzb.url()),
            &key,
            Some(true),
            now,
        )
        .await
        .unwrap();
    s.indexers
        .create_indexer(
            "i2",
            &settings("Tracker", "torznab", &tor.url()),
            &key,
            Some(true),
            now,
        )
        .await
        .unwrap();
    s.indexers
        .create_indexer(
            "i3",
            &settings("Down", "newznab", &format!("http://127.0.0.1:{down}")),
            &key,
            Some(true),
            now,
        )
        .await
        .unwrap();
    let mut disabled = settings("Off", "newznab", &off.url());
    disabled.enable_interactive_search = false;
    s.indexers
        .create_indexer("i4", &disabled, &key, Some(true), now)
        .await
        .unwrap();

    let outcome = s.searcher.search(&movie_input()).await.unwrap();
    assert_eq!(outcome.asked, 3, "the disabled indexer is not asked");
    assert_eq!(*off_calls.lock().unwrap(), 0);

    let names: Vec<(&str, Option<usize>)> = outcome
        .found
        .iter()
        .map(|f| (f.item.title.as_str(), f.rank))
        .collect();
    assert_eq!(
        names,
        [
            ("The.Movie.2021.1080p.WEB-DL.H.264-GRP", Some(1)),
            ("The.Movie.2021.720p.WEB-DL.H.264-SEED", Some(2)),
            // Refused ones follow in indexer order (by name: Tracker, Usenet).
            ("The.Movie.2021.720p.WEB-DL.H.264-DEAD", None),
            ("The.Movie.2021.CAM-GRP", None),
            ("The.Movie.2021.1080p.WEB-DL.H.264-BAD", None),
        ]
    );
    let codes = |title: &str| -> Vec<&str> {
        outcome
            .found
            .iter()
            .find(|f| f.item.title == title)
            .unwrap()
            .refusals
            .iter()
            .map(|r| r.code)
            .collect()
    };
    assert_eq!(codes("The.Movie.2021.CAM-GRP"), ["quality_not_allowed"]);
    assert_eq!(
        codes("The.Movie.2021.1080p.WEB-DL.H.264-BAD"),
        ["blocklisted"]
    );
    assert_eq!(
        codes("The.Movie.2021.720p.WEB-DL.H.264-DEAD"),
        [NOT_ENOUGH_SEEDERS]
    );

    let best = &outcome.found[0];
    assert_eq!(best.indexer_id, "i1");
    assert_eq!(best.protocol, Protocol::Usenet);
    assert!(best.release.age_minutes.is_some());
    assert_eq!(outcome.found[1].protocol, Protocol::Torrent);

    assert_eq!(outcome.failures.len(), 1);
    assert_eq!(outcome.failures[0].indexer_id, "i3");
    assert!(matches!(
        outcome.failures[0].error,
        crate::indexer::FetchError::Connect(_)
    ));

    // The query used the ids the caps allow, and the caps were kept.
    let search = nzb
        .seen()
        .into_iter()
        .find(|r| r.q("t") == "movie")
        .unwrap();
    assert_eq!(search.q("imdbid"), "0133093");
    assert_eq!(search.q("tmdbid"), "603");
    assert_eq!(search.q("cat"), "2000");
    assert!(s.indexers.get_indexer("i1").await.unwrap().caps.is_some());
    assert!(s.indexers.get_indexer("i3").await.unwrap().caps.is_none());

    // A second search does not ask for the caps again.
    s.searcher.search(&movie_input()).await.unwrap();
    let caps_calls = nzb.seen().iter().filter(|r| r.q("t") == "caps").count();
    assert_eq!(caps_calls, 1);
}

#[tokio::test]
async fn an_automatic_search_asks_only_automatic_indexers() {
    let nzb = FakeHttp::start(newznab).await;
    let s = setup().await;
    let mut manual_only = settings("Manual", "newznab", &nzb.url());
    manual_only.enable_automatic_search = false;
    s.indexers
        .create_indexer(
            "i1",
            &manual_only,
            &Secret::new("k"),
            Some(true),
            Timestamp::now(),
        )
        .await
        .unwrap();
    let mut input = movie_input();
    input.interactive = false;
    let outcome = s.searcher.search(&input).await.unwrap();
    assert_eq!(outcome.asked, 0);
    assert!(outcome.found.is_empty());
    assert!(nzb.seen().is_empty());
}

#[tokio::test]
async fn an_indexer_whose_key_does_not_open_is_skipped() {
    let nzb = FakeHttp::start(newznab).await;
    let s = setup().await;
    s.indexers
        .create_indexer(
            "i1",
            &settings("Usenet", "newznab", &nzb.url()),
            &Secret::new("k"),
            Some(true),
            Timestamp::now(),
        )
        .await
        .unwrap();
    // A damaged sealed value.
    s._db
        .db()
        .query("UPDATE indexers SET secret = ? WHERE id = ?")
        .bind("sealed:v1:AAAA")
        .bind("i1")
        .execute(s._db.db())
        .await
        .unwrap();
    let outcome = s.searcher.search(&movie_input()).await.unwrap();
    assert_eq!(outcome.skipped.len(), 1);
    assert_eq!(outcome.skipped[0].reason, SkipReason::SecretUnreadable);
    assert!(nzb.seen().is_empty(), "not asked with an empty key");
}

#[tokio::test]
async fn an_unknown_profile_is_refused() {
    let s = setup().await;
    let mut input = movie_input();
    input.profile_id = "missing".into();
    assert!(matches!(
        s.searcher.search(&input).await,
        Err(Error::ProfileNotFound)
    ));
}

// --- grabs -------------------------------------------------------------

mod grabs {
    use super::*;
    use crate::acquisition::clients::model::ClientSettings;
    use crate::acquisition::grab::{state, GrabError, GrabRequest, GrabStore, Grabber};
    use crate::download::info_hash_of_file;
    use http::StatusCode;

    const NZB: &str =
        r#"<?xml version="1.0"?><nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"></nzb>"#;
    const TORRENT: &[u8] = b"d8:announce3:url4:infod4:name4:file6:lengthi5eee";
    const MAGNET_HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    /// One fake that is both the indexer (`/get/...`) and the client (SABnzbd
    /// `/api`, qBittorrent `/api/v2/...`).
    fn responder(seen: &Seen) -> crate::mock::http::Reply {
        match seen.path.as_str() {
            "/get/nzb" => ok(NZB),
            "/get/html" => ok("<html>please log in</html>"),
            "/get/torrent" => (
                StatusCode::OK,
                vec![],
                String::from_utf8_lossy(TORRENT).into(),
            ),
            "/get/magnet" => (
                StatusCode::FOUND,
                vec![("location", format!("magnet:?xt=urn:btih:{MAGNET_HASH}"))],
                String::new(),
            ),
            "/get/missing" => (StatusCode::NOT_FOUND, vec![], String::new()),
            "/api" => match seen.q("mode") {
                "addfile" | "addurl" => ok(r#"{"status": true, "nzo_ids": ["SABnzbd_nzo_1"]}"#),
                _ => ok("{}"),
            },
            "/api/v2/auth/login" => ok("Ok."),
            "/api/v2/torrents/add" => {
                if seen.body_text().contains("refuse-me") {
                    ok("Fails.")
                } else {
                    ok("Ok.")
                }
            }
            _ => (StatusCode::NOT_FOUND, vec![], String::new()),
        }
    }

    fn client(name: &str, kind: &str, port: u16, priority: u8, enabled: bool) -> ClientSettings {
        ClientSettings {
            name: name.into(),
            kind: kind.into(),
            host: "127.0.0.1".into(),
            port,
            use_tls: false,
            url_base: String::new(),
            username: "admin".into(),
            category: "kownip".into(),
            priority,
            enabled,
            remove_completed: true,
            remove_failed: true,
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

    struct G {
        grabber: Grabber,
        grabs: GrabStore,
        waker: crate::acquisition::poll::PollWaker,
        fake: FakeHttp,
        _db: dbtest::TestDb,
    }

    async fn setup(clients: &[ClientSettings]) -> G {
        let fake = FakeHttp::start(responder).await;
        let db = dbtest::open_test_db().await;
        let store = IndexerStore::new(db.db().clone());
        // The indexer that lists the releases: its base URL is the fake, so
        // its grab links may reach it on loopback (`indexer::outbound`).
        store
            .create_indexer(
                "i1",
                &settings("Indexer", "newznab", &fake.url()),
                &Secret::new("key"),
                Some(true),
                Timestamp::now(),
            )
            .await
            .unwrap();
        for (n, c) in clients.iter().enumerate() {
            let mut c = c.clone();
            c.port = fake.port;
            store
                .create_client(&format!("c{n}"), &c, &Secret::new("key"), Timestamp::now())
                .await
                .unwrap();
        }
        let grabs = GrabStore::new(db.db().clone());
        let waker = crate::acquisition::poll::PollWaker::default();
        G {
            grabber: Grabber::new(store, grabs.clone(), waker.clone()),
            grabs,
            waker,
            fake,
            _db: db,
        }
    }

    fn request(g: &G, protocol: Protocol, path: Option<&str>) -> GrabRequest {
        GrabRequest {
            custom_formats: Vec::new(),
            languages: Vec::new(),
            indexer_id: Some("i1".into()),
            title: "The.Movie.2021.1080p.WEB-DL-GRP".into(),
            guid: "guid-1".into(),
            protocol,
            download_url: path.map(|p| format!("{}{p}", g.fake.url())),
            magnet_url: None,
            info_hash: None,
            size: Some(4 * GIB),
            quality: Some("webdl-1080p".into()),
            target: None,
        }
    }

    #[tokio::test]
    async fn a_grab_wakes_only_its_own_poller() {
        let g = setup(&[client("SAB", "sabnzbd", 0, 1, true)]).await;
        let other = setup(&[client("SAB", "sabnzbd", 0, 1, true)]).await;
        g.grabber
            .grab(&request(&g, Protocol::Usenet, Some("/get/nzb")))
            .await
            .unwrap();
        assert!(g.waker.take_wake(), "the grab wakes its poller");
        assert!(!other.waker.take_wake(), "another service's poller sleeps");
    }

    #[tokio::test]
    async fn a_grab_keeps_its_formats_and_languages() {
        let g = setup(&[client("SAB", "sabnzbd", 0, 1, true)]).await;
        let mut req = request(&g, Protocol::Usenet, Some("/get/nzb"));
        req.custom_formats = vec![MatchedFormat {
            name: "Remux".into(),
            score: 50,
        }];
        req.languages = vec!["English".into(), "Japanese".into()];
        let record = g.grabber.grab(&req).await.unwrap();
        assert_eq!(record.custom_formats, req.custom_formats);
        assert_eq!(record.languages, req.languages);
        let stored = g.grabs.get(&record.id).await.unwrap().unwrap();
        assert_eq!(stored, record);
    }

    #[tokio::test]
    async fn a_usenet_grab_uploads_the_nzb_to_the_first_client() {
        let g = setup(&[
            client("Second", "sabnzbd", 0, 2, true),
            client("First", "sabnzbd", 0, 1, true),
            client("Off", "sabnzbd", 0, 1, false),
            client("Torrents", "qbittorrent", 0, 1, true),
        ])
        .await;
        let record = g
            .grabber
            .grab(&request(&g, Protocol::Usenet, Some("/get/nzb")))
            .await
            .unwrap();
        assert_eq!(record.client_name, "First");
        assert_eq!(record.client_id.as_deref(), Some("c1"));
        assert_eq!(record.client_item_id, "SABnzbd_nzo_1");
        assert_eq!(record.state, state::GRABBED);
        assert_eq!(record.info_hash, None);
        let stored = g.grabs.get(&record.id).await.unwrap().unwrap();
        assert_eq!(stored, record);
        assert_eq!(g.grabs.open().await.unwrap().len(), 1);

        let add = g
            .fake
            .seen()
            .into_iter()
            .find(|s| s.q("mode") == "addfile")
            .unwrap();
        assert_eq!(add.q("cat"), "kownip");
        let body = add.body_text();
        assert!(
            body.contains("filename=\"The.Movie.2021.1080p.WEB-DL-GRP.nzb\""),
            "{body}"
        );
        assert!(body.contains("<nzb"));
    }

    #[tokio::test]
    async fn a_grab_link_reaches_the_local_network_only_on_the_indexers_base_url() {
        let g = setup(&[client("SAB", "sabnzbd", 0, 1, true)]).await;
        // On the base URL's host and port (127.0.0.1): allowed.
        g.grabber
            .grab(&request(&g, Protocol::Usenet, Some("/get/nzb")))
            .await
            .unwrap();

        // Another port on the same host: refused, nothing fetched.
        let other = FakeHttp::start(responder).await;
        let mut req = request(&g, Protocol::Usenet, None);
        req.guid = "guid-other-port".into();
        req.download_url = Some(format!("{}/get/nzb", other.url()));
        let err = g.grabber.grab(&req).await.unwrap_err();
        assert!(
            matches!(err, GrabError::Fetch(ref m) if m.contains("local network")),
            "{err:?}"
        );
        assert!(other.seen().is_empty(), "the other port saw nothing");

        // The cloud metadata address, and the fake from a grab with no
        // indexer: refused.
        let mut req = request(&g, Protocol::Usenet, None);
        req.guid = "guid-metadata".into();
        req.download_url = Some("http://169.254.169.254/latest/meta-data/".into());
        let err = g.grabber.grab(&req).await.unwrap_err();
        assert!(matches!(err, GrabError::Fetch(_)), "{err:?}");
        let mut req = request(&g, Protocol::Usenet, Some("/get/nzb"));
        req.guid = "guid-no-indexer".into();
        req.indexer_id = None;
        let err = g.grabber.grab(&req).await.unwrap_err();
        assert!(
            matches!(err, GrabError::Fetch(ref m) if m.contains("local network")),
            "{err:?}"
        );
        assert_eq!(
            g.grabs.list(10).await.unwrap().len(),
            1,
            "only the first grab"
        );
    }

    #[tokio::test]
    async fn a_torrent_grab_sends_the_file_and_keeps_its_hash() {
        let g = setup(&[client("qB", "qbittorrent", 0, 1, true)]).await;
        let record = g
            .grabber
            .grab(&request(&g, Protocol::Torrent, Some("/get/torrent")))
            .await
            .unwrap();
        let hash = info_hash_of_file(TORRENT).unwrap();
        assert_eq!(record.client_item_id, hash);
        assert_eq!(record.info_hash.as_deref(), Some(hash.as_str()));
    }

    #[tokio::test]
    async fn a_link_that_redirects_to_a_magnet_sends_the_magnet() {
        let g = setup(&[client("qB", "qbittorrent", 0, 1, true)]).await;
        let record = g
            .grabber
            .grab(&request(&g, Protocol::Torrent, Some("/get/magnet")))
            .await
            .unwrap();
        assert_eq!(record.client_item_id, MAGNET_HASH);
        let add = g
            .fake
            .seen()
            .into_iter()
            .find(|s| s.path == "/api/v2/torrents/add")
            .unwrap();
        assert!(add
            .body_text()
            .contains(&format!("magnet:?xt=urn:btih:{MAGNET_HASH}")));

        // A magnet link with no download link.
        let mut req = request(&g, Protocol::Torrent, None);
        req.magnet_url = Some(format!("magnet:?xt=urn:btih:{MAGNET_HASH}"));
        req.guid = "guid-2".into();
        let record = g.grabber.grab(&req).await.unwrap();
        assert_eq!(record.client_item_id, MAGNET_HASH);
    }

    #[tokio::test]
    async fn grabs_that_fail_are_not_recorded() {
        let g = setup(&[
            client("SAB", "sabnzbd", 0, 1, true),
            client("qB", "qbittorrent", 0, 1, true),
        ])
        .await;
        let err = g
            .grabber
            .grab(&request(&g, Protocol::Usenet, Some("/get/html")))
            .await
            .unwrap_err();
        assert!(matches!(err, GrabError::Fetch(_)), "{err:?}");
        let err = g
            .grabber
            .grab(&request(&g, Protocol::Usenet, Some("/get/missing")))
            .await
            .unwrap_err();
        assert!(
            matches!(err, GrabError::Fetch(ref m) if m.contains("404")),
            "{err:?}"
        );
        let err = g
            .grabber
            .grab(&request(&g, Protocol::Torrent, Some("/get/nzb")))
            .await
            .unwrap_err();
        assert!(
            matches!(err, GrabError::Fetch(_)),
            "an NZB is not a torrent: {err:?}"
        );

        let mut refused = request(&g, Protocol::Torrent, None);
        refused.magnet_url = Some(format!("magnet:?xt=urn:btih:{MAGNET_HASH}&dn=refuse-me"));
        let err = g.grabber.grab(&refused).await.unwrap_err();
        assert!(matches!(err, GrabError::Client(_)), "{err:?}");

        let err = g
            .grabber
            .grab(&request(&g, Protocol::Usenet, None))
            .await
            .unwrap_err();
        assert!(matches!(err, GrabError::BadRelease(_)), "{err:?}");
        assert!(g.grabs.list(10).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn two_grabs_of_one_release_at_once_make_one_grab() {
        let g = setup(&[client("SAB", "sabnzbd", 0, 1, true)]).await;
        let mut req = request(&g, Protocol::Usenet, Some("/get/nzb"));
        req.guid = "guid-concurrent".into();
        let (a, b) = tokio::join!(g.grabber.grab(&req), g.grabber.grab(&req));
        let (made, refused) = if a.is_ok() { (a, b) } else { (b, a) };
        let made = made.unwrap();
        match refused.unwrap_err() {
            GrabError::AlreadyGrabbed { grab_id } => assert_eq!(grab_id, made.id),
            e => panic!("{e:?}"),
        }
        let adds = g
            .fake
            .seen()
            .iter()
            .filter(|s| s.path == "/api" && s.q("mode") == "addfile")
            .count();
        assert_eq!(adds, 1, "one item in the client");
        assert_eq!(g.grabs.active().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn no_enabled_client_for_the_protocol_is_refused() {
        let g = setup(&[
            client("SAB", "sabnzbd", 0, 1, true),
            client("qB", "qbittorrent", 0, 1, false),
        ])
        .await;
        let err = g
            .grabber
            .grab(&request(&g, Protocol::Torrent, Some("/get/torrent")))
            .await
            .unwrap_err();
        assert!(
            matches!(err, GrabError::NoClient(Protocol::Torrent)),
            "{err:?}"
        );
        assert!(
            !g.fake.seen().iter().any(|s| s.path.starts_with("/get")),
            "nothing is fetched without a client"
        );
    }
}

// --- imports and polls ---------------------------------------------------

mod imports {
    use std::collections::HashMap;
    use std::path::Path;

    use super::*;
    use crate::acquisition::blocklist::Blocklist;
    use crate::acquisition::clients::model::{ClientSettings, MappingSettings};
    use crate::acquisition::grab::{state, GrabRecord, GrabStore};
    use crate::acquisition::import::{
        ImportError, Importer, Libraries, LibraryRoot, ScanTrigger, Target, TargetEpisode,
    };
    use crate::acquisition::poll::{Poller, LOST_AFTER};
    use crate::admin::naming::store::Store as NamingStore;
    use async_trait::async_trait;

    struct FakeLibraries(HashMap<String, LibraryRoot>);

    #[async_trait]
    impl Libraries for FakeLibraries {
        async fn library_root(&self, id: &str) -> Result<Option<LibraryRoot>, String> {
            Ok(self.0.get(id).cloned())
        }
    }

    #[derive(Default)]
    struct Scans(Mutex<Vec<String>>);

    #[async_trait]
    impl ScanTrigger for Scans {
        async fn scan(&self, library_id: &str) {
            self.0.lock().unwrap().push(library_id.to_string());
        }
    }

    struct I {
        importer: Importer,
        scans: Arc<Scans>,
        movies: tempfile::TempDir,
        shows: tempfile::TempDir,
        downloads: tempfile::TempDir,
        db: dbtest::TestDb,
    }

    async fn setup() -> I {
        let db = dbtest::open_test_db().await;
        let movies = tempfile::tempdir().unwrap();
        let shows = tempfile::tempdir().unwrap();
        let downloads = tempfile::tempdir().unwrap();
        let libraries = FakeLibraries(HashMap::from([
            (
                "lm".to_string(),
                LibraryRoot {
                    root_path: movies.path().to_str().unwrap().into(),
                    kind: "movies".into(),
                },
            ),
            (
                "ls".to_string(),
                LibraryRoot {
                    root_path: shows.path().to_str().unwrap().into(),
                    kind: "shows".into(),
                },
            ),
        ]));
        let scans = Arc::new(Scans::default());
        let importer = Importer::new(
            Arc::new(libraries),
            NamingStore::new(db.db().clone()),
            QualityStore::new(db.db().clone()),
            Some(Arc::clone(&scans) as Arc<dyn ScanTrigger>),
        );
        I {
            importer,
            scans,
            movies,
            shows,
            downloads,
            db,
        }
    }

    fn write(path: &Path, bytes: usize) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![7u8; bytes]).unwrap();
    }

    fn files_under(root: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                if e.path().is_dir() {
                    stack.push(e.path());
                } else {
                    out.push(
                        e.path()
                            .strip_prefix(root)
                            .unwrap()
                            .to_str()
                            .unwrap()
                            .to_string(),
                    );
                }
            }
        }
        out.sort();
        out
    }

    fn movie_target() -> Target {
        Target::Movie {
            title_id: None,
            library_id: "lm".into(),
            title: "The Movie".into(),
            year: Some(2021),
            imdb_id: Some("tt0133093".into()),
            tmdb_id: Some(603),
            folder: None,
            tags: Vec::new(),
            client_id: None,
        }
    }

    const MOVIE_RELEASE: &str = "The.Movie.2021.1080p.WEB-DL.H.264-GRP";

    #[tokio::test]
    async fn a_requested_folder_names_the_title_folder() {
        let i = setup().await;
        let job = i.downloads.path().join(MOVIE_RELEASE);
        write(&job.join("abc123.mkv"), 4000);
        let mut target = movie_target();
        if let Target::Movie { folder, .. } = &mut target {
            *folder = Some("My Pick".into());
        }
        i.importer
            .import(
                Some(&target),
                job.to_str().unwrap(),
                MOVIE_RELEASE,
                Protocol::Usenet,
            )
            .await
            .unwrap();
        let files = files_under(i.movies.path());
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(
            files[0].starts_with("My Pick/The Movie (2021)"),
            "{files:?}"
        );

        // A bad name stored on a request is refused at import.
        let job = i.downloads.path().join("again");
        write(&job.join("abc123.mkv"), 4000);
        if let Target::Movie { folder, .. } = &mut target {
            *folder = Some("..".into());
        }
        assert!(i
            .importer
            .import(
                Some(&target),
                job.to_str().unwrap(),
                MOVIE_RELEASE,
                Protocol::Usenet
            )
            .await
            .is_err());
    }

    #[tokio::test]
    async fn a_film_is_moved_into_its_folder_and_scanned() {
        let i = setup().await;
        let job = i.downloads.path().join(MOVIE_RELEASE);
        write(&job.join("abc123.mkv"), 4000);
        write(&job.join("Sample/sample-grp.mkv"), 100);
        write(&job.join("grp.nfo"), 10);

        let imported = i
            .importer
            .import(
                Some(&movie_target()),
                job.to_str().unwrap(),
                MOVIE_RELEASE,
                Protocol::Usenet,
            )
            .await
            .unwrap();
        let files = files_under(i.movies.path());
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(
            files[0].starts_with("The Movie (2021)/The Movie (2021)"),
            "{files:?}"
        );
        assert!(files[0].ends_with(".mkv"), "{files:?}");
        assert!(
            files[0].contains("1080p"),
            "the quality comes from the release name: {files:?}"
        );
        assert_eq!(imported.files.len(), 1);
        assert_eq!(*i.scans.0.lock().unwrap(), ["lm"]);
        assert!(
            !job.join("abc123.mkv").exists(),
            "a Usenet download is moved"
        );

        // The same file again counts as done.
        write(&job.join("abc123.mkv"), 4000);
        i.importer
            .import(
                Some(&movie_target()),
                job.to_str().unwrap(),
                MOVIE_RELEASE,
                Protocol::Torrent,
            )
            .await
            .unwrap();
        assert!(job.join("abc123.mkv").exists(), "a torrent keeps its file");

        // Another file in the way, from a release that ranks the same: it is
        // replaced (no profile here, so nothing ranks it better).
        write(&job.join("abc123.mkv"), 5000);
        let imported = i
            .importer
            .import(
                Some(&movie_target()),
                job.to_str().unwrap(),
                MOVIE_RELEASE,
                Protocol::Torrent,
            )
            .await
            .unwrap();
        assert_eq!(imported.files.len(), 1);
        assert_eq!(std::fs::metadata(&imported.files[0]).unwrap().len(), 5000);
        assert_eq!(
            files_under(i.movies.path()).len(),
            1,
            "no temporary file is left"
        );
    }

    #[test]
    fn a_grab_whose_files_were_all_kept_says_a_better_file_is_there() {
        use crate::acquisition::import::Imported;
        use crate::acquisition::poll::import_message;
        let of = |files: usize, kept: usize| Imported {
            files: vec![std::path::PathBuf::from("a"); files],
            kept: vec![std::path::PathBuf::from("b"); kept],
            library_id: "lm".into(),
        };
        assert_eq!(import_message(&of(0, 1)), "a better file is already there");
        assert_eq!(import_message(&of(2, 0)), "imported 2 file(s)");
        assert_eq!(
            import_message(&of(2, 1)),
            "imported 2 file(s); 1 left out: a better file is already there"
        );
    }

    #[tokio::test]
    async fn a_file_in_the_way_is_replaced_only_by_an_equal_or_better_release() {
        let i = setup().await;
        QualityStore::new(i.db.db().clone())
            .create_profile("p1", &profile(), Timestamp::now())
            .await
            .unwrap();
        i.db.db()
            .query(
                "INSERT INTO libraries (id, name, kind, root_path, created_at) \
                 VALUES ('lm', 'Films', 'movies', ?, 1)",
            )
            .bind(i.movies.path().to_str().unwrap())
            .execute(i.db.db())
            .await
            .unwrap();
        // A name without the quality, so every release lands on one path.
        let naming = NamingStore::new(i.db.db().clone());
        let mut config = naming.get().await.unwrap();
        config.movie_file = "{Movie Title} ({Release Year})".into();
        naming.put(&config, Timestamp::now()).await.unwrap();
        let importer = i.importer.clone().with_marks(i.db.db().clone());
        let import =
            |dir: &str, release: &'static str, bytes: usize, grab: Option<&'static str>| {
                let job = i.downloads.path().join(dir);
                write(&job.join("abc123.mkv"), bytes);
                let importer = importer.clone();
                async move {
                    importer
                        .import_grab(
                            Some(&movie_target()),
                            job.to_str().unwrap(),
                            release,
                            Protocol::Torrent,
                            grab,
                        )
                        .await
                        .unwrap()
                }
            };
        let path = i
            .movies
            .path()
            .join("The Movie (2021)/The Movie (2021).mkv");
        let size = || std::fs::metadata(&path).unwrap().len();

        let first = import("a", MOVIE_RELEASE, 4000, None).await;
        assert_eq!(first.files, std::slice::from_ref(&path));

        // A worse release (720p under a profile that ranks 1080p higher)
        // leaves the better file alone.
        let worse = import("b", "The.Movie.2021.720p.WEB-DL.H.264-GRP", 3000, None).await;
        assert!(worse.files.is_empty());
        assert_eq!(worse.kept, std::slice::from_ref(&path));
        assert_eq!(size(), 4000);

        // A proper of the same quality ranks better: it replaces the file
        // through a temporary name.
        let better = import(
            "c",
            "The.Movie.2021.1080p.WEB-DL.PROPER.H.264-GRP",
            5000,
            None,
        )
        .await;
        assert_eq!(better.files, std::slice::from_ref(&path));
        assert!(better.kept.is_empty());
        assert_eq!(size(), 5000);
        assert_eq!(
            files_under(i.movies.path()).len(),
            1,
            "no temporary file is left"
        );

        // An administrator's pick always replaces, even a worse release.
        i.db.db()
            .query(
                "INSERT INTO title_history (id, title_kind, title_id, event, grab_id, data, created_at) \
                 VALUES ('h1', 'movie', 'm1', 'grabbed', 'g_manual', '{\"manual\":true}', 1)",
            )
            .execute(i.db.db())
            .await
            .unwrap();
        let picked = import(
            "d",
            "The.Movie.2021.720p.WEB-DL.H.264-GRP",
            3000,
            Some("g_manual"),
        )
        .await;
        assert_eq!(picked.files, std::slice::from_ref(&path));
        assert_eq!(size(), 3000);
    }

    #[tokio::test]
    async fn a_season_pack_imports_the_wanted_episodes() {
        let i = setup().await;
        let job = i.downloads.path().join("The.Show.S01.720p.WEB-DL-GRP");
        write(&job.join("The.Show.S01E01.720p.WEB-DL-GRP.mkv"), 1000);
        write(&job.join("The.Show.S01E02.720p.WEB-DL-GRP.mkv"), 1000);
        write(&job.join("The.Show.S02E01.720p.WEB-DL-GRP.mkv"), 1000);
        let mut target = Target::Episode {
            title_id: None,
            library_id: "ls".into(),
            title: "The Show".into(),
            year: Some(2008),
            imdb_id: None,
            tmdb_id: None,
            tvdb_id: Some(81189),
            season: 1,
            episodes: vec![TargetEpisode {
                id: None,
                number: 2,
                season: None,
                title: "Second".into(),
                absolute: None,
                alt: None,
            }],
            folder: None,
            tags: Vec::new(),
            client_id: None,
        };
        i.importer
            .import(
                Some(&target),
                job.to_str().unwrap(),
                "The.Show.S01.720p.WEB-DL-GRP",
                Protocol::Torrent,
            )
            .await
            .unwrap();
        let files = files_under(i.shows.path());
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(
            files[0].starts_with("The Show/Season 1/The Show - S01E02 - Second"),
            "{files:?}"
        );

        // No episodes listed: the whole season (into an empty library, as
        // episode 2 is named without its title this time).
        std::fs::remove_dir_all(i.shows.path().join("The Show")).unwrap();
        if let Target::Episode { episodes, .. } = &mut target {
            episodes.clear();
        }
        i.importer
            .import(
                Some(&target),
                job.to_str().unwrap(),
                "The.Show.S01.720p.WEB-DL-GRP",
                Protocol::Torrent,
            )
            .await
            .unwrap();
        let files = files_under(i.shows.path());
        assert_eq!(files.len(), 2, "season 2 is left out: {files:?}");
        assert!(files.iter().any(|f| f.contains("S01E01")));
    }

    fn anime_target(season: u32, episodes: Vec<TargetEpisode>) -> Target {
        Target::Episode {
            title_id: None,
            library_id: "ls".into(),
            title: "Jujutsu Kaisen".into(),
            year: Some(2020),
            imdb_id: None,
            tmdb_id: None,
            tvdb_id: Some(377543),
            season,
            episodes,
            folder: None,
            tags: Vec::new(),
            client_id: None,
        }
    }

    fn tep(number: u32, title: &str, absolute: Option<u32>) -> TargetEpisode {
        TargetEpisode {
            id: None,
            number,
            season: None,
            title: title.into(),
            absolute,
            alt: None,
        }
    }

    /// Libraries whose show has specials (season 0).
    struct WithSpecials(HashMap<String, LibraryRoot>, Vec<(u32, String)>);

    #[async_trait]
    impl Libraries for WithSpecials {
        async fn library_root(&self, id: &str) -> Result<Option<LibraryRoot>, String> {
            Ok(self.0.get(id).cloned())
        }
        async fn specials(&self, _target: &Target) -> Result<Vec<(u32, String)>, String> {
            Ok(self.1.clone())
        }
    }

    #[tokio::test]
    async fn a_pack_leaves_out_extras_and_maps_half_episodes_to_specials() {
        let i = setup().await;
        let importer = Importer::new(
            Arc::new(WithSpecials(
                HashMap::from([(
                    "ls".to_string(),
                    LibraryRoot {
                        root_path: i.shows.path().to_str().unwrap().into(),
                        kind: "shows".into(),
                    },
                )]),
                vec![(1, "Recap Special".into()), (2, "Beach Episode".into())],
            )),
            NamingStore::new(i.db.db().clone()),
            QualityStore::new(i.db.db().clone()),
            None,
        );
        let job = i.downloads.path().join("[Grp] Show S01 [1080p]");
        for name in [
            "[Grp] Show - 01 [1080p].mkv",
            "[Grp] Show - 02 [1080p].mkv",
            "[Grp] Show - S01E03 - The Trailer [1080p].mkv",
            "[Grp] Show - 02.5 - Recap Special [1080p].mkv",
            "[Grp] Show - 03.5 - Something Else [1080p].mkv",
            "[Grp] Show - NCOP1 [1080p].mkv",
            "[Grp] Show - NCED [1080p].mkv",
            "[Grp] Show - NC ED2 [1080p].mkv",
            "[Grp] Show - Creditless Opening [1080p].mkv",
            "[Grp] Show - OP2 [1080p].mkv",
            "[Grp] Show - ED 1 [1080p].mkv",
            "[Grp] Show - PV01 [1080p].mkv",
            "[Grp] Show - CM2 [1080p].mkv",
            "[Grp] Show - Menu [1080p].mkv",
            "[Grp] Show - Trailer [1080p].mkv",
            "[Grp] Show - 03 Preview [1080p].mkv",
            "Extras/[Grp] Show - Interview [1080p].mkv",
            "SPs/[Grp] Show - Making Of [1080p].mkv",
        ] {
            write(&job.join(name), 1000);
        }
        let target = Target::Episode {
            title_id: None,
            library_id: "ls".into(),
            title: "Show".into(),
            year: Some(2020),
            imdb_id: None,
            tmdb_id: None,
            tvdb_id: Some(1),
            season: 1,
            episodes: vec![
                tep(1, "First", Some(1)),
                tep(2, "Second", Some(2)),
                tep(3, "Third", Some(3)),
            ],
            folder: None,
            tags: Vec::new(),
            client_id: None,
        };
        let imported = importer
            .import(
                Some(&target),
                job.to_str().unwrap(),
                "[Grp] Show S01 [1080p]",
                Protocol::Torrent,
            )
            .await
            .unwrap();
        let files = files_under(i.shows.path());
        assert_eq!(imported.files.len(), 4, "{files:?}");
        assert_eq!(files.len(), 4, "{files:?}");
        for (folder, episode, title) in [
            ("Season 1", "S01E01", "First"),
            ("Season 1", "S01E02", "Second"),
            ("Season 1", "S01E03", "Third"),
            ("Specials", "S00E01", "Recap Special"),
        ] {
            assert!(
                files
                    .iter()
                    .any(|f| f.starts_with(&format!("Show/{folder}/Show - {episode} - {title}"))),
                "{episode}: {files:?}"
            );
        }
    }

    const KAIZOKU: &str = "[Kaizoku].Jujutsu.Kaisen-03.BD.1080p.[F87A51A2]";

    #[tokio::test]
    async fn an_absolute_numbered_file_imports() {
        let i = setup().await;
        let job = i.downloads.path().join(KAIZOKU);
        write(&job.join(format!("{KAIZOKU}.mkv")), 1000);
        let target = anime_target(1, vec![tep(3, "Girl of Steel", Some(3))]);
        i.importer
            .import(
                Some(&target),
                job.to_str().unwrap(),
                KAIZOKU,
                Protocol::Torrent,
            )
            .await
            .unwrap();
        let files = files_under(i.shows.path());
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(files[0].contains("S01E03 - Girl of Steel"), "{files:?}");
    }

    #[tokio::test]
    async fn an_old_target_without_absolute_imports_a_lone_file() {
        let i = setup().await;
        let job = i.downloads.path().join(KAIZOKU);
        write(&job.join(format!("{KAIZOKU}.mkv")), 1000);
        let target = anime_target(1, vec![tep(3, "Girl of Steel", None)]);
        i.importer
            .import(
                Some(&target),
                job.to_str().unwrap(),
                KAIZOKU,
                Protocol::Torrent,
            )
            .await
            .unwrap();
        let files = files_under(i.shows.path());
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(files[0].contains("S01E03"), "{files:?}");
    }

    fn alt_tep(number: u32, alt: [u32; 2]) -> TargetEpisode {
        TargetEpisode {
            alt: Some(alt),
            ..tep(number, "", None)
        }
    }

    async fn import_one(i: &I, release: &str, target: &Target) -> Vec<String> {
        let job = i.downloads.path().join(release);
        write(&job.join(format!("{release}.mkv")), 1000);
        i.importer
            .import(
                Some(target),
                job.to_str().unwrap(),
                release,
                Protocol::Torrent,
            )
            .await
            .unwrap();
        files_under(i.shows.path())
    }

    #[tokio::test]
    async fn a_file_named_in_aired_seasons_imports_into_absolute_order() {
        // Absolute order: the release's S02E01 is the series' S01E25.
        let i = setup().await;
        let target = anime_target(1, vec![alt_tep(25, [2, 1])]);
        let files = import_one(&i, "Jujutsu.Kaisen.S02E01.1080p.WEB.H264-GRP", &target).await;
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(files[0].contains("S01E25"), "{files:?}");
    }

    #[tokio::test]
    async fn a_file_named_in_absolute_order_imports_into_aired_seasons() {
        // Seasons order: a release's S01E25 is the series' S02E01.
        let i = setup().await;
        let target = anime_target(2, vec![alt_tep(1, [1, 25])]);
        let files = import_one(&i, "Jujutsu.Kaisen.S01E25.1080p.WEB.H264-GRP", &target).await;
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(files[0].contains("S02E01"), "{files:?}");
    }

    #[tokio::test]
    async fn a_file_of_another_season_without_an_alt_place_is_not_imported() {
        let i = setup().await;
        let target = anime_target(2, vec![alt_tep(1, [1, 25])]);
        let release = "Jujutsu.Kaisen.S01E24.1080p.WEB.H264-GRP";
        let job = i.downloads.path().join(release);
        write(&job.join(format!("{release}.mkv")), 1000);
        let result = i
            .importer
            .import(
                Some(&target),
                job.to_str().unwrap(),
                release,
                Protocol::Torrent,
            )
            .await;
        assert!(
            matches!(result, Err(ImportError::NoEpisodeMatch(_))),
            "{result:?}"
        );
        assert!(files_under(i.shows.path()).is_empty());
    }

    #[tokio::test]
    async fn absolute_numbers_map_to_later_seasons() {
        let i = setup().await;
        let release = "[SubsPlease] Jujutsu Kaisen - 25 (1080p) [ABCD1234]";
        let job = i.downloads.path().join(release);
        write(&job.join(format!("{release}.mkv")), 1000);
        let target = anime_target(2, vec![tep(1, "", Some(25))]);
        i.importer
            .import(
                Some(&target),
                job.to_str().unwrap(),
                release,
                Protocol::Torrent,
            )
            .await
            .unwrap();
        let files = files_under(i.shows.path());
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(files[0].contains("S02E01"), "{files:?}");

        // A pack of two files in one job.
        for entry in std::fs::read_dir(i.shows.path()).unwrap() {
            std::fs::remove_dir_all(entry.unwrap().path()).unwrap();
        }
        let pack = "[SubsPlease] Jujutsu Kaisen - 25-26 (1080p) [BATCH]";
        let job = i.downloads.path().join(pack);
        write(
            &job.join("[SubsPlease] Jujutsu Kaisen - 25 (1080p) [ABCD1234].mkv"),
            1000,
        );
        write(
            &job.join("[SubsPlease] Jujutsu Kaisen - 26 (1080p) [ABCD1235].mkv"),
            1000,
        );
        let target = anime_target(2, vec![tep(1, "", Some(25)), tep(2, "", Some(26))]);
        i.importer
            .import(
                Some(&target),
                job.to_str().unwrap(),
                pack,
                Protocol::Torrent,
            )
            .await
            .unwrap();
        let files = files_under(i.shows.path());
        assert_eq!(files.len(), 2, "{files:?}");
        assert!(files.iter().any(|f| f.contains("S02E01")), "{files:?}");
        assert!(files.iter().any(|f| f.contains("S02E02")), "{files:?}");
    }

    #[tokio::test]
    async fn a_file_for_another_episode_says_which_file() {
        let i = setup().await;
        let release = "[Kaizoku].Jujutsu.Kaisen-04.BD.1080p.[F87A51A3]";
        let job = i.downloads.path().join(release);
        write(&job.join(format!("{release}.mkv")), 1000);
        let target = anime_target(1, vec![tep(3, "", Some(3))]);
        let err = i
            .importer
            .import(
                Some(&target),
                job.to_str().unwrap(),
                release,
                Protocol::Torrent,
            )
            .await
            .unwrap_err();
        match err {
            ImportError::NoEpisodeMatch(name) => assert!(name.contains("Kaisen-04"), "{name}"),
            other => panic!("{other:?}"),
        }
        assert!(files_under(i.shows.path()).is_empty());
    }

    /// A show library whose series "The Show (2008)" already has a file in
    /// `The Show (2008)/Season 01/`, and an importer over the real catalog.
    async fn show_with_a_folder(i: &I, with_file: bool) -> (Importer, std::path::PathBuf, String) {
        let catalog = Arc::new(crate::catalog::Store::new(i.db.db().clone()));
        let root = i.shows.path().to_path_buf();
        let mut library = crate::catalog::Library {
            name: "Shows".into(),
            kind: crate::catalog::KIND_SHOWS.into(),
            root_path: root.to_str().unwrap().into(),
            ..crate::catalog::Library::default()
        };
        catalog.create_library(&mut library).await.unwrap();
        let mut series = crate::catalog::Series {
            library_id: library.id.clone(),
            title: "The Show".into(),
            sort_title: "The Show".into(),
            year: 2008,
            ..crate::catalog::Series::default()
        };
        catalog.create_series(&mut series).await.unwrap();
        i.db.query(
            "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES (?, ?, 'tvdb', '81189')",
        )
        .bind(crate::catalog::OWNER_SERIES)
        .bind(series.id.as_str())
        .execute(i.db.db())
        .await
        .unwrap();
        if with_file {
            let mut season = crate::catalog::Season {
                series_id: series.id.clone(),
                number: 1,
                ..crate::catalog::Season::default()
            };
            catalog.create_season(&mut season).await.unwrap();
            let mut episode = crate::catalog::Episode {
                season_id: season.id.clone(),
                series_id: series.id.clone(),
                number: 1,
                ..crate::catalog::Episode::default()
            };
            catalog.save_episode(&mut episode).await.unwrap();
            let mut file = crate::catalog::VideoFile {
                owner_kind: crate::catalog::OWNER_EPISODE.into(),
                owner_id: episode.id.clone(),
                library_id: library.id.clone(),
                rel_path: "The Show (2008)/Season 01/The Show - S01E01.mkv".into(),
                size: 100,
                mtime: Timestamp(1_000),
                version: "v1".into(),
                ..crate::catalog::VideoFile::default()
            };
            catalog.save_video_file(&mut file, &mut []).await.unwrap();
        }
        let importer = Importer::new(
            catalog,
            NamingStore::new(i.db.db().clone()),
            QualityStore::new(i.db.db().clone()),
            None,
        );
        (importer, root, library.id)
    }

    fn show_target(library_id: &str, folder: Option<&str>) -> Target {
        Target::Episode {
            title_id: None,
            library_id: library_id.into(),
            title: "The Show".into(),
            year: Some(2008),
            imdb_id: None,
            tmdb_id: None,
            tvdb_id: Some(81189),
            season: 1,
            episodes: vec![tep(2, "Second", None)],
            folder: folder.map(str::to_string),
            tags: Vec::new(),
            client_id: None,
        }
    }

    #[tokio::test]
    async fn an_import_goes_into_the_titles_existing_folder() {
        let release = "The.Show.S01E02.720p.WEB-DL-GRP";
        for (with_file, folder, want) in [
            (true, None, "The Show (2008)/Season 1/"),
            (false, None, "The Show/Season 1/"),
            (true, Some("Picked"), "Picked/Season 1/"),
        ] {
            let i = setup().await;
            let (importer, root, library_id) = show_with_a_folder(&i, with_file).await;
            let job = i.downloads.path().join(release);
            write(&job.join(format!("{release}.mkv")), 1000);
            let target = show_target(&library_id, folder);
            importer
                .import(
                    Some(&target),
                    job.to_str().unwrap(),
                    release,
                    Protocol::Torrent,
                )
                .await
                .unwrap();
            let files = files_under(&root);
            let new: Vec<&String> = files.iter().filter(|f| f.contains("S01E02")).collect();
            assert_eq!(new.len(), 1, "{files:?}");
            assert!(new[0].starts_with(want), "{want}: {files:?}");
        }
    }

    #[tokio::test]
    async fn imports_that_cannot_happen_say_why() {
        let i = setup().await;
        let job = i.downloads.path().join(MOVIE_RELEASE);
        write(&job.join("sample.mkv"), 10);
        let path = job.to_str().unwrap();
        let import = |target: Option<Target>| {
            let importer = i.importer.clone();
            let path = path.to_string();
            async move {
                importer
                    .import(target.as_ref(), &path, MOVIE_RELEASE, Protocol::Usenet)
                    .await
            }
        };
        assert_eq!(import(None).await.unwrap_err(), ImportError::NoTarget);
        assert!(matches!(
            import(Some(movie_target())).await,
            Err(ImportError::NoVideo(_))
        ));
        let mut gone = movie_target();
        if let Target::Movie { library_id, .. } = &mut gone {
            *library_id = "missing".into();
        }
        assert_eq!(
            import(Some(gone)).await.unwrap_err(),
            ImportError::NoLibrary
        );
        let mut wrong = movie_target();
        if let Target::Movie { library_id, .. } = &mut wrong {
            *library_id = "ls".into();
        }
        assert_eq!(
            import(Some(wrong)).await.unwrap_err(),
            ImportError::WrongLibrary("film")
        );
        assert!(i.scans.0.lock().unwrap().is_empty());
    }

    // --- the poller ---

    fn sab_client(port: u16) -> ClientSettings {
        ClientSettings {
            name: "SAB".into(),
            kind: "sabnzbd".into(),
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

    fn grab(id: &str, client: Option<&str>, item: &str, title: &str) -> GrabRecord {
        let now = Timestamp::now();
        GrabRecord {
            custom_formats: Vec::new(),
            languages: Vec::new(),
            id: id.into(),
            client_id: client.map(str::to_string),
            client_name: "SAB".into(),
            client_item_id: item.into(),
            protocol: Protocol::Usenet,
            indexer_id: Some("i1".into()),
            release_title: title.into(),
            guid: title.into(),
            info_hash: None,
            size: None,
            quality: None,
            target: Some(serde_json::to_value(movie_target()).unwrap()),
            state: state::GRABBED.into(),
            message: None,
            created_at: now,
            updated_at: now,
            request_id: None,
        }
    }

    #[tokio::test]
    async fn the_poller_imports_blocklists_and_loses_grabs() {
        let fake = FakeHttp::start(|seen: &Seen| match (seen.q("mode"), seen.q("name")) {
            (_, "delete") => ok(r#"{"status": true}"#),
            ("queue", _) => ok(r#"{"queue": {"paused": false, "slots": [
                {"nzo_id": "n_busy", "filename": "Busy", "cat": "kownip", "status": "Downloading",
                 "mb": "10", "mbleft": "5"}]}}"#),
            ("history", _) => ok(r#"{"history": {"slots": [
                {"nzo_id": "n_done", "name": "Done", "category": "kownip", "status": "Completed",
                 "bytes": 4000, "storage": "/downloads/complete/The.Movie.2021.1080p.WEB-DL.H.264-GRP"},
                {"nzo_id": "n_fail", "name": "Bad", "category": "kownip", "status": "Failed",
                 "bytes": 10, "fail_message": "CRC failed"}]}}"#),
            _ => ok("{}"),
        })
        .await;
        let i = setup().await;
        write(
            &i.downloads
                .path()
                .join("complete")
                .join(MOVIE_RELEASE)
                .join("movie.mkv"),
            4000,
        );
        let clients = IndexerStore::new(i.db.db().clone());
        clients
            .create_client(
                "c0",
                &sab_client(fake.port),
                &Secret::new("k"),
                Timestamp::now(),
            )
            .await
            .unwrap();
        clients
            .create_mapping(
                "m0",
                &MappingSettings {
                    host: "127.0.0.1".into(),
                    remote_path: "/downloads".into(),
                    local_path: i.downloads.path().to_str().unwrap().into(),
                },
                Timestamp::now(),
            )
            .await
            .unwrap();
        let grabs = GrabStore::new(i.db.db().clone());
        for g in [
            grab("g_done", Some("c0"), "n_done", MOVIE_RELEASE),
            grab(
                "g_fail",
                Some("c0"),
                "n_fail",
                "The.Movie.2021.720p.WEB-DL-BAD",
            ),
            grab("g_busy", Some("c0"), "n_busy", "Busy"),
            grab("g_gone", Some("c0"), "n_gone", "Gone"),
            grab("g_orphan", None, "n_x", "Orphan"),
        ] {
            grabs.insert(&g).await.unwrap();
        }
        let blocklist = Blocklist::new(i.db.db().clone());
        let poller = Poller::new(
            grabs.clone(),
            clients,
            blocklist.clone(),
            i.importer.clone(),
            crate::acquisition::poll::PollWaker::default(),
        );

        let report = poller.poll_once().await;
        assert_eq!(report.checked, 5);
        assert_eq!(report.imported, 1, "{report:?}");
        assert_eq!(report.failed, 1);
        assert_eq!(report.lost, 1, "the orphan");
        assert!(report.client_errors.is_empty(), "{report:?}");

        let get = |id: &'static str| {
            let grabs = grabs.clone();
            async move { grabs.get(id).await.unwrap().unwrap() }
        };
        assert_eq!(get("g_done").await.state, state::IMPORTED);
        assert_eq!(files_under(i.movies.path()).len(), 1);
        assert_eq!(get("g_fail").await.state, state::FAILED);
        assert_eq!(get("g_fail").await.message.as_deref(), Some("CRC failed"));
        assert_eq!(get("g_busy").await.state, state::DOWNLOADING);
        assert_eq!(get("g_gone").await.state, state::GRABBED, "missed once");
        assert_eq!(get("g_orphan").await.state, state::LOST);

        let blocked = blocklist.list().await.unwrap();
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].release_title, "The.Movie.2021.720p.WEB-DL-BAD");
        assert_eq!(blocked[0].grab_id.as_deref(), Some("g_fail"));
        assert_eq!(blocked[0].reason, "CRC failed");

        let deletes: Vec<String> = fake
            .seen()
            .iter()
            .filter(|s| s.q("name") == "delete" && s.q("mode") == "history")
            .map(|s| s.q("value").to_string())
            .collect();
        assert!(deletes.contains(&"n_fail".to_string()), "{deletes:?}");
        assert!(deletes.contains(&"n_done".to_string()), "{deletes:?}");

        for _ in 1..LOST_AFTER {
            poller.poll_once().await;
        }
        assert_eq!(get("g_gone").await.state, state::LOST);
        assert_eq!(get("g_busy").await.state, state::DOWNLOADING, "still seen");
    }

    /// A completed download whose job holds only a sample: the import
    /// fails. Runs two passes and returns what the store holds.
    async fn failed_import(
        on_import_failure: Option<crate::download::OnImportFailure>,
    ) -> (
        I,
        GrabStore,
        Blocklist,
        crate::acquisition::poll::PollReport,
        crate::acquisition::poll::PollReport,
    ) {
        let fake = FakeHttp::start(|seen: &Seen| match (seen.q("mode"), seen.q("name")) {
            (_, "delete") => ok(r#"{"status": true}"#),
            ("history", _) => ok(r#"{"history": {"slots": [
                {"nzo_id": "n_done", "name": "Done", "category": "kownip", "status": "Completed",
                 "bytes": 4000, "storage": "/downloads/complete/The.Movie.2021.1080p.WEB-DL.H.264-GRP"}]}}"#),
            _ => ok(r#"{"queue": {"paused": false, "slots": []}}"#),
        })
        .await;
        let i = setup().await;
        write(
            &i.downloads
                .path()
                .join("complete")
                .join(MOVIE_RELEASE)
                .join("sample.mkv"),
            10,
        );
        let catalog = crate::catalog::Store::new(i.db.db().clone());
        let mut library = crate::catalog::Library {
            id: "lm".into(),
            name: "Films".into(),
            kind: crate::catalog::KIND_MOVIES.into(),
            root_path: i.movies.path().to_str().unwrap().into(),
            ..crate::catalog::Library::default()
        };
        catalog.create_library(&mut library).await.unwrap();
        let mut movie = crate::catalog::Movie {
            library_id: "lm".into(),
            title: "The Movie".into(),
            sort_title: "The Movie".into(),
            year: 2021,
            ..crate::catalog::Movie::default()
        };
        catalog.create_movie(&mut movie).await.unwrap();
        i.db.query(
            "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES (?, ?, 'tmdb', '603')",
        )
        .bind(crate::catalog::OWNER_MOVIE)
        .bind(movie.id.as_str())
        .execute(i.db.db())
        .await
        .unwrap();
        let clients = IndexerStore::new(i.db.db().clone());
        let mut settings = sab_client(fake.port);
        settings.on_import_failure = on_import_failure;
        clients
            .create_client("c0", &settings, &Secret::new("k"), Timestamp::now())
            .await
            .unwrap();
        clients
            .create_mapping(
                "m0",
                &MappingSettings {
                    host: "127.0.0.1".into(),
                    remote_path: "/downloads".into(),
                    local_path: i.downloads.path().to_str().unwrap().into(),
                },
                Timestamp::now(),
            )
            .await
            .unwrap();
        let grabs = GrabStore::new(i.db.db().clone());
        grabs
            .insert(&grab("g1", Some("c0"), "n_done", MOVIE_RELEASE))
            .await
            .unwrap();
        let blocklist = Blocklist::new(i.db.db().clone());
        let poller = Poller::new(
            grabs.clone(),
            clients,
            blocklist.clone(),
            i.importer.clone(),
            crate::acquisition::poll::PollWaker::default(),
        );
        let first = poller.poll_once().await;
        let second = poller.poll_once().await;
        (i, grabs, blocklist, first, second)
    }

    #[tokio::test]
    async fn a_failed_import_waits_for_an_administrator() {
        let (i, grabs, blocklist, first, second) = failed_import(None).await;
        assert_eq!(first.checked, 1);
        assert_eq!(first.imported, 0);
        assert_eq!(second.checked, 0, "an import_failed grab is not polled");
        let stored = grabs.get("g1").await.unwrap().unwrap();
        assert_eq!(stored.state, state::IMPORT_FAILED);
        let message = stored.message.unwrap();
        assert!(message.starts_with("import: no video file"), "{message}");
        assert!(blocklist.list().await.unwrap().is_empty());
        let rows =
            i.db.query("SELECT event, data FROM title_history WHERE grab_id = ?")
                .bind("g1")
                .fetch_all(i.db.db())
                .await
                .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].get::<String>("event").unwrap(), "import_failed");
    }

    #[tokio::test]
    async fn a_failed_import_can_research() {
        let (i, grabs, blocklist, first, second) =
            failed_import(Some(crate::download::OnImportFailure::Research)).await;
        assert_eq!(first.checked, 1);
        assert_eq!(second.checked, 0);
        let stored = grabs.get("g1").await.unwrap().unwrap();
        assert_eq!(stored.state, state::FAILED);
        let blocked = blocklist.list().await.unwrap();
        assert_eq!(blocked.len(), 1);
        assert!(
            blocked[0].reason.starts_with("the import failed:"),
            "{}",
            blocked[0].reason
        );
        let rows =
            i.db.query("SELECT event FROM title_history WHERE grab_id = ?")
                .bind("g1")
                .fetch_all(i.db.db())
                .await
                .unwrap();
        assert_eq!(rows.len(), 1, "only import_failed, no download_failed");
    }

    #[tokio::test]
    async fn a_blocklisted_release_is_refused_by_the_next_search() {
        let nzb = FakeHttp::start(newznab).await;
        let s = setup_search_with_blocklist().await;
        s.0.indexers
            .create_indexer(
                "i1",
                &settings("Usenet", "newznab", &nzb.url()),
                &Secret::new("k"),
                Some(true),
                Timestamp::now(),
            )
            .await
            .unwrap();
        Blocklist::new(s.0._db.db().clone())
            .add(
                "The.Movie.2021.1080p.WEB-DL.H.264-GRP",
                None,
                Protocol::Usenet,
                None,
                None,
                "failed",
                Timestamp::now(),
            )
            .await
            .unwrap();
        let mut input = movie_input();
        input.blocklist.clear();
        let outcome = s.0.searcher.search(&input).await.unwrap();
        let grp = outcome
            .found
            .iter()
            .find(|f| f.item.title == "The.Movie.2021.1080p.WEB-DL.H.264-GRP")
            .unwrap();
        assert_eq!(grp.refusals[0].code, "blocklisted");
    }

    struct SearchSetup(Setup);

    async fn setup_search_with_blocklist() -> SearchSetup {
        SearchSetup(super::setup().await)
    }

    /// A wake runs a pass soon, without waiting for the timer.
    #[tokio::test]
    async fn a_wake_runs_a_pass_promptly() {
        let i = setup().await;
        let grabs = GrabStore::new(i.db.db().clone());
        let poller = Arc::new(Poller::new(
            grabs.clone(),
            IndexerStore::new(i.db.db().clone()),
            Blocklist::new(i.db.db().clone()),
            i.importer.clone(),
            crate::acquisition::poll::PollWaker::default(),
        ));
        let waker = poller.waker();
        let background = crate::platform::background::Background::new();
        let scheduler = Arc::new(crate::platform::tasks::Scheduler::new(
            Arc::new(crate::platform::tasks::Store::new(i.db.db().clone())),
            crate::platform::tasks::Options::default(),
        ));
        poller.register(&scheduler).unwrap();
        let run = {
            let (scheduler, token) = (Arc::clone(&scheduler), background.token());
            tokio::spawn(async move { scheduler.run(token).await })
        };
        let task = Arc::clone(&poller).start(
            Arc::clone(&scheduler),
            Arc::new(crate::platform::schedules::Registry::new()),
            &background,
        );
        // Let the first (immediate) pass run on an empty store.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        // A grab with no client: the next pass loses it.
        grabs
            .insert(&grab("g1", None, "n1", "Orphan"))
            .await
            .unwrap();
        waker.wake();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let g = grabs.get("g1").await.unwrap().unwrap();
            if g.state == state::LOST {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no pass after the wake"
            );
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        background.cancel();
        task.await.unwrap();
        run.await.unwrap().unwrap();
        scheduler.close().await;
    }

    /// A grab left `importing` (the app stopped mid-import) goes back to
    /// `completed` when the poller starts.
    #[tokio::test]
    async fn the_poller_start_resets_unfinished_imports() {
        let i = setup().await;
        let grabs = GrabStore::new(i.db.db().clone());
        let mut g = grab("g1", None, "n1", MOVIE_RELEASE);
        g.state = state::IMPORTING.into();
        grabs.insert(&g).await.unwrap();
        let mut done = grab("g2", None, "n2", MOVIE_RELEASE);
        done.state = state::IMPORTED.into();
        grabs.insert(&done).await.unwrap();
        assert_eq!(grabs.reset_importing(Timestamp::now()).await.unwrap(), 1);
        assert_eq!(
            grabs.get("g1").await.unwrap().unwrap().state,
            state::COMPLETED
        );
        assert_eq!(
            grabs.get("g2").await.unwrap().unwrap().state,
            state::IMPORTED
        );
        assert_eq!(grabs.reset_importing(Timestamp::now()).await.unwrap(), 0);
    }

    /// Reads a grab's state when the import asks for a scan, that is while
    /// the import runs.
    struct StateSpy {
        grabs: GrabStore,
        seen: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl ScanTrigger for StateSpy {
        async fn scan(&self, _library_id: &str) {
            let g = self.grabs.get("g1").await.unwrap().unwrap();
            self.seen.lock().unwrap().push(g.state);
        }
    }

    /// The poller sets a completed grab `importing` while it imports it,
    /// then `imported`.
    #[tokio::test]
    async fn a_completed_grab_is_importing_during_its_import() {
        let fake = FakeHttp::start(|seen: &Seen| match (seen.q("mode"), seen.q("name")) {
            (_, "delete") => ok(r#"{"status": true}"#),
            ("history", _) => ok(r#"{"history": {"slots": [
                {"nzo_id": "n_done", "name": "Done", "category": "kownip", "status": "Completed",
                 "bytes": 4000, "storage": "/downloads/complete/The.Movie.2021.1080p.WEB-DL.H.264-GRP"}]}}"#),
            _ => ok(r#"{"queue": {"paused": false, "slots": []}}"#),
        })
        .await;
        let i = setup().await;
        write(
            &i.downloads
                .path()
                .join("complete")
                .join(MOVIE_RELEASE)
                .join("movie.mkv"),
            4000,
        );
        let clients = IndexerStore::new(i.db.db().clone());
        clients
            .create_client(
                "c0",
                &sab_client(fake.port),
                &Secret::new("k"),
                Timestamp::now(),
            )
            .await
            .unwrap();
        clients
            .create_mapping(
                "m0",
                &MappingSettings {
                    host: "127.0.0.1".into(),
                    remote_path: "/downloads".into(),
                    local_path: i.downloads.path().to_str().unwrap().into(),
                },
                Timestamp::now(),
            )
            .await
            .unwrap();
        let grabs = GrabStore::new(i.db.db().clone());
        grabs
            .insert(&grab("g1", Some("c0"), "n_done", MOVIE_RELEASE))
            .await
            .unwrap();
        let spy = Arc::new(StateSpy {
            grabs: grabs.clone(),
            seen: Mutex::new(Vec::new()),
        });
        let importer = Importer::new(
            Arc::new(FakeLibraries(HashMap::from([(
                "lm".to_string(),
                LibraryRoot {
                    root_path: i.movies.path().to_str().unwrap().into(),
                    kind: "movies".into(),
                },
            )]))),
            NamingStore::new(i.db.db().clone()),
            QualityStore::new(i.db.db().clone()),
            Some(Arc::clone(&spy) as Arc<dyn ScanTrigger>),
        );
        let poller = Poller::new(
            grabs.clone(),
            clients,
            Blocklist::new(i.db.db().clone()),
            importer,
            crate::acquisition::poll::PollWaker::default(),
        );
        let report = poller.poll_once().await;
        assert_eq!(report.imported, 1, "{report:?}");
        assert_eq!(
            *spy.seen.lock().unwrap(),
            vec![state::IMPORTING.to_string()]
        );
        assert_eq!(
            grabs.get("g1").await.unwrap().unwrap().state,
            state::IMPORTED
        );
    }

    /// The import mark keeps the import's target, so the scan can put the
    /// file on the title it was imported for.
    #[tokio::test]
    async fn the_import_mark_keeps_the_target() {
        let i = setup().await;
        let mut library = crate::catalog::Library {
            id: "lm".into(),
            name: "Films".into(),
            kind: crate::catalog::KIND_MOVIES.into(),
            root_path: i.movies.path().to_str().unwrap().into(),
            ..crate::catalog::Library::default()
        };
        crate::catalog::Store::new(i.db.db().clone())
            .create_library(&mut library)
            .await
            .unwrap();
        let importer = i.importer.clone().with_marks(i.db.db().clone());
        let job = i.downloads.path().join(MOVIE_RELEASE);
        write(&job.join("abc123.mkv"), 4000);
        let target = movie_target();
        importer
            .import_grab(
                Some(&target),
                job.to_str().unwrap(),
                MOVIE_RELEASE,
                Protocol::Usenet,
                Some("g1"),
            )
            .await
            .unwrap();
        let files = files_under(i.movies.path());
        assert_eq!(files.len(), 1, "{files:?}");
        let row =
            i.db.query("SELECT rel_path, target FROM import_marks WHERE library_id = 'lm'")
                .fetch_one(i.db.db())
                .await
                .unwrap();
        assert_eq!(row.get::<String>("rel_path").unwrap(), files[0]);
        let stored: Target = serde_json::from_str(&row.get::<String>("target").unwrap()).unwrap();
        assert_eq!(stored, target);
    }

    /// An import leaves a mark for each file it writes; when the scan saves
    /// the file, its quality fields come from the release name and the
    /// `imported` history row is written.
    #[tokio::test]
    async fn imported_files_take_their_quality_from_the_release_name() {
        let i = setup().await;
        let catalog = crate::catalog::Store::new(i.db.db().clone());
        let mut library = crate::catalog::Library {
            name: "Films".into(),
            kind: crate::catalog::KIND_MOVIES.into(),
            root_path: i.movies.path().to_str().unwrap().into(),
            ..crate::catalog::Library::default()
        };
        catalog.create_library(&mut library).await.unwrap();
        let importer = Importer::new(
            Arc::new(FakeLibraries(HashMap::from([(
                library.id.clone(),
                LibraryRoot {
                    root_path: library.root_path.clone(),
                    kind: "movies".into(),
                },
            )]))),
            NamingStore::new(i.db.db().clone()),
            QualityStore::new(i.db.db().clone()),
            None,
        )
        .with_marks(i.db.db().clone());
        let release = "The.Movie.2021.1080p.WEB-DL.H.264.FRENCH-GRP";
        let job = i.downloads.path().join(release);
        write(&job.join("abc123.mkv"), 4000);
        let target = Target::Movie {
            title_id: None,
            library_id: library.id.clone(),
            title: "The Movie".into(),
            year: Some(2021),
            imdb_id: None,
            tmdb_id: Some(603),
            folder: None,
            tags: Vec::new(),
            client_id: None,
        };
        importer
            .import_grab(
                Some(&target),
                job.to_str().unwrap(),
                release,
                Protocol::Usenet,
                Some("g1"),
            )
            .await
            .unwrap();
        let files = files_under(i.movies.path());
        assert_eq!(files.len(), 1, "{files:?}");

        // What the scan does next: add the film and its file.
        let mut movie = crate::catalog::Movie {
            library_id: library.id.clone(),
            title: "The Movie".into(),
            sort_title: "The Movie".into(),
            year: 2021,
            ..crate::catalog::Movie::default()
        };
        catalog.create_movie(&mut movie).await.unwrap();
        let mut file = crate::catalog::VideoFile {
            owner_kind: crate::catalog::OWNER_MOVIE.into(),
            owner_id: movie.id.clone(),
            library_id: library.id.clone(),
            rel_path: files[0].clone(),
            size: 4000,
            mtime: crate::timestamp::Timestamp(1_000),
            version: "v1".into(),
            ..crate::catalog::VideoFile::default()
        };
        catalog.save_video_file(&mut file, &mut []).await.unwrap();

        let row = i
            .db
            .query(
                "SELECT quality, languages, release_group, quality_source FROM video_files WHERE id = ?",
            )
            .bind(file.id.as_str())
            .fetch_one(i.db.db())
            .await
            .unwrap();
        assert_eq!(row.get::<String>("quality").unwrap(), "webdl-1080p");
        assert_eq!(row.get::<String>("languages").unwrap(), r#"["French"]"#);
        assert_eq!(row.get::<String>("release_group").unwrap(), "GRP");
        assert_eq!(row.get::<String>("quality_source").unwrap(), "release");
        let marks =
            i.db.query("SELECT COUNT(*) AS n FROM import_marks")
                .fetch_one(i.db.db())
                .await
                .unwrap();
        assert_eq!(marks.get::<i64>("n").unwrap(), 0, "the mark is used up");
        let history = crate::catalog::history::page(
            i.db.db(),
            crate::catalog::TITLE_MOVIE,
            &movie.id,
            None,
            None,
            10,
        )
        .await
        .unwrap();
        assert_eq!(history.len(), 1, "{history:?}");
        assert_eq!(history[0].event, "imported");
        assert_eq!(history[0].source_title.as_deref(), Some(release));
        assert_eq!(history[0].grab_id.as_deref(), Some("g1"));
        assert_eq!(history[0].quality.as_deref(), Some("webdl-1080p"));

        // Another release over the same path: the import replaces the file,
        // the scan keeps the row, and the history says `upgraded` without
        // deleting the file just written.
        let other = "The.Movie.2021.1080p.WEB-DL.H.264-OTHER";
        let job = i.downloads.path().join(other);
        write(&job.join("abc123.mkv"), 5000);
        let imported = importer
            .import_grab(
                Some(&target),
                job.to_str().unwrap(),
                other,
                Protocol::Usenet,
                Some("g2"),
            )
            .await
            .unwrap();
        assert_eq!(imported.files.len(), 1);
        assert_eq!(files_under(i.movies.path()), files);
        file.size = 5000;
        file.version = "v2".into();
        catalog.save_video_file(&mut file, &mut []).await.unwrap();
        let history = crate::catalog::history::page(
            i.db.db(),
            crate::catalog::TITLE_MOVIE,
            &movie.id,
            None,
            None,
            10,
        )
        .await
        .unwrap();
        let upgraded = history
            .iter()
            .find(|h| h.event == "upgraded")
            .unwrap_or_else(|| panic!("{history:?}"));
        assert_eq!(upgraded.grab_id.as_deref(), Some("g2"));
        assert_eq!(upgraded.data["old_deleted"], false);
        assert_eq!(upgraded.data["old_file_id"], file.id.as_str());
        assert_eq!(
            std::fs::metadata(i.movies.path().join(&files[0]))
                .unwrap()
                .len(),
            5000,
            "the new file stays"
        );
    }
}

// --- requests ------------------------------------------------------------

mod request_flow {
    use std::collections::HashMap;

    use super::*;
    use crate::acquisition::blocklist::Blocklist;
    use crate::acquisition::clients::model::ClientSettings;
    use crate::acquisition::grab::{GrabStore, Grabber};
    use crate::acquisition::import::LibraryInfo;
    use crate::acquisition::import::{Libraries, LibraryRoot};
    use crate::acquisition::poll::GrabEvents;
    use crate::acquisition::requests::{
        state, Actor, NewRequest, RequestError, RequestStore, Requests, SeasonFacts, TitleArt,
        TitleDetails, TitleFacts, TitleOptions, Titles,
    };
    use async_trait::async_trait;

    /// A library row of `FakeTitles`: (metadata id, library id) and series type.
    type LibraryRow = ((String, String), Option<String>);

    #[derive(Default)]
    struct FakeTitles {
        wanted: Mutex<HashMap<String, bool>>,
        /// The search hits whose details were fetched; the bool is whether
        /// the provider gave the ids.
        fetched: Mutex<HashMap<String, bool>>,
        /// The library: (metadata id, library id) to the series type
        /// (`None` for a film), in the order added.
        library: Mutex<Vec<LibraryRow>>,
    }

    impl FakeTitles {
        fn in_library(&self, metadata_id: &str, library_id: &str) -> Option<Option<String>> {
            self.library
                .lock()
                .unwrap()
                .iter()
                .find(|((m, l), _)| m == metadata_id && l == library_id)
                .map(|(_, t)| t.clone())
        }
    }

    #[async_trait]
    impl Titles for FakeTitles {
        async fn library_title(
            &self,
            metadata_id: &str,
            library_id: &str,
        ) -> Result<Option<crate::acquisition::requests::LibraryTitle>, String> {
            Ok(self.in_library(metadata_id, library_id).map(|series_type| {
                crate::acquisition::requests::LibraryTitle {
                    id: format!("row_{metadata_id}_{library_id}"),
                    series_type,
                }
            }))
        }

        async fn add_to_library(
            &self,
            metadata_id: &str,
            library_id: &str,
        ) -> Result<Option<(crate::acquisition::requests::LibraryTitle, bool)>, String> {
            if let Some(t) = self.library_title(metadata_id, library_id).await? {
                return Ok(Some((t, false)));
            }
            let Some(facts) = self.title(metadata_id).await? else {
                return Ok(None);
            };
            let series_type = (facts.kind == "series").then(|| "standard".to_string());
            self.library
                .lock()
                .unwrap()
                .push(((metadata_id.into(), library_id.into()), series_type));
            Ok(self
                .library_title(metadata_id, library_id)
                .await?
                .map(|t| (t, true)))
        }

        async fn set_series_type(
            &self,
            metadata_id: &str,
            library_id: &str,
            series_type: &str,
        ) -> Result<(), String> {
            for ((m, l), t) in self.library.lock().unwrap().iter_mut() {
                if m == metadata_id && l == library_id {
                    *t = Some(series_type.to_string());
                }
            }
            Ok(())
        }

        async fn title(&self, id: &str) -> Result<Option<TitleFacts>, String> {
            let fetched = self.fetched.lock().unwrap().get(id).copied();
            let with_ids = fetched == Some(true);
            Ok(match id {
                // Search hits: a TMDB id and a title until the details come.
                "t_hit" => Some(TitleFacts {
                    kind: "movie".into(),
                    title: "The Movie".into(),
                    year: Some(2021),
                    tmdb_id: Some(603),
                    runtime_minutes: with_ids.then_some(100.0),
                    imdb_id: with_ids.then(|| "tt0133093".into()),
                    tvdb_id: None,
                    detailed: fetched.is_some(),
                    anime: false,
                }),
                "t_hit_show" => Some(TitleFacts {
                    kind: "series".into(),
                    title: "The Show".into(),
                    year: Some(2008),
                    tmdb_id: Some(1396),
                    runtime_minutes: None,
                    imdb_id: with_ids.then(|| "tt0903747".into()),
                    tvdb_id: with_ids.then_some(81189),
                    detailed: fetched.is_some(),
                    anime: false,
                }),
                "t_movie" => Some(TitleFacts {
                    kind: "movie".into(),
                    title: "The Movie".into(),
                    year: Some(2021),
                    tmdb_id: Some(603),
                    runtime_minutes: Some(100.0),
                    imdb_id: None,
                    tvdb_id: None,
                    detailed: true,
                    anime: false,
                }),
                "t_show" => Some(TitleFacts {
                    kind: "series".into(),
                    title: "The Show".into(),
                    year: Some(2008),
                    tmdb_id: Some(1396),
                    runtime_minutes: Some(45.0),
                    imdb_id: None,
                    tvdb_id: None,
                    detailed: true,
                    anime: false,
                }),
                "t_anime" => Some(TitleFacts {
                    kind: "series".into(),
                    title: "The Anime".into(),
                    year: Some(2020),
                    tmdb_id: Some(1397),
                    runtime_minutes: Some(24.0),
                    imdb_id: None,
                    tvdb_id: None,
                    detailed: true,
                    anime: true,
                }),
                // A show only the details make known: its seasons, and that
                // it is anime.
                "t_new_show" => Some(TitleFacts {
                    kind: "series".into(),
                    title: "The New Show".into(),
                    year: Some(2024),
                    tmdb_id: Some(1500),
                    runtime_minutes: None,
                    imdb_id: None,
                    tvdb_id: with_ids.then_some(90001),
                    detailed: fetched.is_some(),
                    anime: fetched.is_some(),
                }),
                "t_episode" => Some(TitleFacts {
                    kind: "episode".into(),
                    title: "Pilot".into(),
                    year: None,
                    tmdb_id: None,
                    runtime_minutes: None,
                    imdb_id: None,
                    tvdb_id: None,
                    detailed: true,
                    anime: false,
                }),
                _ => None,
            })
        }

        async fn set_wanted(&self, id: &str, wanted: bool) -> Result<(), String> {
            self.wanted.lock().unwrap().insert(id.to_string(), wanted);
            Ok(())
        }

        async fn seasons(
            &self,
            id: &str,
            _library_id: Option<&str>,
        ) -> Result<Vec<SeasonFacts>, String> {
            let season = |number: u32, episode_count: u32| SeasonFacts {
                number,
                name: if number == 0 {
                    "Specials".into()
                } else {
                    format!("Season {number}")
                },
                episode_count,
                air_date: (number > 0).then(|| format!("200{number}-01-20")),
            };
            Ok(match id {
                "t_show" => vec![season(0, 2), season(1, 7), season(2, 13)],
                "t_anime" => vec![season(1, 12), season(2, 12)],
                "t_new_show" if self.fetched.lock().unwrap().contains_key(id) => {
                    vec![season(0, 1), season(1, 10), season(2, 10)]
                }
                _ => Vec::new(),
            })
        }
    }

    /// What the fake provider does when asked for details.
    #[derive(Clone, Copy, PartialEq)]
    enum Provider {
        /// Gives the details with the ids.
        Ids,
        /// Gives the details without the ids.
        NoIds,
        /// Fails.
        Down,
    }

    struct FakeDetails {
        titles: Arc<FakeTitles>,
        provider: Provider,
        asked: Mutex<Vec<String>>,
        /// The library rows refreshed (a title just added).
        refreshed: Mutex<Vec<String>>,
    }

    impl FakeDetails {
        fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl TitleDetails for FakeDetails {
        async fn fetch_details(&self, id: &str) -> Result<(), String> {
            self.asked.lock().unwrap().push(id.to_string());
            if self.provider == Provider::Down {
                return Err("tmdb: unavailable".into());
            }
            self.titles
                .fetched
                .lock()
                .unwrap()
                .insert(id.to_string(), self.provider == Provider::Ids);
            Ok(())
        }

        async fn refresh_library_title(&self, _movie: bool, id: &str) -> Result<(), String> {
            self.refreshed.lock().unwrap().push(id.to_string());
            Ok(())
        }
    }

    /// A film library `lm` over a real folder, and two show libraries:
    /// `ls` ("Shows") and `lz` ("Zoo shows").
    struct Libs {
        films: String,
    }

    #[async_trait]
    impl Libraries for Libs {
        async fn library_root(&self, id: &str) -> Result<Option<LibraryRoot>, String> {
            Ok(match id {
                "lm" => Some(LibraryRoot {
                    root_path: self.films.clone(),
                    kind: "movies".into(),
                }),
                "ls" => Some(LibraryRoot {
                    root_path: "/shows".into(),
                    kind: "shows".into(),
                }),
                "lz" => Some(LibraryRoot {
                    root_path: "/zoo".into(),
                    kind: "shows".into(),
                }),
                _ => None,
            })
        }

        async fn libraries(&self) -> Result<Vec<LibraryInfo>, String> {
            let info = |id: &str, name: &str, kind: &str| LibraryInfo {
                id: id.into(),
                name: name.into(),
                kind: kind.into(),
            };
            Ok(vec![
                info("lm", "Films", "movies"),
                info("lz", "Zoo shows", "shows"),
                info("ls", "Shows", "shows"),
            ])
        }
    }

    /// Lets every user see only `lz` and `lm`.
    struct ZooAccess;

    #[async_trait]
    impl crate::platform::identity::Access for ZooAccess {
        async fn libraries(
            &self,
            _: &str,
        ) -> Result<Vec<String>, crate::platform::identity::Error> {
            Ok(vec!["lz".into(), "lm".into()])
        }
    }

    /// NZBgeek's caps: a film is searched by text or IMDb id, not TMDB id.
    const NZBGEEK_CAPS: &str = r#"<caps><limits max="100"/><searching>
      <search available="yes" supportedParams="q"/>
      <movie-search available="yes" supportedParams="q,imdbid,genre"/>
      <tv-search available="yes" supportedParams="q,tvdbid,imdbid,season,ep"/>
    </searching></caps>"#;

    /// The indexer (`/api?t=...`, `/get/...`) and SABnzbd (`/api?mode=...`)
    /// in one fake.
    fn responder(seen: &Seen) -> crate::mock::http::Reply {
        indexer(seen, CAPS)
    }

    /// Like NZBgeek: a text-only film or show search finds nothing.
    fn nzbgeek(seen: &Seen) -> crate::mock::http::Reply {
        let by_text = match seen.q("t") {
            "movie" => seen.q("imdbid").is_empty(),
            "tvsearch" => seen.q("tvdbid").is_empty() && seen.q("imdbid").is_empty(),
            _ => false,
        };
        if by_text {
            return ok(r#"<rss><channel></channel></rss>"#);
        }
        indexer(seen, NZBGEEK_CAPS)
    }

    fn indexer(seen: &Seen, caps: &str) -> crate::mock::http::Reply {
        if seen.path.starts_with("/get/") {
            return ok(r#"<?xml version="1.0"?><nzb></nzb>"#);
        }
        match (seen.q("t"), seen.q("mode")) {
            ("caps", _) => ok(caps.to_string()),
            ("movie", _) | ("search", _) | ("tvsearch", _) => ok(format!(
                r#"<rss xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel>
                <item><title>The.Movie.2021.1080p.WEB-DL.H.264-BEST</title><guid>g1</guid>
                  <link>{0}/get/best</link><newznab:attr name="size" value="4294967296"/></item>
                <item><title>The.Movie.2021.720p.WEB-DL.H.264-NEXT</title><guid>g2</guid>
                  <link>{0}/get/next</link><newznab:attr name="size" value="2147483648"/></item>
                </channel></rss>"#,
                seen.headers
                    .get("host")
                    .map(|h| format!("http://{}", h.to_str().unwrap()))
                    .unwrap_or_default()
            )),
            (_, "addfile") => ok(r#"{"status": true, "nzo_ids": ["SABnzbd_nzo_1"]}"#),
            _ => ok("{}"),
        }
    }

    struct R {
        requests: Arc<Requests>,
        titles: Arc<FakeTitles>,
        grabs: GrabStore,
        blocklist: Blocklist,
        fake: FakeHttp,
        films: tempfile::TempDir,
        _db: dbtest::TestDb,
    }

    impl R {
        /// The indexer searches seen so far (`t` is not caps).
        fn searches(&self) -> Vec<Seen> {
            self.fake
                .seen()
                .into_iter()
                .filter(|s| s.path.ends_with("/api") && !matches!(s.q("t"), "" | "caps"))
                .collect()
        }
    }

    const ADMIN: Actor = Actor {
        id: String::new(),
        is_admin: true,
    };

    fn user(id: &str) -> Actor {
        Actor {
            id: id.into(),
            is_admin: false,
        }
    }

    async fn setup(profile_json: serde_json::Value) -> R {
        setup_with(profile_json, responder, None).await
    }

    /// A setup against an NZBgeek-like indexer, with a provider that does
    /// `provider` when asked for a title's details.
    async fn setup_nzbgeek(provider: Option<Provider>) -> (R, Option<Arc<FakeDetails>>) {
        let titles = Arc::new(FakeTitles::default());
        let details = provider.map(|provider| {
            Arc::new(FakeDetails {
                titles: Arc::clone(&titles),
                provider,
                asked: Mutex::new(Vec::new()),
                refreshed: Mutex::new(Vec::new()),
            })
        });
        let r = setup_with(
            profile_json(),
            nzbgeek,
            details
                .clone()
                .map(|d| (titles, d as Arc<dyn TitleDetails>)),
        )
        .await;
        (r, details)
    }

    async fn setup_with(
        profile_json: serde_json::Value,
        responder: fn(&Seen) -> crate::mock::http::Reply,
        details: Option<(Arc<FakeTitles>, Arc<dyn TitleDetails>)>,
    ) -> R {
        setup_full(profile_json, responder, details, false).await
    }

    /// A setup whose users see only `lz` and `lm` (administrators see all).
    async fn setup_zoo() -> R {
        setup_full(profile_json(), responder, None, true).await
    }

    async fn setup_full(
        profile_json: serde_json::Value,
        responder: fn(&Seen) -> crate::mock::http::Reply,
        details: Option<(Arc<FakeTitles>, Arc<dyn TitleDetails>)>,
        zoo: bool,
    ) -> R {
        let films = tempfile::tempdir().unwrap();
        let fake = FakeHttp::start(responder).await;
        let db = dbtest::open_test_db().await;
        let quality = QualityStore::new(db.db().clone());
        quality
            .create_profile(
                "p1",
                &serde_json::from_value::<Profile>(profile_json).unwrap(),
                Timestamp::now(),
            )
            .await
            .unwrap();
        let clients = IndexerStore::new(db.db().clone());
        clients
            .create_indexer(
                "i1",
                &settings("Feed", "newznab", &fake.url()),
                &Secret::new("k"),
                Some(true),
                Timestamp::now(),
            )
            .await
            .unwrap();
        clients
            .create_client(
                "c1",
                &ClientSettings {
                    name: "SAB".into(),
                    kind: "sabnzbd".into(),
                    host: "127.0.0.1".into(),
                    port: fake.port,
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
                },
                &Secret::new("k"),
                Timestamp::now(),
            )
            .await
            .unwrap();
        let grabs = GrabStore::new(db.db().clone());
        let (titles, details) = match details {
            Some((titles, details)) => (titles, Some(details)),
            None => (Arc::new(FakeTitles::default()), None),
        };
        let mut requests = Requests::new(
            RequestStore::new(db.db().clone()),
            Arc::clone(&titles) as Arc<dyn Titles>,
            Arc::new(Libs {
                films: films.path().to_str().unwrap().into(),
            }),
            quality.clone(),
            Searcher::new(clients.clone(), quality, crate::indexer::Outbound::new()),
            Grabber::new(
                clients,
                grabs.clone(),
                crate::acquisition::poll::PollWaker::default(),
            ),
            crate::platform::background::Background::new(),
        );
        if let Some(details) = details {
            requests = requests.with_title_details(details);
        }
        if zoo {
            requests = requests.with_access(Arc::new(ZooAccess));
        }
        R {
            requests: Arc::new(requests),
            titles,
            grabs,
            blocklist: Blocklist::new(db.db().clone()),
            fake,
            films,
            _db: db,
        }
    }

    fn film() -> NewRequest {
        NewRequest {
            metadata_id: "t_movie".into(),
            library_id: "lm".into(),
            profile_id: None,
            season: None,
            episodes: Vec::new(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn an_administrators_request_is_searched_and_grabbed_at_once() {
        let r = setup(profile_json()).await;
        let req = r.requests.create(&ADMIN, film()).await.unwrap();
        assert_eq!(req.state, state::GRABBED, "{:?}", req.reason);
        assert_eq!(req.profile_id, "p1", "the first profile");
        assert!(req.searched_at.is_some());
        let grab = r
            .grabs
            .get(req.grab_id.as_deref().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(grab.release_title, "The.Movie.2021.1080p.WEB-DL.H.264-BEST");
        assert_eq!(grab.target.as_ref().unwrap()["kind"], "movie");
        assert_eq!(grab.target.as_ref().unwrap()["library_id"], "lm");
        assert_eq!(r.titles.wanted.lock().unwrap().get("t_movie"), Some(&true));

        // The download is imported: the request is available.
        r.requests.imported(&grab.id).await;
        let got = r.requests.get_for(&ADMIN, &req.id).await.unwrap();
        assert_eq!(got.state, state::AVAILABLE);
    }

    /// Records the titles whose art is queued; `fail` refuses each.
    #[derive(Default)]
    struct RecordedArt {
        queued: Mutex<Vec<String>>,
        fail: bool,
    }

    #[async_trait]
    impl TitleArt for RecordedArt {
        async fn queue(&self, metadata_id: &str) -> Result<(), String> {
            self.queued.lock().unwrap().push(metadata_id.into());
            if self.fail {
                return Err("queue closed".into());
            }
            Ok(())
        }
    }

    fn with_art(mut r: R, art: &Arc<RecordedArt>) -> R {
        let Ok(requests) = Arc::try_unwrap(r.requests) else {
            panic!("the requests are shared");
        };
        r.requests = Arc::new(requests.with_title_art(Arc::clone(art) as Arc<dyn TitleArt>));
        r
    }

    #[tokio::test]
    async fn a_request_queues_its_titles_art() {
        let art = Arc::new(RecordedArt::default());
        let r = with_art(setup(profile_json()).await, &art);
        let pending = r.requests.create(&user("alice"), film()).await.unwrap();
        assert_eq!(pending.state, state::PENDING);
        assert_eq!(*art.queued.lock().unwrap(), vec!["t_movie".to_string()]);

        // A request that is refused queues nothing.
        r.requests.create(&ADMIN, film()).await.unwrap_err();
        assert_eq!(*art.queued.lock().unwrap(), vec!["t_movie".to_string()]);
    }

    #[tokio::test]
    async fn a_request_is_made_when_its_art_cannot_be_queued() {
        let art = Arc::new(RecordedArt {
            fail: true,
            ..RecordedArt::default()
        });
        let r = with_art(setup(profile_json()).await, &art);
        let req = r.requests.create(&ADMIN, film()).await.unwrap();
        assert_eq!(req.state, state::GRABBED, "{:?}", req.reason);
        assert_eq!(*art.queued.lock().unwrap(), vec!["t_movie".to_string()]);
    }

    #[tokio::test]
    async fn a_failed_download_searches_again_and_takes_the_next_release() {
        let r = setup(profile_json()).await;
        let req = r.requests.create(&ADMIN, film()).await.unwrap();
        let first = req.grab_id.clone().unwrap();
        // The poller blocklists the release, then tells the requests.
        r.blocklist
            .add(
                "The.Movie.2021.1080p.WEB-DL.H.264-BEST",
                None,
                Protocol::Usenet,
                Some("i1"),
                Some(&first),
                "CRC failed",
                Timestamp::now(),
            )
            .await
            .unwrap();
        r.requests.failed(&first, "CRC failed", true, false).await;
        let got = r.requests.get_for(&ADMIN, &req.id).await.unwrap();
        assert_eq!(got.state, state::GRABBED);
        let second = got.grab_id.clone().unwrap();
        assert_ne!(second, first);
        let grab = r.grabs.get(&second).await.unwrap().unwrap();
        assert_eq!(grab.release_title, "The.Movie.2021.720p.WEB-DL.H.264-NEXT");
    }

    #[tokio::test]
    async fn a_removed_download_cancels_the_request_or_tries_the_next_release() {
        use crate::acquisition::poll::GrabEvents;
        // Removed without blocking: the request is cancelled.
        let r = setup(profile_json()).await;
        let req = r.requests.create(&ADMIN, film()).await.unwrap();
        r.requests
            .removed(req.grab_id.as_deref().unwrap(), false)
            .await;
        let got = r.requests.get_for(&ADMIN, &req.id).await.unwrap();
        assert_eq!(got.state, state::CANCELLED);
        assert_eq!(
            got.reason.as_deref(),
            Some("an administrator removed the download")
        );

        // Removed and blocked: the next release is grabbed.
        let r = setup(profile_json()).await;
        let req = r.requests.create(&ADMIN, film()).await.unwrap();
        let first = req.grab_id.clone().unwrap();
        r.blocklist
            .add(
                "The.Movie.2021.1080p.WEB-DL.H.264-BEST",
                None,
                Protocol::Usenet,
                Some("i1"),
                Some(&first),
                "removed by an administrator",
                Timestamp::now(),
            )
            .await
            .unwrap();
        r.requests.removed(&first, true).await;
        let got = r.requests.get_for(&ADMIN, &req.id).await.unwrap();
        assert_eq!(got.state, state::GRABBED);
        let grab = r
            .grabs
            .get(got.grab_id.as_deref().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(grab.release_title, "The.Movie.2021.720p.WEB-DL.H.264-NEXT");
    }

    #[tokio::test]
    async fn requests_name_their_title_and_requester() {
        let r = setup(profile_json()).await;
        let names = r
            .requests
            .title_names(&["t_movie", "gone", "t_movie"])
            .await;
        assert_eq!(names.len(), 1);
        assert_eq!(names["t_movie"].0, "The Movie");
        assert_eq!(names["t_movie"].1, Some(2021));

        r.requests.create(&user("alice"), film()).await.unwrap();
        let db = r.requests.store().db();
        for (id, username, display) in [("alice", "alice", "Alice A."), ("bob", "bob", "")] {
            db.query(
                "INSERT INTO users (id, username, display_name, is_admin, disabled, created_at, updated_at) \
                 VALUES (?, ?, ?, FALSE, FALSE, 0, 0)",
            )
            .bind(id)
            .bind(username)
            .bind(display)
            .execute(&db)
            .await
            .unwrap();
        }
        let users = r.requests.store().user_names().await.unwrap();
        assert_eq!(users.get("alice").map(String::as_str), Some("Alice A."));
        assert!(!users.contains_key("bob"), "only requesters are listed");
    }

    #[tokio::test]
    async fn a_users_request_waits_for_approval() {
        let r = setup(profile_json()).await;
        let alice = user("alice");
        let req = r.requests.create(&alice, film()).await.unwrap();
        assert_eq!(req.state, state::PENDING);
        assert!(req.grab_id.is_none());
        assert_eq!(
            r.requests.get_for(&user("bob"), &req.id).await.unwrap_err(),
            RequestError::NotFound,
            "another user's request is hidden"
        );
        assert!(matches!(
            r.requests.search_now(&req.id).await,
            Err(RequestError::WrongState(_))
        ));
        let approved = r.requests.approve(&ADMIN, &req.id).await.unwrap();
        assert_eq!(approved.state, state::GRABBED);
        assert!(matches!(
            r.requests.approve(&ADMIN, &req.id).await,
            Err(RequestError::WrongState(_))
        ));

        assert_eq!(
            r.requests.create(&alice, film()).await.unwrap_err(),
            RequestError::Exists(req.id.clone()),
            "one open request per film and library"
        );

        let cancelled = r.requests.cancel(&alice, &req.id).await.unwrap();
        assert_eq!(cancelled.state, state::CANCELLED);
        assert_eq!(r.titles.wanted.lock().unwrap().get("t_movie"), Some(&false));
        assert!(matches!(
            r.requests.cancel(&alice, &req.id).await,
            Err(RequestError::WrongState(_))
        ));

        let second = r.requests.create(&alice, film()).await.unwrap();
        assert_eq!(
            second.state,
            state::PENDING,
            "a closed request lets a new one in"
        );
        assert_eq!(r.titles.wanted.lock().unwrap().get("t_movie"), Some(&true));
        let declined = r
            .requests
            .decline(&second.id, Some("we have it".into()))
            .await
            .unwrap();
        assert_eq!(declined.state, state::DECLINED);
        assert_eq!(declined.reason.as_deref(), Some("we have it"));
        assert_eq!(r.titles.wanted.lock().unwrap().get("t_movie"), Some(&false));
    }

    #[tokio::test]
    async fn nothing_accepted_leaves_the_request_wanted_with_the_reason() {
        let r = setup(serde_json::json!({
            "name": "UHD",
            "items": [{"qualities": ["webdl-2160p"], "allowed": true}],
            "cutoff": 0,
            "upgrade_allowed": false,
            "formats": {"min": 0, "cutoff": 0, "min_upgrade": 1},
        }))
        .await;
        let req = r.requests.create(&ADMIN, film()).await.unwrap();
        assert_eq!(req.state, state::WANTED);
        assert_eq!(req.reason.as_deref(), Some("no release was accepted"));
        let again = r.requests.search_now(&req.id).await.unwrap();
        assert_eq!(again.state, state::WANTED);
        assert_eq!(r.requests.sweep_once().await, 0, "searched just now");
    }

    /// The requests being searched each time the indexer was asked.
    static SEEN_SEARCHING: Mutex<Vec<String>> = Mutex::new(Vec::new());
    /// The service whose searches the spy reads.
    static SPIED: Mutex<Option<std::sync::Weak<Requests>>> = Mutex::new(None);

    fn spying(seen: &Seen) -> crate::mock::http::Reply {
        if matches!(seen.q("t"), "movie" | "search" | "tvsearch") {
            let spied = SPIED
                .lock()
                .unwrap()
                .as_ref()
                .and_then(std::sync::Weak::upgrade);
            if let Some(requests) = spied {
                SEEN_SEARCHING
                    .lock()
                    .unwrap()
                    .extend(requests.searching_ids());
            }
        }
        responder(seen)
    }

    /// A request shows as searched while its search runs, and not after,
    /// also when the search found nothing to grab.
    #[tokio::test]
    async fn a_request_is_searching_only_while_searched() {
        let r = setup_with(
            serde_json::json!({
                "name": "UHD",
                "items": [{"qualities": ["webdl-2160p"], "allowed": true}],
                "cutoff": 0,
                "upgrade_allowed": false,
                "formats": {"min": 0, "cutoff": 0, "min_upgrade": 1},
            }),
            spying,
            None,
        )
        .await;
        *SPIED.lock().unwrap() = Some(Arc::downgrade(&r.requests));
        let req = r.requests.create(&ADMIN, film()).await.unwrap();
        assert_eq!(req.reason.as_deref(), Some("no release was accepted"));
        assert!(
            SEEN_SEARCHING.lock().unwrap().contains(&req.id),
            "searching during create"
        );
        assert!(
            !r.requests.is_searching(&req.id),
            "not after a failed search"
        );

        SEEN_SEARCHING.lock().unwrap().retain(|id| id != &req.id);
        r.requests.search_now(&req.id).await.unwrap();
        assert!(
            SEEN_SEARCHING.lock().unwrap().contains(&req.id),
            "searching during search_now"
        );
        assert!(!r.requests.is_searching(&req.id));

        // The guard counts: an overlapping search keeps the flag.
        let outer = r.requests.mark_searching([req.id.clone()]);
        r.requests.search_now(&req.id).await.unwrap();
        assert!(
            r.requests.is_searching(&req.id),
            "still held by the outer search"
        );
        drop(outer);
        assert!(!r.requests.is_searching(&req.id));
    }

    /// Two request services in one process keep their searches apart.
    #[tokio::test]
    async fn two_request_services_do_not_share_searches() {
        let a = setup_with(profile_json(), responder, None).await;
        let b = setup_with(profile_json(), responder, None).await;
        let held = a.requests.mark_searching(["shared-id"]);
        assert!(a.requests.is_searching("shared-id"));
        assert!(
            !b.requests.is_searching("shared-id"),
            "the other service's search"
        );
        drop(held);
        assert!(!a.requests.is_searching("shared-id"));
    }

    fn search_hit() -> NewRequest {
        NewRequest {
            metadata_id: "t_hit".into(),
            ..film()
        }
    }

    #[tokio::test]
    async fn a_search_hit_fetches_its_details_and_searches_by_imdb_id() {
        let (r, details) = setup_nzbgeek(Some(Provider::Ids)).await;
        let details = details.unwrap();
        let req = r.requests.create(&ADMIN, search_hit()).await.unwrap();
        assert_eq!(req.state, state::GRABBED, "{:?}", req.reason);
        assert_eq!(details.asked(), ["t_hit"]);
        let searches = r.searches();
        assert_eq!(searches.len(), 1, "{searches:?}");
        assert_eq!(searches[0].q("t"), "movie");
        assert_eq!(searches[0].q("imdbid"), "0133093");
        assert_eq!(searches[0].q("q"), "", "an id search, not a text search");
        let facts = r.titles.title("t_hit").await.unwrap().unwrap();
        assert_eq!(facts.runtime_minutes, Some(100.0));
        assert!(!facts.needs_details());

        // A second search does not fetch the details again.
        r.requests
            .removed(req.grab_id.as_deref().unwrap(), true)
            .await;
        assert_eq!(details.asked(), ["t_hit"]);
    }

    #[tokio::test]
    async fn details_without_the_ids_are_fetched_once() {
        let (r, details) = setup_nzbgeek(Some(Provider::NoIds)).await;
        let details = details.unwrap();
        let req = r.requests.create(&ADMIN, search_hit()).await.unwrap();
        assert_eq!(req.state, state::WANTED);
        r.requests.search_now(&req.id).await.unwrap();
        assert_eq!(details.asked(), ["t_hit"], "once per title");
        assert_eq!(r.searches().len(), 2);
    }

    #[tokio::test]
    async fn a_search_hit_show_fetches_its_details_and_searches_by_tvdb_id() {
        let (r, details) = setup_nzbgeek(Some(Provider::Ids)).await;
        let details = details.unwrap();
        let show = NewRequest {
            metadata_id: "t_hit_show".into(),
            library_id: "ls".into(),
            profile_id: None,
            season: Some(1),
            episodes: vec![2],
            ..Default::default()
        };
        r.requests.create(&ADMIN, show).await.unwrap();
        assert_eq!(details.asked(), ["t_hit_show"]);
        let searches = r.searches();
        assert_eq!(searches.len(), 1, "{searches:?}");
        assert_eq!(searches[0].q("t"), "tvsearch");
        assert_eq!(searches[0].q("tvdbid"), "81189");
        assert_eq!(searches[0].q("season"), "1");
        assert_eq!(searches[0].q("ep"), "2");
    }

    #[tokio::test]
    async fn a_provider_failure_still_searches() {
        let (r, details) = setup_nzbgeek(Some(Provider::Down)).await;
        let details = details.unwrap();
        let req = r.requests.create(&ADMIN, search_hit()).await.unwrap();
        assert_eq!(details.asked(), ["t_hit"]);
        let searches = r.searches();
        assert_eq!(searches.len(), 1, "searched with what is known");
        assert_eq!(searches[0].q("t"), "movie");
        assert_eq!(searches[0].q("q"), "The Movie 2021");
        assert_eq!(req.state, state::WANTED);
        assert_eq!(req.reason.as_deref(), Some("no releases were found"));

        // A failed fetch is tried again on the next search.
        r.requests.search_now(&req.id).await.unwrap();
        assert_eq!(details.asked(), ["t_hit", "t_hit"]);
    }

    #[tokio::test]
    async fn no_results_say_no_releases_were_found() {
        let (r, _) = setup_nzbgeek(None).await;
        let req = r.requests.create(&ADMIN, search_hit()).await.unwrap();
        assert_eq!(req.state, state::WANTED);
        assert_eq!(req.reason.as_deref(), Some("no releases were found"));
    }

    /// An indexer that answers its caps and fails every search.
    fn broken(seen: &Seen) -> crate::mock::http::Reply {
        match seen.q("t") {
            "caps" => ok(CAPS),
            _ => crate::mock::http::status(http::StatusCode::INTERNAL_SERVER_ERROR),
        }
    }

    #[tokio::test]
    async fn every_indexer_failing_says_why() {
        let r = setup_with(profile_json(), broken, None).await;
        let req = r.requests.create(&ADMIN, film()).await.unwrap();
        assert_eq!(req.state, state::WANTED);
        let reason = req.reason.unwrap();
        assert!(
            reason.starts_with("every indexer failed: ") && reason.len() > 22,
            "{reason}"
        );

        // One indexer answers with nothing, another fails: nothing was found.
        let (r, _) = setup_nzbgeek(None).await;
        let other = FakeHttp::start(broken).await;
        IndexerStore::new(r._db.db().clone())
            .create_indexer(
                "i2",
                &settings("Broken", "newznab", &other.url()),
                &Secret::new("k"),
                Some(true),
                Timestamp::now(),
            )
            .await
            .unwrap();
        let req = r.requests.create(&ADMIN, search_hit()).await.unwrap();
        assert_eq!(req.reason.as_deref(), Some("no releases were found"));
        assert!(other.seen().iter().any(|s| s.q("t") == "movie"));
    }

    #[tokio::test]
    async fn requests_that_do_not_fit_are_refused() {
        let r = setup(profile_json()).await;
        let mut wrong_library = film();
        wrong_library.library_id = "ls".into();
        assert!(matches!(
            r.requests.create(&ADMIN, wrong_library).await,
            Err(RequestError::Mismatch(_))
        ));
        let mut seasoned_film = film();
        seasoned_film.season = Some(1);
        assert!(matches!(
            r.requests.create(&ADMIN, seasoned_film).await,
            Err(RequestError::Mismatch(_))
        ));
        let show = NewRequest {
            metadata_id: "t_show".into(),
            library_id: "ls".into(),
            profile_id: None,
            season: None,
            episodes: vec![],
            ..Default::default()
        };
        // A show with no season and no known seasons is kept as one record
        // with no season that says why; the sweep tries the split again.
        let mut unknown_seasons = show.clone();
        unknown_seasons.metadata_id = "t_hit_show".into();
        let unsplit = r.requests.create(&ADMIN, unknown_seasons).await.unwrap();
        assert_eq!(unsplit.season, None);
        assert_eq!(unsplit.state, state::WANTED);
        assert_eq!(
            unsplit.reason.as_deref(),
            Some("no seasons are known for this show yet; the periodic search tries again")
        );
        assert!(
            r.searches().is_empty(),
            "nothing to search before the split"
        );
        let mut episode = show.clone();
        episode.metadata_id = "t_episode".into();
        episode.season = Some(1);
        assert!(matches!(
            r.requests.create(&ADMIN, episode).await,
            Err(RequestError::Mismatch(_))
        ));
        let mut unknown = film();
        unknown.metadata_id = "nope".into();
        assert_eq!(
            r.requests.create(&ADMIN, unknown).await.unwrap_err(),
            RequestError::NoTitle
        );
        let mut no_library = film();
        no_library.library_id = "nope".into();
        assert_eq!(
            r.requests.create(&ADMIN, no_library).await.unwrap_err(),
            RequestError::NoLibrary
        );
        let mut no_profile = film();
        no_profile.profile_id = Some("nope".into());
        assert_eq!(
            r.requests.create(&ADMIN, no_profile).await.unwrap_err(),
            RequestError::NoProfile
        );

        // A season request is searched as a TV search.
        let mut season = show;
        season.season = Some(1);
        season.episodes = vec![2];
        let req = r.requests.create(&ADMIN, season).await.unwrap();
        assert_eq!(req.kind, "episode");
        assert_eq!(req.episodes, [2]);
    }

    fn profile_json() -> serde_json::Value {
        serde_json::json!({
            "name": "HD",
            "items": [
                {"qualities": ["webdl-720p"], "allowed": true},
                {"qualities": ["webdl-1080p"], "allowed": true},
            ],
            "cutoff": 1,
            "upgrade_allowed": true,
            "formats": {"min": 0, "cutoff": 0, "min_upgrade": 1},
        })
    }

    #[tokio::test]
    async fn a_request_uses_only_what_its_titles_tags_allow() {
        let r = setup(profile_json()).await;
        let store = IndexerStore::new(r._db.db().clone());
        let mut indexer = store.get_indexer("i1").await.unwrap().row.settings;
        indexer.tags = vec!["kids".into()];
        store
            .update_indexer("i1", &indexer, None, Some(true), Timestamp::now())
            .await
            .unwrap();
        // The film is not in the library yet: it has no tags, so the tagged
        // indexer is not asked.
        let req = r.requests.create(&ADMIN, film()).await.unwrap();
        assert_eq!(req.state, state::WANTED);
        assert!(
            req.reason.as_deref().unwrap_or("").contains("tags"),
            "{:?}",
            req.reason
        );
        assert!(r.searches().is_empty());

        // The film in library `lm`, tagged `kids`: the indexer is asked, but
        // the only client is tagged `4k`, so nothing is grabbed.
        let catalog = crate::catalog::Store::new(r._db.db().clone());
        let mut library = crate::catalog::Library {
            id: "lm".into(),
            name: "Films".into(),
            kind: crate::catalog::KIND_MOVIES.into(),
            root_path: "/films".into(),
            ..Default::default()
        };
        catalog.create_library(&mut library).await.unwrap();
        let mut movie = crate::catalog::Movie {
            library_id: "lm".into(),
            title: "The Movie".into(),
            sort_title: "The Movie".into(),
            year: 2021,
            ..Default::default()
        };
        catalog.create_movie(&mut movie).await.unwrap();
        for sql in [
            "INSERT INTO external_ids (owner_kind, owner_id, provider, external_id) VALUES ('movie', ?, 'tmdb', '603')",
            "INSERT INTO title_tags (title_kind, title_id, tag, added_at) VALUES ('movie', ?, 'kids', 1)",
        ] {
            r._db
                .db()
                .query(sql)
                .bind(movie.id.as_str())
                .execute(r._db.db())
                .await
                .unwrap();
        }
        let mut client = store.get_client("c1").await.unwrap().settings;
        client.tags = vec!["4k".into()];
        store
            .update_client("c1", &client, None, Timestamp::now())
            .await
            .unwrap();
        let req = r.requests.search_now(&req.id).await.unwrap();
        assert_eq!(req.state, state::WANTED);
        assert!(
            req.reason
                .as_deref()
                .unwrap_or("")
                .contains("matches the title's tags"),
            "{:?}",
            req.reason
        );
        assert_eq!(r.searches().len(), 1);

        // The client shares the tag: the grab goes through.
        client.tags = vec!["4k".into(), "kids".into()];
        store
            .update_client("c1", &client, None, Timestamp::now())
            .await
            .unwrap();
        let req = r.requests.search_now(&req.id).await.unwrap();
        assert_eq!(req.state, state::GRABBED, "{:?}", req.reason);
    }

    // --- T8: request options -------------------------------------------------

    fn quick(metadata_id: &str) -> NewRequest {
        NewRequest {
            metadata_id: metadata_id.into(),
            ..Default::default()
        }
    }

    fn with_options(mut new: NewRequest, options: TitleOptions) -> NewRequest {
        new.options = options;
        new
    }

    /// Adds a SABnzbd client on the fake with `priority` and `tags`.
    async fn add_client(r: &R, id: &str, priority: u8, tags: &[&str]) {
        IndexerStore::new(r._db.db().clone())
            .create_client(
                id,
                &ClientSettings {
                    name: format!("SAB {id}"),
                    kind: "sabnzbd".into(),
                    host: "127.0.0.1".into(),
                    port: r.fake.port,
                    use_tls: false,
                    url_base: String::new(),
                    username: String::new(),
                    category: "kownip".into(),
                    priority,
                    enabled: true,
                    remove_completed: true,
                    remove_failed: true,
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
                    tags: tags.iter().map(|t| t.to_string()).collect(),
                    fast_start: Default::default(),
                },
                &Secret::new("k"),
                Timestamp::now(),
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn options_for_an_administrator_list_every_choice_with_the_defaults() {
        let r = setup_zoo().await;
        add_client(&r, "c2", 5, &["anime"]).await;
        let o = r.requests.options(&ADMIN, true, "t_show").await.unwrap();
        assert!(o.advanced);
        assert_eq!(o.kind, "series");
        let libraries: Vec<(&str, bool)> = o
            .libraries
            .iter()
            .map(|l| (l.id.as_str(), l.default))
            .collect();
        assert_eq!(
            libraries,
            [("ls", true), ("lz", false)],
            "show libraries by name"
        );
        assert_eq!(o.libraries[0].profile_id.as_deref(), Some("p1"));
        let profiles: Vec<(&str, &str, bool)> = o
            .profiles
            .iter()
            .map(|p| (p.id.as_str(), p.name.as_str(), p.default))
            .collect();
        assert_eq!(profiles.len(), 1);
        assert_eq!((profiles[0].0, profiles[0].2), ("p1", true));
        // c2 is tagged `anime`; the untagged show may not use it.
        let clients: Vec<(&str, &str, bool)> = o
            .clients
            .iter()
            .map(|c| (c.id.as_str(), c.protocol.as_str(), c.default))
            .collect();
        assert_eq!(clients, [("c1", "usenet", true)]);
        assert_eq!(o.tags, ["anime"]);
        let seasons: Vec<(u32, u32)> = o
            .seasons
            .iter()
            .map(|s| (s.number, s.episode_count))
            .collect();
        assert_eq!(seasons, [(0, 2), (1, 7), (2, 13)]);
        let d = &o.defaults;
        assert_eq!(d.library_id.as_deref(), Some("ls"));
        assert_eq!(d.profile_id.as_deref(), Some("p1"));
        assert_eq!(d.client_id, None);
        assert!(d.search);
        assert_eq!(d.monitor.as_deref(), Some("all"));
        assert_eq!(d.monitor_new_seasons.as_deref(), Some("all"));
        assert_eq!(d.series_type.as_deref(), Some("standard"));
        assert_eq!(d.minimum_availability, None);
        assert_eq!(d.seasons, [1, 2], "every season but the specials");

        let o = r.requests.options(&ADMIN, true, "t_movie").await.unwrap();
        assert_eq!(o.kind, "movie");
        assert_eq!(o.libraries.len(), 1);
        assert_eq!(o.libraries[0].id, "lm");
        assert!(o.seasons.is_empty() && o.defaults.seasons.is_empty());
        assert_eq!(o.defaults.minimum_availability.as_deref(), Some("released"));
        assert_eq!(o.defaults.monitor, None);
    }

    #[tokio::test]
    async fn options_for_a_basic_user_list_only_libraries_and_seasons() {
        let r = setup_zoo().await;
        let o = r
            .requests
            .options(&user("u1"), false, "t_show")
            .await
            .unwrap();
        assert!(!o.advanced);
        let libraries: Vec<(&str, bool)> = o
            .libraries
            .iter()
            .map(|l| (l.id.as_str(), l.default))
            .collect();
        assert_eq!(
            libraries,
            [("lz", true)],
            "only the libraries the user sees"
        );
        assert!(o.profiles.is_empty() && o.clients.is_empty() && o.tags.is_empty());
        assert_eq!(o.seasons.len(), 3);
        assert_eq!(o.defaults.library_id.as_deref(), Some("lz"));
        assert_eq!(o.defaults.seasons, [1, 2]);
        assert_eq!(
            r.requests
                .options(&user("u1"), false, "nope")
                .await
                .unwrap_err(),
            RequestError::NoTitle
        );
    }

    #[tokio::test]
    async fn a_request_with_only_the_title_takes_every_default() {
        let r = setup_zoo().await;
        let film = r.requests.create(&ADMIN, quick("t_movie")).await.unwrap();
        assert_eq!(film.library_id, "lm");
        assert_eq!(film.profile_id, "p1");
        assert_eq!(film.options, TitleOptions::default());
        assert_eq!(
            film.state,
            state::GRABBED,
            "searched at once: {:?}",
            film.reason
        );
        let grab = r
            .grabs
            .get(film.grab_id.as_deref().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(grab.client_id.as_deref(), Some("c1"));

        let shows = r
            .requests
            .create_all(&ADMIN, quick("t_show"))
            .await
            .unwrap();
        let got: Vec<(Option<u32>, &str)> = shows
            .iter()
            .map(|s| (s.season, s.library_id.as_str()))
            .collect();
        assert_eq!(got, [(Some(1), "ls"), (Some(2), "ls")]);
        assert!(shows.iter().all(|s| s.episodes.is_empty()));

        // A user's quick request goes into the library they see.
        let mine = r
            .requests
            .create_all(&user("u1"), quick("t_show"))
            .await
            .unwrap();
        assert!(mine.iter().all(|s| s.library_id == "lz"));
        let mut elsewhere = quick("t_show");
        elsewhere.library_id = "ls".into();
        assert_eq!(
            r.requests.create(&user("u1"), elsewhere).await.unwrap_err(),
            RequestError::NoLibrary
        );
    }

    #[tokio::test]
    async fn several_seasons_make_one_request_each() {
        let r = setup(profile_json()).await;
        let mut new = quick("t_show");
        new.seasons = vec![2, 1, 2];
        let got = r.requests.create_all(&ADMIN, new).await.unwrap();
        let seasons: Vec<Option<u32>> = got.iter().map(|s| s.season).collect();
        assert_eq!(seasons, [Some(1), Some(2)]);

        let mut both = quick("t_show");
        both.season = Some(1);
        both.seasons = vec![2];
        assert!(matches!(
            r.requests.create(&ADMIN, both).await,
            Err(RequestError::Invalid("seasons", _))
        ));
    }

    #[tokio::test]
    async fn a_japanese_animation_defaults_to_the_anime_series_type() {
        let r = setup_zoo().await;
        let standard = r.requests.options(&ADMIN, true, "t_show").await.unwrap();
        assert_eq!(standard.defaults.series_type.as_deref(), Some("standard"));
        let anime = r.requests.options(&ADMIN, true, "t_anime").await.unwrap();
        assert_eq!(anime.defaults.series_type.as_deref(), Some("anime"));

        // A request that names no series_type gets the same inferred one.
        let got = r.requests.create(&ADMIN, quick("t_anime")).await.unwrap();
        assert_eq!(got.options.series_type.as_deref(), Some("anime"));
        let got = r.requests.create(&ADMIN, quick("t_show")).await.unwrap();
        assert_eq!(got.options.series_type.as_deref(), Some("standard"));
        // A series_type the request names is kept.
        let named = with_options(
            quick("t_anime"),
            TitleOptions {
                series_type: Some("standard".into()),
                ..Default::default()
            },
        );
        let got = r.requests.create(&ADMIN, named).await.unwrap();
        assert_eq!(got.options.series_type.as_deref(), Some("standard"));
    }

    #[tokio::test]
    async fn fields_that_do_not_fit_the_kind_are_refused() {
        let r = setup(profile_json()).await;
        for (field, options) in [
            (
                "monitor",
                TitleOptions {
                    monitor: Some("all".into()),
                    ..Default::default()
                },
            ),
            (
                "series_type",
                TitleOptions {
                    series_type: Some("anime".into()),
                    ..Default::default()
                },
            ),
            (
                "monitor_new_seasons",
                TitleOptions {
                    monitor_new_seasons: Some("none".into()),
                    ..Default::default()
                },
            ),
        ] {
            let err = r
                .requests
                .create(&ADMIN, with_options(quick("t_movie"), options))
                .await
                .unwrap_err();
            assert!(
                matches!(err, RequestError::Invalid(f, _) if f == field),
                "{field}: {err:?}"
            );
        }
        let err = r
            .requests
            .create(
                &ADMIN,
                with_options(
                    quick("t_show"),
                    TitleOptions {
                        minimum_availability: Some("released".into()),
                        ..Default::default()
                    },
                ),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, RequestError::Invalid("minimum_availability", _)),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn search_false_runs_no_search() {
        let r = setup(profile_json()).await;
        let req = r
            .requests
            .create(
                &ADMIN,
                with_options(
                    film(),
                    TitleOptions {
                        search: false,
                        ..Default::default()
                    },
                ),
            )
            .await
            .unwrap();
        assert_eq!(req.state, state::WANTED);
        assert!(req.searched_at.is_none());
        assert!(!req.options.search);
        assert!(r.searches().is_empty(), "no search at creation");
        // The periodic search leaves it until its retry interval passed.
        r.requests.sweep_once().await;
        assert!(r.searches().is_empty(), "no search on the next sweep");

        // A user's request with search off is not searched at approval.
        r.requests.cancel(&ADMIN, &req.id).await.unwrap();
        r.requests.set_approval(true);
        let pending = r
            .requests
            .create(
                &user("u1"),
                with_options(
                    film(),
                    TitleOptions {
                        search: false,
                        ..Default::default()
                    },
                ),
            )
            .await
            .unwrap();
        assert_eq!(pending.state, state::PENDING);
        let approved = r.requests.approve(&ADMIN, &pending.id).await.unwrap();
        assert_eq!(approved.state, state::WANTED);
        assert!(r.searches().is_empty(), "no search at approval");
    }

    #[tokio::test]
    async fn the_grab_uses_the_pinned_client() {
        let r = setup(profile_json()).await;
        // c2 ranks below c1: only the pin makes the grab use it.
        add_client(&r, "c2", 9, &[]).await;
        let req = r
            .requests
            .create(
                &ADMIN,
                with_options(
                    film(),
                    TitleOptions {
                        client_id: Some("c2".into()),
                        ..Default::default()
                    },
                ),
            )
            .await
            .unwrap();
        assert_eq!(req.state, state::GRABBED, "{:?}", req.reason);
        let grab = r
            .grabs
            .get(req.grab_id.as_deref().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(grab.client_id.as_deref(), Some("c2"));
        assert_eq!(grab.target.as_ref().unwrap()["client_id"], "c2");
    }

    #[tokio::test]
    async fn a_pin_the_tag_rule_refuses_is_refused_when_requested() {
        let r = setup(profile_json()).await;
        add_client(&r, "c3", 9, &["anime"]).await;
        let pin = |tags: Vec<String>, client: &str| TitleOptions {
            client_id: Some(client.into()),
            tags,
            ..Default::default()
        };
        // The untagged film may not use the `anime` client.
        let err = r
            .requests
            .create(&ADMIN, with_options(film(), pin(Vec::new(), "c3")))
            .await
            .unwrap_err();
        assert!(
            matches!(err, RequestError::Invalid("client_id", _)),
            "{err:?}"
        );
        let err = r
            .requests
            .create(&ADMIN, with_options(film(), pin(Vec::new(), "nope")))
            .await
            .unwrap_err();
        assert!(
            matches!(err, RequestError::Invalid("client_id", _)),
            "{err:?}"
        );
        assert!(r
            .requests
            .store()
            .list(&Default::default())
            .await
            .unwrap()
            .items
            .is_empty());

        // The request's own tag lets it, and the grab goes there.
        let req = r
            .requests
            .create(
                &ADMIN,
                with_options(film(), pin(vec!["anime".into()], "c3")),
            )
            .await
            .unwrap();
        assert_eq!(req.state, state::GRABBED, "{:?}", req.reason);
        let grab = r
            .grabs
            .get(req.grab_id.as_deref().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(grab.client_id.as_deref(), Some("c3"));
        assert_eq!(
            grab.target.as_ref().unwrap()["tags"],
            serde_json::json!(["anime"])
        );
    }

    #[tokio::test]
    async fn a_folder_the_library_holds_is_taken() {
        let r = setup(profile_json()).await;
        let root = r.films.path();
        std::fs::create_dir_all(root.join("Taken")).unwrap();
        std::fs::write(root.join("Taken/old.mkv"), b"x").unwrap();
        std::fs::write(root.join("A file"), b"x").unwrap();
        std::fs::create_dir_all(root.join("Empty")).unwrap();
        let folder = |name: &str| TitleOptions {
            folder: Some(name.into()),
            search: false,
            ..Default::default()
        };
        for taken in ["Taken", "A file"] {
            assert_eq!(
                r.requests
                    .create(&ADMIN, with_options(film(), folder(taken)))
                    .await
                    .unwrap_err(),
                RequestError::FolderTaken(taken.into()),
                "{taken}"
            );
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("Empty"), root.join("Link")).unwrap();
            assert_eq!(
                r.requests
                    .create(&ADMIN, with_options(film(), folder("Link")))
                    .await
                    .unwrap_err(),
                RequestError::FolderTaken("Link".into()),
            );
        }
        for free in ["Empty", "New Name"] {
            let req = r
                .requests
                .create(&ADMIN, with_options(film(), folder(free)))
                .await
                .unwrap();
            assert_eq!(req.options.folder.as_deref(), Some(free));
            r.requests.cancel(&ADMIN, &req.id).await.unwrap();
        }
    }

    #[tokio::test]
    async fn the_grab_target_carries_the_folder() {
        let r = setup(profile_json()).await;
        let req = r
            .requests
            .create(
                &ADMIN,
                with_options(
                    film(),
                    TitleOptions {
                        folder: Some("My Film".into()),
                        ..Default::default()
                    },
                ),
            )
            .await
            .unwrap();
        let grab = r
            .grabs
            .get(req.grab_id.as_deref().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(grab.target.as_ref().unwrap()["folder"], "My Film");
    }
    // --- One open request per season; the POST saves and adds ------------

    /// A setup whose provider does `provider` when asked for details.
    async fn setup_details(provider: Provider) -> (R, Arc<FakeDetails>) {
        let titles = Arc::new(FakeTitles::default());
        let details = Arc::new(FakeDetails {
            titles: Arc::clone(&titles),
            provider,
            asked: Mutex::new(Vec::new()),
            refreshed: Mutex::new(Vec::new()),
        });
        let r = setup_with(
            profile_json(),
            responder,
            Some((titles, Arc::clone(&details) as Arc<dyn TitleDetails>)),
        )
        .await;
        (r, details)
    }

    /// The open requests of `metadata_id`, by season.
    async fn open_of(r: &R, metadata_id: &str) -> Vec<crate::acquisition::requests::RequestRecord> {
        let mut open = RequestStore::new(r._db.db().clone())
            .open_for_title(metadata_id)
            .await
            .unwrap();
        open.sort_by_key(|r| r.season);
        open
    }

    fn season_of(metadata_id: &str, season: u32, episodes: &[u32]) -> NewRequest {
        NewRequest {
            metadata_id: metadata_id.into(),
            season: Some(season),
            episodes: episodes.to_vec(),
            options: TitleOptions {
                search: false,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn the_migration_cancels_newer_duplicates_and_the_index_stops_them() {
        let r = setup(profile_json()).await;
        let db = r._db.db().clone();
        let store = RequestStore::new(db.clone());
        let base = r
            .requests
            .create(&ADMIN, season_of("t_show", 1, &[]))
            .await
            .unwrap();
        // A second open record for the same season is refused.
        let mut dup = base.clone();
        dup.id = "dup".into();
        assert!(store.insert(&dup).await.is_err(), "the index stops it");
        let mut closed = dup.clone();
        closed.state = state::CANCELLED.into();
        store.insert(&closed).await.unwrap();

        // Data from before the index: duplicates, cancelled newest first.
        db.query("DROP INDEX requests_open_unique")
            .execute(&db)
            .await
            .unwrap();
        for (id, at, season) in [
            ("d2", 2, Some(1)),
            ("d3", 3, Some(1)),
            ("n1", 1, None),
            ("n2", 2, None),
        ] {
            let mut d = base.clone();
            d.id = id.into();
            d.season = season;
            d.created_at = Timestamp(base.created_at.0 + at);
            store.insert(&d).await.unwrap();
        }
        let sql: String = include_str!("../../migrations/0055_request_dedupe.sql")
            .lines()
            .filter(|l| !l.trim_start().starts_with("--"))
            .collect::<Vec<_>>()
            .join("\n");
        for statement in sql.split(';').filter(|s| !s.trim().is_empty()) {
            db.query(statement).execute(&db).await.unwrap();
        }
        let open: Vec<(String, Option<u32>)> = open_of(&r, "t_show")
            .await
            .into_iter()
            .map(|o| (o.id, o.season))
            .collect();
        assert_eq!(open, [("n1".to_string(), None), (base.id.clone(), Some(1))]);
        for id in ["d2", "d3", "n2"] {
            let got = store.get(id).await.unwrap().unwrap();
            assert_eq!(
                (got.state.as_str(), got.reason.as_deref()),
                (state::CANCELLED, Some("duplicate")),
                "{id}"
            );
        }
        assert!(store.insert(&dup).await.is_err(), "the index is back");
    }

    #[tokio::test]
    async fn a_second_request_for_a_season_widens_the_open_one() {
        let r = setup(profile_json()).await;
        let first = r
            .requests
            .create(&ADMIN, season_of("t_show", 1, &[3]))
            .await
            .unwrap();
        assert_eq!(first.episodes, [3]);
        let more = r
            .requests
            .create(&ADMIN, season_of("t_show", 1, &[1, 3]))
            .await
            .unwrap();
        assert_eq!(more.id, first.id, "the open request is widened");
        assert_eq!(more.episodes, [1, 3]);
        let whole = r
            .requests
            .create(&ADMIN, season_of("t_show", 1, &[]))
            .await
            .unwrap();
        assert_eq!(whole.id, first.id);
        assert!(whole.episodes.is_empty(), "the whole season wins");
        let covered = r
            .requests
            .create(&ADMIN, season_of("t_show", 1, &[2]))
            .await
            .unwrap();
        assert_eq!(covered.id, first.id);
        assert!(covered.episodes.is_empty());
        // Another season is its own request.
        let other = r
            .requests
            .create(&ADMIN, season_of("t_show", 2, &[]))
            .await
            .unwrap();
        assert_ne!(other.id, first.id);
        assert_eq!(open_of(&r, "t_show").await.len(), 2);
        assert!(r.searches().is_empty());
    }

    #[tokio::test]
    async fn concurrent_requests_for_one_season_make_one_record() {
        let r = setup(profile_json()).await;
        let admin = ADMIN;
        let (a, b) = tokio::join!(
            r.requests.create(&admin, season_of("t_show", 1, &[1])),
            r.requests.create(&admin, season_of("t_show", 1, &[2])),
        );
        let (a, b) = (a.unwrap(), b.unwrap());
        assert_eq!(a.id, b.id);
        let open = open_of(&r, "t_show").await;
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].episodes, [1, 2]);

        let (a, b) = tokio::join!(
            r.requests.create(&admin, film()),
            r.requests.create(&admin, film()),
        );
        let (made, refused) = if a.is_ok() { (a, b) } else { (b, a) };
        assert_eq!(refused.unwrap_err(), RequestError::Exists(made.unwrap().id));
    }

    #[tokio::test]
    async fn a_series_in_the_library_keeps_its_type() {
        let (r, details) = setup_details(Provider::Ids).await;
        r.titles
            .library
            .lock()
            .unwrap()
            .push((("t_show".into(), "ls".into()), Some("anime".into())));
        let mut new = season_of("t_show", 1, &[]);
        new.library_id = "ls".into();
        let got = r.requests.create(&ADMIN, new).await.unwrap();
        assert_eq!(got.options.series_type.as_deref(), Some("anime"));
        assert_eq!(
            r.titles.in_library("t_show", "ls"),
            Some(Some("anime".into()))
        );
        assert!(
            details.refreshed.lock().unwrap().is_empty(),
            "not added: no refresh"
        );
    }

    #[tokio::test]
    async fn the_post_adds_the_title_and_the_later_step_splits_and_searches() {
        let (r, details) = setup_details(Provider::Ids).await;
        let new = NewRequest {
            metadata_id: "t_new_show".into(),
            library_id: "ls".into(),
            ..Default::default()
        };
        let (made, task) = r.requests.create_now(&ADMIN, new).await.unwrap();
        // The answer: one record with no season, the title in the library,
        // and no provider call or search yet.
        assert!(details.asked().is_empty(), "no provider call in the POST");
        assert!(r.searches().is_empty(), "no search in the POST");
        assert_eq!(made.records.len(), 1);
        let quick = &made.records[0];
        assert_eq!((quick.season, quick.state.as_str()), (None, state::WANTED));
        assert_eq!(made.title_id.as_deref(), Some("row_t_new_show_ls"));
        assert!(made.title_added && made.searching);
        assert_eq!(
            r.titles.in_library("t_new_show", "ls"),
            Some(Some("standard".into())),
            "added at once, with the default type"
        );

        task.expect("a later step").await.unwrap();
        assert_eq!(details.asked(), ["t_new_show"]);
        assert_eq!(*details.refreshed.lock().unwrap(), ["row_t_new_show_ls"]);
        assert_eq!(
            r.titles.in_library("t_new_show", "ls"),
            Some(Some("anime".into())),
            "the later step sets the type from the details"
        );
        let open = open_of(&r, "t_new_show").await;
        let seasons: Vec<Option<u32>> = open.iter().map(|o| o.season).collect();
        assert_eq!(seasons, [Some(1), Some(2)], "every season but the specials");
        assert_eq!(open[0].id, quick.id, "the record becomes the first season");
        assert!(open
            .iter()
            .all(|o| o.options.series_type.as_deref() == Some("anime")));
        let searched: Vec<String> = r
            .searches()
            .iter()
            .map(|s| s.q("season").to_string())
            .collect();
        assert!(
            searched.contains(&"1".to_string()) && searched.contains(&"2".to_string()),
            "{searched:?}"
        );
    }

    #[tokio::test]
    async fn a_season_request_while_the_quick_one_is_open_is_covered() {
        // The provider is down: the record with no season stays open.
        let (r, _details) = setup_details(Provider::Down).await;
        let new = |season: Option<u32>| NewRequest {
            metadata_id: "t_new_show".into(),
            library_id: "ls".into(),
            season,
            ..Default::default()
        };
        let (made, task) = r.requests.create_now(&ADMIN, new(None)).await.unwrap();
        task.unwrap().await.unwrap();
        let quick = r
            .requests
            .get_for(&ADMIN, &made.records[0].id)
            .await
            .unwrap();
        assert_eq!((quick.season, quick.state.as_str()), (None, state::WANTED));
        assert_eq!(
            quick.reason.as_deref(),
            Some("no seasons are known for this show yet; the periodic search tries again")
        );
        assert_eq!(
            r.titles.in_library("t_new_show", "ls"),
            Some(Some("standard".into())),
            "the series stays in the library"
        );

        for again in [new(Some(2)), new(None)] {
            let (got, task) = r.requests.create_now(&ADMIN, again).await.unwrap();
            assert_eq!(got.records[0].id, quick.id, "covered by the open record");
            assert!(got.changed.is_empty() && task.is_none() && !got.searching);
        }
        // The specials are not in it.
        let (specials, _) = r.requests.create_now(&ADMIN, new(Some(0))).await.unwrap();
        assert_ne!(specials.records[0].id, quick.id);
        assert_eq!(open_of(&r, "t_new_show").await.len(), 2);
    }

    #[tokio::test]
    async fn a_pending_request_adds_nothing_until_approved() {
        let (r, details) = setup_details(Provider::Ids).await;
        r.requests.set_approval(true);
        let new = NewRequest {
            metadata_id: "t_new_show".into(),
            library_id: "ls".into(),
            ..Default::default()
        };
        let (made, task) = r.requests.create_now(&user("u1"), new).await.unwrap();
        assert_eq!(made.records[0].state, state::PENDING);
        assert!(task.is_none() && !made.searching && made.title_id.is_none());
        assert_eq!(r.titles.in_library("t_new_show", "ls"), None);

        let (approved, title_id, task) = r
            .requests
            .approve_now(&ADMIN, &made.records[0].id)
            .await
            .unwrap();
        assert_eq!(approved.state, state::WANTED);
        assert_eq!(title_id.as_deref(), Some("row_t_new_show_ls"));
        assert!(r.titles.in_library("t_new_show", "ls").is_some());
        assert!(details.asked().is_empty() && r.searches().is_empty());
        task.unwrap().await.unwrap();
        let seasons: Vec<Option<u32>> = open_of(&r, "t_new_show")
            .await
            .iter()
            .map(|o| o.season)
            .collect();
        assert_eq!(seasons, [Some(1), Some(2)]);
        assert_eq!(
            r.titles.in_library("t_new_show", "ls"),
            Some(Some("anime".into()))
        );
    }
}

// --- on-demand imports -----------------------------------------------------

mod on_demand {
    use super::*;
    use crate::acquisition::import::{
        Importer, Libraries, LibraryRoot, StreamFile, StreamFiles, Target,
    };
    use crate::admin::naming::store::Store as NamingStore;
    use crate::storage::stream::Marker;
    use async_trait::async_trait;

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

    struct Files;

    #[async_trait]
    impl StreamFiles for Files {
        async fn files(&self, output: &str) -> Result<Vec<StreamFile>, String> {
            assert_eq!(output, "kownip-stream:torrent:abc");
            let file = |index: usize, path: &str, size: u64| StreamFile {
                path: path.into(),
                size,
                marker: Marker::Torrent {
                    hash: "abc".into(),
                    file: index,
                    size,
                    name: path.into(),
                },
            };
            Ok(vec![
                file(0, "Release/sample.mkv", 1000),
                file(1, "Release/release.mkv", 5_000_000_000),
                file(2, "Release/release.nfo", 10),
            ])
        }
    }

    #[tokio::test]
    async fn an_on_demand_download_imports_as_a_marker() {
        let db = dbtest::open_test_db().await;
        let library = tempfile::tempdir().unwrap();
        let importer = Importer::new(
            Arc::new(Libs(library.path().to_str().unwrap().into())),
            NamingStore::new(db.db().clone()),
            QualityStore::new(db.db().clone()),
            None,
        )
        .with_streams(Arc::new(Files));
        let target = Target::Movie {
            title_id: None,
            library_id: "lm".into(),
            title: "The Movie".into(),
            year: Some(2021),
            imdb_id: None,
            tmdb_id: None,
            folder: None,
            tags: Vec::new(),
            client_id: None,
        };
        let imported = importer
            .import(
                Some(&target),
                "kownip-stream:torrent:abc",
                "The.Movie.2021.1080p.WEB-DL-GRP",
                Protocol::Torrent,
            )
            .await
            .unwrap();
        assert_eq!(imported.files.len(), 1);
        let path = &imported.files[0];
        assert!(
            path.to_str().unwrap().ends_with(".kownip-stream"),
            "{path:?}"
        );
        assert!(path.starts_with(library.path().join("The Movie (2021)")));
        let marker: Marker = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(
            marker,
            Marker::Torrent {
                hash: "abc".into(),
                file: 1,
                size: 5_000_000_000,
                name: "Release/release.mkv".into()
            }
        );
        // Again: the same marker counts as done.
        importer
            .import(
                Some(&target),
                "kownip-stream:torrent:abc",
                "The.Movie.2021.1080p.WEB-DL-GRP",
                Protocol::Torrent,
            )
            .await
            .unwrap();
    }
}

// --- D8: approval switch and library defaults ---------------------------

mod request_settings {
    use super::*;
    use crate::acquisition::grab::{GrabStore, Grabber};
    use crate::acquisition::import::{Libraries, LibraryRoot};
    use crate::acquisition::requests::{
        state, Actor, NewRequest, RequestStore, Requests, TitleFacts, Titles,
    };
    use async_trait::async_trait;

    struct OneTitle;

    #[async_trait]
    impl Titles for OneTitle {
        async fn title(&self, id: &str) -> Result<Option<TitleFacts>, String> {
            Ok((id == "t").then(|| TitleFacts {
                kind: "movie".into(),
                title: "The Movie".into(),
                year: Some(2021),
                tmdb_id: Some(603),
                runtime_minutes: Some(100.0),
                imdb_id: Some("tt0133093".into()),
                tvdb_id: None,
                detailed: true,
                anime: false,
            }))
        }
        async fn set_wanted(&self, _: &str, _: bool) -> Result<(), String> {
            Ok(())
        }
    }

    struct Lib;

    #[async_trait]
    impl Libraries for Lib {
        async fn library_root(&self, _: &str) -> Result<Option<LibraryRoot>, String> {
            Ok(Some(LibraryRoot {
                root_path: "/films".into(),
                kind: "movies".into(),
            }))
        }
    }

    fn profile(name: &str) -> Profile {
        serde_json::from_value(serde_json::json!({
            "name": name,
            "items": [{"qualities": ["webdl-1080p"], "allowed": true}],
            "cutoff": 0,
            "upgrade_allowed": false,
            "formats": {"min": 0, "cutoff": 0, "min_upgrade": 1},
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn approval_off_and_a_library_default_profile() {
        let db = dbtest::open_test_db().await;
        db.db()
            .query("INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES (?, ?, ?, ?, ?)")
            .bind("lm")
            .bind("Films")
            .bind("movies")
            .bind("/films")
            .bind(0i64)
            .execute(db.db())
            .await
            .unwrap();
        let quality = QualityStore::new(db.db().clone());
        quality
            .create_profile("pa", &profile("A first"), Timestamp::now())
            .await
            .unwrap();
        quality
            .create_profile("pz", &profile("Z last"), Timestamp::now())
            .await
            .unwrap();
        let clients = IndexerStore::new(db.db().clone());
        let requests = Requests::new(
            RequestStore::new(db.db().clone()),
            Arc::new(OneTitle),
            Arc::new(Lib),
            quality.clone(),
            Searcher::new(clients.clone(), quality, crate::indexer::Outbound::new()),
            Grabber::new(
                clients.clone(),
                GrabStore::new(db.db().clone()),
                crate::acquisition::poll::PollWaker::default(),
            ),
            crate::platform::background::Background::new(),
        )
        .with_library_defaults(clients.clone());
        let user = Actor {
            id: "u".into(),
            is_admin: false,
        };
        let new = || NewRequest {
            metadata_id: "t".into(),
            library_id: "lm".into(),
            profile_id: None,
            season: None,
            episodes: vec![],
            ..Default::default()
        };
        let first = requests.create(&user, new()).await.unwrap();
        assert_eq!(first.state, state::PENDING);
        assert_eq!(first.profile_id, "pa", "no default: the first by name");
        requests.decline(&first.id, None).await.unwrap();

        clients.set_library_profile("lm", "pz").await.unwrap();
        requests.set_approval(false);
        let second = requests.create(&user, new()).await.unwrap();
        assert_eq!(second.profile_id, "pz", "the library's default");
        assert_eq!(
            second.state,
            state::WANTED,
            "approval is off: searched at once"
        );
        assert_eq!(
            second.reason.as_deref(),
            Some("no indexer is enabled for automatic search and allowed by the title's tags")
        );
    }
}

#[test]
fn a_request_subject_names_the_title_and_what_is_asked() {
    use super::requests::{request_subject, RequestRecord};
    let record = |kind: &str, season: Option<u32>, episodes: &[u32]| RequestRecord {
        id: "r".into(),
        user_id: "u".into(),
        metadata_id: "m".into(),
        kind: kind.into(),
        library_id: "l".into(),
        profile_id: "p".into(),
        season,
        episodes: episodes.to_vec(),
        state: "wanted".into(),
        reason: None,
        grab_id: None,
        approved_by: None,
        searched_at: None,
        created_at: Timestamp(0),
        updated_at: Timestamp(0),
        options: Default::default(),
        job_id: None,
        retry_at: None,
        retry_count: 0,
    };
    for (title, year, r, want) in [
        (
            "Dune",
            Some(2021),
            record("movie", None, &[]),
            "Dune (2021)",
        ),
        ("Dune", None, record("movie", None, &[]), "Dune"),
        (
            "Severance",
            Some(2022),
            record("episode", Some(2), &[]),
            "Severance · Season 2",
        ),
        (
            "Severance",
            None,
            record("episode", Some(2), &[4]),
            "Severance · S02E04",
        ),
        (
            "Severance",
            None,
            record("episode", Some(2), &[4, 5, 6]),
            "Severance · Season 2 · 3 episodes",
        ),
        (
            "Severance",
            None,
            record("episode", Some(0), &[]),
            "Severance · Specials",
        ),
        (
            "Severance",
            None,
            record("episode", None, &[]),
            "Severance · All seasons",
        ),
    ] {
        assert_eq!(request_subject(title, year, &r), want);
    }
}
