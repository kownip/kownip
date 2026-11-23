//! Search tests against fake Newznab and Torznab feeds.

use std::sync::{Arc, Mutex};

use serde_json::json;

use super::search::*;
use crate::admin::acquisition::model::IndexerSettings;
use crate::admin::acquisition::store::Store as IndexerStore;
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
        searcher: Searcher::new(
            indexers.clone(),
            quality,
            crate::indexer::client::http_client(),
        ),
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
        .create_indexer("i1", &settings("Usenet", "newznab", &nzb.url()), &key, now)
        .await
        .unwrap();
    s.indexers
        .create_indexer("i2", &settings("Tracker", "torznab", &tor.url()), &key, now)
        .await
        .unwrap();
    s.indexers
        .create_indexer(
            "i3",
            &settings("Down", "newznab", &format!("http://127.0.0.1:{down}")),
            &key,
            now,
        )
        .await
        .unwrap();
    let mut disabled = settings("Off", "newznab", &off.url());
    disabled.enable_interactive_search = false;
    s.indexers
        .create_indexer("i4", &disabled, &key, now)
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
        .create_indexer("i1", &manual_only, &Secret::new("k"), Timestamp::now())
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
    use crate::acquisition::grab::{state, GrabError, GrabRequest, GrabStore, Grabber};
    use crate::admin::acquisition::model::ClientSettings;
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
        }
    }

    struct G {
        grabber: Grabber,
        grabs: GrabStore,
        fake: FakeHttp,
        _db: dbtest::TestDb,
    }

    async fn setup(clients: &[ClientSettings]) -> G {
        let fake = FakeHttp::start(responder).await;
        let db = dbtest::open_test_db().await;
        let store = IndexerStore::new(db.db().clone());
        for (n, c) in clients.iter().enumerate() {
            let mut c = c.clone();
            c.port = fake.port;
            store
                .create_client(&format!("c{n}"), &c, &Secret::new("key"), Timestamp::now())
                .await
                .unwrap();
        }
        let grabs = GrabStore::new(db.db().clone());
        G {
            grabber: Grabber::new(store, grabs.clone()),
            grabs,
            fake,
            _db: db,
        }
    }

    fn request(g: &G, protocol: Protocol, path: Option<&str>) -> GrabRequest {
        GrabRequest {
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
