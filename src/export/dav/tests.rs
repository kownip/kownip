//! The WebDAV server: the switch, Basic auth, PROPFIND, GET and HEAD
//! through the byte server, refused methods and paths, escaping, and that
//! listing never touches a source.

use std::collections::{BTreeMap, HashMap};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use http::{header, Method, StatusCode};
use http_body_util::BodyExt as _;

use super::library::Library;
use super::{parse, xml, Dav, Switch, ALLOW, ALLOW_FOLDER, CHALLENGE};
use crate::export::bytes::{self, REASON_HEADER};
use crate::export::keys::Keys;
use crate::playback::mediabytes::Counter;
use moss_catalog::Store;
use moss_platform::db::dbtest::TestDb;
use moss_platform::identity;
use moss_platform::timestamp::Timestamp;
use moss_vodengine::storage::stream::{Marker, OpenError, Opener, Stream, Unavailable};

/// The catalog time of every file.
const MTIME: Timestamp = Timestamp(1_700_000_000_000);

/// [`MTIME`] as `getlastmodified` and `creationdate` show it.
const MTIME_HTTP: &str = "Tue, 14 Nov 2023 22:13:20 GMT";
const MTIME_RFC3339: &str = "2023-11-14T22:13:20Z";

/// A file name with every character an href or XML must escape.
const ODD: &str = "Odd #1 % & <b> \"q\" 'a' Ünï 字.mkv";

/// The bytes of the Heat file on disk.
const HEAT: &[u8] = b"heat bytes 0123456789";
const HEAT_PATH: &str = "/dav/library/Films/Heat%20(1995)/Heat%20(1995).mkv";

/// The season folder, and its on-disk and on-demand episodes.
const SEASON: &str = "/dav/library/Shows/Lost/Season%2001/";
const ONE: &str = "/dav/library/Shows/Lost/Season%2001/Lost%20S01E01.mkv";
const TWO: &str = "/dav/library/Shows/Lost/Season%2001/Lost%20S01E02.mp4";

/// The bytes of the on-demand episode's stream.
fn stream_bytes() -> Vec<u8> {
    (0..5000u32).map(|i| (i % 199) as u8).collect()
}

/// Libraries per user; every other user sees none.
struct Grants(HashMap<String, Vec<String>>);

#[async_trait::async_trait]
impl identity::Access for Grants {
    async fn libraries(&self, user_id: &str) -> Result<Vec<String>, identity::Error> {
        Ok(self.0.get(user_id).cloned().unwrap_or_default())
    }
}

/// An opener that counts every call, serving [`stream_bytes`] or failing
/// with `gone`.
struct Source {
    calls: AtomicUsize,
    gone: Mutex<Option<Unavailable>>,
    runtime: tokio::runtime::Handle,
}

impl Source {
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl Opener for Source {
    async fn check(&self, _marker: &Marker) -> Result<(), Unavailable> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match *self.gone.lock().expect("gone") {
            Some(reason) => Err(reason),
            None => Ok(()),
        }
    }

    fn open(
        &self,
        _marker: &Marker,
    ) -> Result<(Pin<Box<dyn Stream>>, tokio::runtime::Handle), OpenError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(reason) = *self.gone.lock().expect("gone") {
            return Err(OpenError::Unavailable(reason));
        }
        Ok((
            Box::pin(std::io::Cursor::new(stream_bytes())),
            self.runtime.clone(),
        ))
    }
}

/// Two users (`u-admin`, an admin, and `u-bob`, who may see only "Films")
/// and two libraries:
///
/// - Films: `Heat (1995)/Heat (1995).mkv` and `Odd & Co/<ODD>`;
/// - Shows: `Lost/Season 01/Lost S01E01.mkv` and the on-demand
///   `Lost/Season 01/Lost S01E02.kownip-stream` (served as `... .mp4`).
struct Fixture {
    db: TestDb,
    store: Arc<Store>,
    keys: Keys,
    switch: Arc<Switch>,
    dav: Dav,
    source: Arc<Source>,
    films_root: tempfile::TempDir,
    shows_root: tempfile::TempDir,
    films: String,
    heat: String,
}

impl Fixture {
    async fn new() -> Fixture {
        let db = moss_platform::db::dbtest::open_test_db().await;
        for (id, username, admin) in [("u-admin", "admin", true), ("u-bob", "bob", false)] {
            db.db()
                .query(
                    "INSERT INTO users (id, username, display_name, is_admin, created_at, updated_at) \
                     VALUES (?, ?, ?, ?, 0, 0)",
                )
                .bind(id)
                .bind(username)
                .bind(username)
                .bind(admin)
                .execute(db.db())
                .await
                .expect("user");
        }
        let store = Arc::new(Store::new(db.db().clone()));
        let films_root = tempfile::tempdir().expect("root");
        let shows_root = tempfile::tempdir().expect("root");
        let films = add_library(&store, "Films", films_root.path()).await;
        let shows = add_library(&store, "Shows", shows_root.path()).await;
        let heat = add_file(
            &store,
            &films,
            films_root.path(),
            "Heat (1995)/Heat (1995).mkv",
            HEAT,
            HEAT.len() as i64,
        )
        .await;
        add_file(
            &store,
            &films,
            films_root.path(),
            &format!("Odd & Co/{ODD}"),
            b"odd",
            3,
        )
        .await;
        add_file(
            &store,
            &shows,
            shows_root.path(),
            "Lost/Season 01/Lost S01E01.mkv",
            b"lost one",
            8,
        )
        .await;
        let marker = Marker::Torrent {
            hash: "abc".into(),
            file: 3,
            size: 5000,
            name: "Lost.S01E02/lost.s01e02.mp4".into(),
        };
        let two = add_file(
            &store,
            &shows,
            shows_root.path(),
            "Lost/Season 01/Lost S01E02.kownip-stream",
            serde_json::to_string(&marker).expect("marker").as_bytes(),
            5000,
        )
        .await;
        // The scan records the marker's source and release name.
        moss_vodengine::storage::stream_sources::record(db.db(), &two, &marker, 1)
            .await
            .expect("record");

        let source = Arc::new(Source {
            calls: AtomicUsize::new(0),
            gone: Mutex::new(None),
            runtime: tokio::runtime::Handle::current(),
        });
        let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> =
            Arc::new(|| Timestamp(1_800_000_000_000));
        let grants = Grants(HashMap::from([("u-bob".to_string(), vec![films.clone()])]));
        let library = Library::new(
            Arc::clone(&store),
            Some(Arc::new(grants)),
            Counter::new(None),
            Some(Arc::clone(&source) as Arc<dyn Opener>),
        );
        let switch = Arc::new(Switch::new(true));
        let keys = Keys::new(db.db().clone());
        let dav = Dav::new(
            Arc::clone(&switch),
            keys.clone(),
            vec![Arc::new(library)],
            clock,
        );
        Fixture {
            db,
            store,
            keys,
            switch,
            dav,
            source,
            films_root,
            shows_root,
            films,
            heat,
        }
    }

    /// A new key for `user_id`; returns its id and secret.
    async fn key(&self, user_id: &str) -> (String, String) {
        let (key, secret) = self
            .keys
            .create("player", user_id, Timestamp(1_000))
            .await
            .expect("key");
        (key.id, secret.reveal().to_string())
    }

    /// Sends `method path` signed in with `secret` (none for `None`), with
    /// `headers` and `body`.
    async fn send(
        &self,
        method: &str,
        path: &str,
        secret: Option<&str>,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Response {
        let mut builder = Request::builder()
            .method(Method::from_bytes(method.as_bytes()).expect("method"))
            .uri(path);
        if let Some(secret) = secret {
            builder = builder.header(header::AUTHORIZATION, basic("infuse", secret));
        }
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = builder.body(Body::from(body.to_vec())).expect("request");
        self.dav.handle(request).await
    }

    /// PROPFIND `path` at `depth` with no body; returns the status and the
    /// listing (empty unless 207).
    async fn propfind(&self, path: &str, secret: &str, depth: &str) -> (StatusCode, Listing) {
        let response = self
            .send("PROPFIND", path, Some(secret), &[("depth", depth)], b"")
            .await;
        let status = response.status();
        if status != StatusCode::MULTI_STATUS {
            return (status, Listing::default());
        }
        assert_eq!(
            header_of(&response, header::CONTENT_TYPE),
            xml::CONTENT_TYPE
        );
        (status, Listing::parse(&text_of(response).await))
    }

    /// Every entry of a depth-1 walk from `/dav/`, each once, by href.
    async fn walk(&self, secret: &str) -> Vec<Entry> {
        let mut seen = Vec::new();
        let mut queue = vec!["/dav/".to_string()];
        while let Some(path) = queue.pop() {
            let (status, listing) = self.propfind(&path, secret, "1").await;
            assert_eq!(status, StatusCode::MULTI_STATUS, "{path}");
            let mut entries = listing.0.into_iter();
            seen.extend(entries.next());
            for entry in entries {
                if entry.collection {
                    queue.push(entry.href.clone());
                } else {
                    seen.push(entry);
                }
            }
        }
        seen.sort_by(|a, b| a.href.cmp(&b.href));
        seen
    }
}

/// `Authorization: Basic` for `user` and `password`.
fn basic(user: &str, password: &str) -> String {
    format!("Basic {}", STANDARD.encode(format!("{user}:{password}")))
}

/// A movie library `name` at `root`; returns its id.
async fn add_library(store: &Store, name: &str, root: &std::path::Path) -> String {
    let mut library = moss_catalog::Library {
        name: name.to_string(),
        kind: moss_catalog::KIND_MOVIES.to_string(),
        root_path: root.to_string_lossy().into_owned(),
        ..moss_catalog::Library::default()
    };
    store.create_library(&mut library).await.expect("library");
    library.id
}

/// A movie file `rel` in `library` holding `bytes` on disk, with the
/// catalog size `size`; returns its id.
async fn add_file(
    store: &Store,
    library: &str,
    root: &std::path::Path,
    rel: &str,
    bytes: &[u8],
    size: i64,
) -> String {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    std::fs::write(&path, bytes).expect("write");
    let mut movie = moss_catalog::Movie {
        library_id: library.to_string(),
        title: rel.to_string(),
        sort_title: rel.to_string(),
        ..moss_catalog::Movie::default()
    };
    store.create_movie(&mut movie).await.expect("movie");
    let mut file = moss_catalog::VideoFile {
        owner_kind: moss_catalog::OWNER_MOVIE.to_string(),
        owner_id: movie.id.clone(),
        library_id: library.to_string(),
        rel_path: rel.to_string(),
        size,
        mtime: MTIME,
        version: "v1".to_string(),
        ..moss_catalog::VideoFile::default()
    };
    store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("file");
    file.id
}

fn header_of(response: &Response, name: impl header::AsHeaderName) -> &str {
    response
        .headers()
        .get(name)
        .map(|value| value.to_str().expect("ascii"))
        .unwrap_or_default()
}

async fn body_of(response: Response) -> Vec<u8> {
    response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec()
}

async fn text_of(response: Response) -> String {
    String::from_utf8(body_of(response).await).expect("utf-8")
}

/// One `<D:response>` of a multistatus.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Entry {
    href: String,
    collection: bool,
    /// Every property, by local name (`resourcetype` is empty text).
    props: BTreeMap<String, String>,
    status: String,
}

impl Entry {
    fn prop(&self, name: &str) -> &str {
        self.props.get(name).map_or("", String::as_str)
    }
}

/// A parsed multistatus.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Listing(Vec<Entry>);

impl Listing {
    fn parse(text: &str) -> Listing {
        let document = roxmltree::Document::parse(text).expect("well-formed multistatus");
        let root = document.root_element();
        assert_eq!(root.tag_name().namespace(), Some("DAV:"));
        assert_eq!(root.tag_name().name(), "multistatus");
        let dav = |node: &roxmltree::Node, name: &str| {
            node.tag_name().namespace() == Some("DAV:") && node.tag_name().name() == name
        };
        let mut out = Vec::new();
        for response in root.children().filter(|n| dav(n, "response")) {
            let mut entry = Entry::default();
            for node in response.descendants() {
                if dav(&node, "href") {
                    entry.href = node.text().unwrap_or_default().to_string();
                } else if dav(&node, "status") {
                    entry.status = node.text().unwrap_or_default().to_string();
                } else if node.parent().is_some_and(|parent| dav(&parent, "prop")) {
                    if dav(&node, "resourcetype") {
                        entry.collection = node.children().any(|c| dav(&c, "collection"));
                    }
                    entry.props.insert(
                        node.tag_name().name().to_string(),
                        node.text().unwrap_or_default().to_string(),
                    );
                }
            }
            out.push(entry);
        }
        Listing(out)
    }

    fn hrefs(&self) -> Vec<&str> {
        self.0.iter().map(|e| e.href.as_str()).collect()
    }

    fn get(&self, href: &str) -> &Entry {
        self.0
            .iter()
            .find(|e| e.href == href)
            .unwrap_or_else(|| panic!("no {href} in {:?}", self.hrefs()))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn off_is_the_routers_404_for_every_request() {
    let fx = Fixture::new().await;
    let (_, secret) = fx.key("u-admin").await;
    assert_eq!(
        fx.propfind("/dav/", &secret, "1").await.0,
        StatusCode::MULTI_STATUS
    );

    fx.switch.set(false);
    let want = text_of(moss_platform::http::pages::not_found()).await;
    for method in ["PROPFIND", "OPTIONS", "GET", "PUT"] {
        for secret in [Some(secret.as_str()), None] {
            let response = fx
                .send(
                    method,
                    "/dav/library/Films/",
                    secret,
                    &[("depth", "1")],
                    b"",
                )
                .await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{method}");
            assert!(response.headers().get(header::WWW_AUTHENTICATE).is_none());
            assert_eq!(text_of(response).await, want, "{method}");
        }
    }

    fx.switch.set(true);
    assert_eq!(
        fx.propfind("/dav/", &secret, "1").await.0,
        StatusCode::MULTI_STATUS
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_or_bad_credential_is_401_with_the_realm() {
    let fx = Fixture::new().await;
    let (id, secret) = fx.key("u-bob").await;
    let wrong = format!("{secret}x");
    let cases: Vec<(&str, Option<String>)> = vec![
        ("none", None),
        ("wrong secret", Some(basic("infuse", &wrong))),
        ("a secret of no shape", Some(basic("infuse", "hunter2"))),
        ("the secret as the user name", Some(basic(&secret, ""))),
        ("the key id", Some(basic("infuse", &id))),
        ("bearer", Some(format!("Bearer {secret}"))),
        ("not base64", Some("Basic !!!".to_string())),
        (
            "no colon",
            Some(format!("Basic {}", STANDARD.encode(&secret))),
        ),
    ];
    for (what, authorization) in cases {
        for method in ["PROPFIND", "OPTIONS", "GET", "PUT"] {
            let mut builder = Request::builder()
                .method(Method::from_bytes(method.as_bytes()).expect("method"))
                .uri("/dav/library/")
                .header("depth", "0");
            if let Some(value) = &authorization {
                builder = builder.header(header::AUTHORIZATION, value);
            }
            let response = fx
                .dav
                .handle(builder.body(Body::empty()).expect("request"))
                .await;
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "{what} {method}"
            );
            assert_eq!(
                header_of(&response, header::WWW_AUTHENTICATE),
                "Basic realm=\"kownip\"",
                "{what} {method}"
            );
        }
    }
    assert_eq!(CHALLENGE, "Basic realm=\"kownip\"");

    // The scheme's case and the user name do not matter.
    let response = fx
        .dav
        .handle(
            Request::builder()
                .method("PROPFIND")
                .uri("/dav/library/")
                .header("depth", "0")
                .header(
                    header::AUTHORIZATION,
                    format!("basic {}", STANDARD.encode(format!(":{secret}"))),
                )
                .body(Body::empty())
                .expect("request"),
        )
        .await;
    assert_eq!(response.status(), StatusCode::MULTI_STATUS);
    let last_used = fx
        .keys
        .get(&id)
        .await
        .expect("get")
        .expect("key")
        .last_used_at;
    assert_eq!(last_used, Some(Timestamp(1_800_000_000_000)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revoked_key_and_a_disabled_user_are_401() {
    let fx = Fixture::new().await;
    let (id, secret) = fx.key("u-bob").await;
    assert_eq!(
        fx.propfind("/dav/library/", &secret, "1").await.0,
        StatusCode::MULTI_STATUS
    );
    fx.keys.revoke(&id, Timestamp(2_000)).await.expect("revoke");
    let response = fx
        .send(
            "PROPFIND",
            "/dav/library/",
            Some(&secret),
            &[("depth", "1")],
            b"",
        )
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(header_of(&response, header::WWW_AUTHENTICATE), CHALLENGE);

    let (_, secret) = fx.key("u-bob").await;
    assert_eq!(
        fx.propfind("/dav/library/", &secret, "1").await.0,
        StatusCode::MULTI_STATUS
    );
    fx.db
        .db()
        .query("UPDATE users SET disabled = ? WHERE id = ?")
        .bind(true)
        .bind("u-bob")
        .execute(fx.db.db())
        .await
        .expect("disable");
    let response = fx.send("GET", HEAT_PATH, Some(&secret), &[], b"").await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(header_of(&response, header::WWW_AUTHENTICATE), CHALLENGE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_sees_only_its_users_libraries() {
    let fx = Fixture::new().await;
    let (_, admin) = fx.key("u-admin").await;
    let (_, bob) = fx.key("u-bob").await;

    let (_, listing) = fx.propfind("/dav/library/", &admin, "1").await;
    assert_eq!(
        listing.hrefs(),
        [
            "/dav/library/",
            "/dav/library/Films/",
            "/dav/library/Shows/"
        ]
    );
    let (_, listing) = fx.propfind("/dav/library/", &bob, "1").await;
    assert_eq!(listing.hrefs(), ["/dav/library/", "/dav/library/Films/"]);

    for path in ["/dav/library/Shows/", "/dav/library/Shows/Lost/", ONE] {
        assert_eq!(
            fx.propfind(path, &bob, "0").await.0,
            StatusCode::NOT_FOUND,
            "{path}"
        );
        assert_eq!(
            fx.propfind(path, &admin, "0").await.0,
            StatusCode::MULTI_STATUS,
            "{path}"
        );
    }
    assert_eq!(
        fx.send("GET", ONE, Some(&bob), &[], b"").await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        fx.send("GET", ONE, Some(&admin), &[], b"").await.status(),
        StatusCode::OK
    );

    // An access change applies to the next request.
    fx.db
        .db()
        .query("UPDATE users SET is_admin = ? WHERE id = ?")
        .bind(false)
        .bind("u-admin")
        .execute(fx.db.db())
        .await
        .expect("demote");
    let (_, listing) = fx.propfind("/dav/library/", &admin, "1").await;
    assert_eq!(listing.hrefs(), ["/dav/library/"]);
    assert_eq!(
        fx.send("GET", ONE, Some(&admin), &[], b"").await.status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn options_answers_dav_1_and_allow() {
    let fx = Fixture::new().await;
    let (_, secret) = fx.key("u-admin").await;
    for (path, allow) in [
        ("/dav/", ALLOW_FOLDER),
        ("/dav/library/Films/", ALLOW_FOLDER),
        (HEAT_PATH, ALLOW),
    ] {
        let response = fx.send("OPTIONS", path, Some(&secret), &[], b"").await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(header_of(&response, "dav"), "1", "{path}");
        assert_eq!(header_of(&response, header::ALLOW), allow, "{path}");
    }
    assert_eq!(ALLOW, "OPTIONS, PROPFIND, GET, HEAD");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn propfind_lists_the_root_and_a_library_at_depth_0_and_1() {
    let fx = Fixture::new().await;
    let (_, secret) = fx.key("u-admin").await;

    let (_, listing) = fx.propfind("/dav/", &secret, "0").await;
    assert_eq!(listing.hrefs(), ["/dav/"]);
    assert!(listing.0[0].collection);
    assert_eq!(listing.0[0].prop("displayname"), "kownip");
    let (_, listing) = fx.propfind("/dav/", &secret, "1").await;
    assert_eq!(listing.hrefs(), ["/dav/", "/dav/library/"]);

    let (_, listing) = fx.propfind("/dav/library/", &secret, "0").await;
    assert_eq!(listing.hrefs(), ["/dav/library/"]);
    let root = listing.get("/dav/library/");
    assert!(root.collection);
    assert_eq!(root.prop("displayname"), "library");
    assert_eq!(root.prop("getlastmodified"), MTIME_HTTP);

    // A library folder, with and without its trailing slash.
    for path in ["/dav/library/Films/", "/dav/library/Films"] {
        let (status, listing) = fx.propfind(path, &secret, "1").await;
        assert_eq!(status, StatusCode::MULTI_STATUS, "{path}");
        assert_eq!(
            listing.hrefs(),
            [
                "/dav/library/Films/",
                "/dav/library/Films/Heat%20%281995%29/",
                "/dav/library/Films/Odd%20%26%20Co/",
            ],
            "{path}"
        );
        for entry in &listing.0 {
            assert!(entry.collection, "{entry:?}");
            assert_eq!(entry.status, "HTTP/1.1 200 OK");
            assert_eq!(entry.prop("getlastmodified"), MTIME_HTTP);
            assert_eq!(entry.prop("creationdate"), MTIME_RFC3339);
            assert!(!entry.props.contains_key("getcontentlength"), "{entry:?}");
        }
        assert_eq!(listing.0[0].prop("displayname"), "Films");
        assert_eq!(listing.0[1].prop("displayname"), "Heat (1995)");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn propfind_lists_a_season_folder_and_a_file_with_catalog_props() {
    let fx = Fixture::new().await;
    let (_, secret) = fx.key("u-admin").await;

    let (_, listing) = fx.propfind(SEASON, &secret, "0").await;
    assert_eq!(listing.hrefs(), [SEASON]);
    let (_, listing) = fx.propfind(SEASON, &secret, "1").await;
    assert_eq!(listing.hrefs(), [SEASON, ONE, TWO]);

    let entry = listing.get(ONE);
    assert!(!entry.collection);
    assert_eq!(entry.prop("displayname"), "Lost S01E01.mkv");
    assert_eq!(entry.prop("getcontentlength"), "8");
    assert_eq!(entry.prop("getcontenttype"), "video/x-matroska");
    assert_eq!(entry.prop("getetag"), bytes::etag("v1").expect("etag"));
    assert_eq!(entry.prop("getlastmodified"), MTIME_HTTP);
    assert_eq!(entry.prop("creationdate"), MTIME_RFC3339);
    // The on-demand file: its export name and the catalog's stream size.
    let entry = listing.get(TWO);
    assert_eq!(entry.prop("displayname"), "Lost S01E02.mp4");
    assert_eq!(entry.prop("getcontentlength"), "5000");
    assert_eq!(entry.prop("getcontenttype"), "video/mp4");

    // A file lists itself at either depth.
    for depth in ["0", "1"] {
        let (_, listing) = fx.propfind(ONE, &secret, depth).await;
        assert_eq!(listing.hrefs(), [ONE], "depth {depth}");
    }
    // The ETag and Last-Modified are what GET sends.
    let etag = listing.get(ONE).prop("getetag").to_string();
    let response = fx.send("GET", ONE, Some(&secret), &[], b"").await;
    assert_eq!(header_of(&response, header::ETAG), etag);
    assert_eq!(header_of(&response, header::LAST_MODIFIED), MTIME_HTTP);
    assert_eq!(header_of(&response, header::CONTENT_LENGTH), "8");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn depth_infinity_or_none_is_403_and_another_depth_400() {
    let fx = Fixture::new().await;
    let (_, secret) = fx.key("u-admin").await;
    for depth in [Some("infinity"), Some("Infinity"), None] {
        let headers: Vec<(&str, &str)> = depth.map(|d| ("depth", d)).into_iter().collect();
        let response = fx
            .send("PROPFIND", "/dav/library/", Some(&secret), &headers, b"")
            .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{depth:?}");
        assert_eq!(
            header_of(&response, header::CONTENT_TYPE),
            xml::CONTENT_TYPE
        );
        let body = text_of(response).await;
        let document = roxmltree::Document::parse(&body).expect("xml");
        let root = document.root_element();
        assert_eq!(root.tag_name().name(), "error");
        assert_eq!(root.tag_name().namespace(), Some("DAV:"));
        assert!(root
            .children()
            .any(|c| c.tag_name().name() == "propfind-finite-depth"
                && c.tag_name().namespace() == Some("DAV:")));
    }
    for depth in ["2", "-1", "one", ""] {
        let response = fx
            .send(
                "PROPFIND",
                "/dav/library/",
                Some(&secret),
                &[("depth", depth)],
                b"",
            )
            .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{depth:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_propfind_body_is_checked_and_ignored() {
    let fx = Fixture::new().await;
    let (_, secret) = fx.key("u-admin").await;
    let path = "/dav/library/Films/";
    let plain = text_of(
        fx.send("PROPFIND", path, Some(&secret), &[("depth", "1")], b"")
            .await,
    )
    .await;
    let asks = [
        "<?xml version=\"1.0\"?><D:propfind xmlns:D=\"DAV:\"><D:allprop/></D:propfind>",
        "<propfind xmlns=\"DAV:\"><prop><getcontentlength/><x:other xmlns:x=\"urn:x\"/></prop></propfind>",
        "<d:propfind xmlns:d=\"DAV:\"><d:propname/></d:propfind>",
        "  \n ",
    ];
    for body in asks {
        let response = fx
            .send(
                "PROPFIND",
                path,
                Some(&secret),
                &[("depth", "1")],
                body.as_bytes(),
            )
            .await;
        assert_eq!(response.status(), StatusCode::MULTI_STATUS, "{body}");
        assert_eq!(text_of(response).await, plain, "{body}");
    }
    let refused: [&[u8]; 6] = [
        b"<D:propfind xmlns:D=\"DAV:\"><D:allprop>",
        b"not xml",
        b"<propfind><allprop/></propfind>",
        b"<D:propertyupdate xmlns:D=\"DAV:\"/>",
        b"<!DOCTYPE x [<!ENTITY a \"aaaa\">]><D:propfind xmlns:D=\"DAV:\">&a;</D:propfind>",
        b"\xff\xfe<",
    ];
    for body in refused {
        let response = fx
            .send("PROPFIND", path, Some(&secret), &[("depth", "1")], body)
            .await;
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "{}",
            String::from_utf8_lossy(body)
        );
    }
    let huge = format!(
        "<D:propfind xmlns:D=\"DAV:\"><!--{}--></D:propfind>",
        "x".repeat(super::MAX_BODY)
    );
    let response = fx
        .send(
            "PROPFIND",
            path,
            Some(&secret),
            &[("depth", "1")],
            huge.as_bytes(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn get_and_head_go_through_the_byte_server() {
    let fx = Fixture::new().await;
    let (_, secret) = fx.key("u-admin").await;

    let response = fx.send("GET", HEAT_PATH, Some(&secret), &[], b"").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(header_of(&response, header::CONTENT_DISPOSITION).starts_with("inline; "));
    assert_eq!(header_of(&response, header::ACCEPT_RANGES), "bytes");
    let etag = header_of(&response, header::ETAG).to_string();
    assert_eq!(body_of(response).await, HEAT);

    let response = fx.send("HEAD", HEAT_PATH, Some(&secret), &[], b"").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header_of(&response, header::CONTENT_LENGTH),
        HEAT.len().to_string()
    );
    assert!(body_of(response).await.is_empty());

    let ranged = |headers: &'static [(&'static str, &'static str)]| {
        fx.send("GET", HEAT_PATH, Some(&secret), headers, b"")
    };
    let response = ranged(&[("range", "bytes=5-9")]).await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(header_of(&response, header::CONTENT_RANGE), "bytes 5-9/21");
    assert_eq!(body_of(response).await, b"bytes");
    let response = ranged(&[("range", "bytes=100-")]).await;
    assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);

    // If-Range keeps the range only when the validator matches.
    let response = fx
        .send(
            "GET",
            HEAT_PATH,
            Some(&secret),
            &[("range", "bytes=0-3"), ("if-range", &etag)],
            b"",
        )
        .await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(body_of(response).await, b"heat");
    let response = ranged(&[("range", "bytes=0-3"), ("if-range", "\"other\"")]).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_of(response).await, HEAT);

    // The on-demand file streams through the opener.
    let response = fx
        .send(
            "GET",
            TWO,
            Some(&secret),
            &[("range", "bytes=1000-1099")],
            b"",
        )
        .await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(header_of(&response, header::CONTENT_TYPE), "video/mp4");
    assert_eq!(body_of(response).await, stream_bytes()[1000..1100]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unavailable_source_is_503_with_its_reason() {
    let fx = Fixture::new().await;
    let (_, secret) = fx.key("u-admin").await;
    *fx.source.gone.lock().expect("gone") = Some(Unavailable::ProviderRemoved);
    // Listing does not ask the source, so the file is still listed.
    let (_, listing) = fx.propfind(TWO, &secret, "0").await;
    assert_eq!(listing.get(TWO).prop("getcontentlength"), "5000");
    let response = fx.send("GET", TWO, Some(&secret), &[], b"").await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(header_of(&response, REASON_HEADER), "provider_removed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn write_methods_are_405_and_a_folder_has_no_get() {
    let fx = Fixture::new().await;
    let (_, secret) = fx.key("u-admin").await;
    for method in [
        "PUT",
        "DELETE",
        "MKCOL",
        "COPY",
        "MOVE",
        "PROPPATCH",
        "LOCK",
        "UNLOCK",
        "POST",
        "PATCH",
        "TRACE",
    ] {
        for path in [
            "/dav/",
            "/dav/library/Films/",
            HEAT_PATH,
            "/dav/library/nothing/here",
        ] {
            let response = fx
                .send(
                    method,
                    path,
                    Some(&secret),
                    &[("destination", "/dav/x")],
                    b"<x/>",
                )
                .await;
            assert_eq!(
                response.status(),
                StatusCode::METHOD_NOT_ALLOWED,
                "{method} {path}"
            );
            assert_eq!(
                header_of(&response, header::ALLOW),
                ALLOW,
                "{method} {path}"
            );
        }
    }
    for method in ["GET", "HEAD"] {
        for path in [
            "/dav/",
            "/dav/library/",
            "/dav/library/Films/",
            "/dav/library/Films",
        ] {
            let response = fx.send(method, path, Some(&secret), &[], b"").await;
            assert_eq!(
                response.status(),
                StatusCode::METHOD_NOT_ALLOWED,
                "{method} {path}"
            );
            assert_eq!(
                header_of(&response, header::ALLOW),
                ALLOW_FOLDER,
                "{method} {path}"
            );
        }
    }
    // Nothing was written.
    let heat = fx.films_root.path().join("Heat (1995)/Heat (1995).mkv");
    assert_eq!(std::fs::read(heat).expect("read"), HEAT);
}

/// Every `stream_sources` row, sorted: what a listing must leave as it is.
async fn sources(db: &TestDb) -> Vec<(String, String, Option<String>)> {
    let mut rows: Vec<(String, String, Option<String>)> = db
        .db()
        .query("SELECT file_id, source_key, name FROM stream_sources")
        .fetch_all(db.db())
        .await
        .expect("sources")
        .iter()
        .map(|row| {
            (
                row.get("file_id").expect("file_id"),
                row.get("source_key").expect("source_key"),
                row.get("name").expect("name"),
            )
        })
        .collect();
    rows.sort();
    rows
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn listing_never_touches_a_source_or_a_file() {
    let fx = Fixture::new().await;
    let (_, secret) = fx.key("u-admin").await;
    let shows = fx
        .store
        .list_libraries()
        .await
        .expect("libraries")
        .into_iter()
        .find(|l| l.name == "Shows")
        .expect("shows")
        .id;
    // A marker the scan has not recorded yet: readable, release name .mp4.
    let marker = Marker::Torrent {
        hash: "new".into(),
        file: 4,
        size: 6000,
        name: "Lost.S01E03/lost.s01e03.mp4".into(),
    };
    add_file(
        &fx.store,
        &shows,
        fx.shows_root.path(),
        "Lost/Season 01/Lost S01E03.kownip-stream",
        serde_json::to_string(&marker).expect("marker").as_bytes(),
        6000,
    )
    .await;
    // A removed file whose row is still there (the seed would drop it).
    let removed = add_file(
        &fx.store,
        &shows,
        fx.shows_root.path(),
        "Lost/Old.kownip-stream",
        b"not a marker",
        1,
    )
    .await;
    moss_vodengine::storage::stream_sources::record(fx.db.db(), &removed, &marker, 1)
        .await
        .expect("record");
    fx.store
        .mark_file_removed(&removed, Timestamp(1))
        .await
        .expect("remove");
    let before = sources(&fx.db).await;

    let first = fx.walk(&secret).await;
    assert_eq!(fx.source.calls(), 0, "a listing asked the source");
    // /dav/, library/, Films/, Heat folder and file, Odd folder and file,
    // Shows/, Lost/, Season 01/ and its three episodes.
    let hrefs: Vec<&str> = first.iter().map(|e| e.href.as_str()).collect();
    assert_eq!(first.len(), 13, "{hrefs:?}");
    // The recorded name gives .mp4; the unrecorded marker is not read: it
    // takes the fallback .mkv.
    assert!(hrefs.contains(&"/dav/library/Shows/Lost/Season%2001/Lost%20S01E02.mp4"));
    assert!(hrefs.contains(&"/dav/library/Shows/Lost/Season%2001/Lost%20S01E03.mkv"));
    // Nothing was written: no row added, none dropped.
    assert_eq!(
        sources(&fx.db).await,
        before,
        "a listing wrote stream_sources"
    );

    // With every file gone from disk, the listing is the same: it is the
    // catalog's, and no file is read.
    for root in [fx.films_root.path(), fx.shows_root.path()] {
        for entry in std::fs::read_dir(root).expect("read dir") {
            std::fs::remove_dir_all(entry.expect("entry").path()).expect("remove");
        }
    }
    assert_eq!(fx.walk(&secret).await, first);
    assert_eq!(fx.source.calls(), 0, "a listing asked the source");
    assert_eq!(
        sources(&fx.db).await,
        before,
        "a listing wrote stream_sources"
    );

    // GET does reach the source (the counter counts).
    *fx.source.gone.lock().expect("gone") = Some(Unavailable::ProviderRemoved);
    let response = fx.send("GET", TWO, Some(&secret), &[], b"").await;
    assert_ne!(response.status(), StatusCode::OK);
    let _ = response;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn names_are_escaped_in_hrefs_and_xml_and_resolve_back() {
    let fx = Fixture::new().await;
    let (_, secret) = fx.key("u-admin").await;
    let response = fx
        .send(
            "PROPFIND",
            "/dav/library/Films/Odd%20%26%20Co/",
            Some(&secret),
            &[("depth", "1")],
            b"",
        )
        .await;
    let text = text_of(response).await;
    // The XML escapes the name; parsed, it is exact.
    assert!(text.contains("Odd &amp; Co"), "{text}");
    assert!(text.contains("&lt;b&gt;"), "{text}");
    let listing = Listing::parse(&text);
    let href = "/dav/library/Films/Odd%20%26%20Co/\
                Odd%20%231%20%25%20%26%20%3Cb%3E%20%22q%22%20%27a%27%20%C3%9Cn%C3%AF%20%E5%AD%97.mkv";
    let entry = listing.get(href);
    assert_eq!(entry.prop("displayname"), ODD);
    assert_eq!(entry.prop("getcontentlength"), "3");

    // The href is the path to ask for.
    let (status, listing) = fx.propfind(href, &secret, "0").await;
    assert_eq!(status, StatusCode::MULTI_STATUS);
    assert_eq!(listing.hrefs(), [href]);
    let response = fx.send("GET", href, Some(&secret), &[], b"").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_of(response).await, b"odd");
}

#[test]
fn xml_escape_covers_markup_and_characters_xml_cannot_carry() {
    assert_eq!(
        xml::escape("a&b<c>d\"e'f"),
        "a&amp;b&lt;c&gt;d&quot;e&apos;f"
    );
    assert_eq!(
        xml::escape("tab\there\u{1}\u{FFFE}é"),
        "tab\there\u{FFFD}\u{FFFD}é"
    );
    assert_eq!(xml::href(&[], true), "/dav/");
    assert_eq!(
        xml::href(&["library".into(), "a/b #".into()], true),
        "/dav/library/a%2Fb%20%23/"
    );
    assert_eq!(
        xml::href(&["library".into(), "x".into()], false),
        "/dav/library/x"
    );
}

#[test]
fn a_path_is_decoded_per_segment_and_bad_segments_are_refused() {
    let ok = |p: &str| parse(p).unwrap_or_else(|| panic!("{p} refused"));
    assert_eq!(ok("/dav/"), Vec::<String>::new());
    assert_eq!(ok("/dav/library"), ["library"]);
    assert_eq!(ok("/dav/library/"), ["library"]);
    assert_eq!(ok("/dav/library/A%20B/%C3%9C%25"), ["library", "A B", "Ü%"]);
    for bad in [
        "/dav/library/%2E%2E/Shows",
        "/dav/library/%2e",
        "/dav/library/..",
        "/dav/library/./x",
        "/dav/library/a%2Fb",
        "/dav/library/a%2fb",
        "/dav/library/a%00b",
        "/dav/library/%FF",
        "/dav/library/%zz",
        "/dav/library/50%",
        "/dav/library//x",
    ] {
        assert_eq!(parse(bad), None, "{bad}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bad_path_is_400_and_never_resolved() {
    let fx = Fixture::new().await;
    let (_, secret) = fx.key("u-bob").await;
    for path in [
        "/dav/library/Films/%2E%2E/Shows/",
        "/dav/library/Films%2F..%2FShows/",
        "/dav/library/Shows%2FLost/",
    ] {
        for method in ["PROPFIND", "GET"] {
            let response = fx
                .send(method, path, Some(&secret), &[("depth", "1")], b"")
                .await;
            assert_eq!(
                response.status(),
                StatusCode::BAD_REQUEST,
                "{method} {path}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removed_file_is_absent() {
    let fx = Fixture::new().await;
    let (_, secret) = fx.key("u-admin").await;
    let folder = "/dav/library/Films/Heat%20%281995%29/";
    let file = format!("{folder}Heat%20%281995%29.mkv");
    assert_eq!(
        fx.propfind(&file, &secret, "0").await.0,
        StatusCode::MULTI_STATUS
    );
    fx.db
        .db()
        .query("UPDATE video_files SET removed_at = ? WHERE id = ?")
        .bind(5_000i64)
        .bind(&fx.heat)
        .execute(fx.db.db())
        .await
        .expect("remove");
    assert_eq!(
        fx.propfind(&file, &secret, "0").await.0,
        StatusCode::NOT_FOUND
    );
    let response = fx.send("GET", &file, Some(&secret), &[], b"").await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    // Its folder held only it, so the folder is gone too.
    assert_eq!(
        fx.propfind(folder, &secret, "0").await.0,
        StatusCode::NOT_FOUND
    );
    let (_, listing) = fx.propfind("/dav/library/Films/", &secret, "1").await;
    assert_eq!(
        listing.hrefs(),
        ["/dav/library/Films/", "/dav/library/Films/Odd%20%26%20Co/"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn libraries_with_one_safe_name_are_told_apart_and_an_empty_one_is_listed() {
    let fx = Fixture::new().await;
    let (_, secret) = fx.key("u-admin").await;
    let extra = tempfile::tempdir().expect("root");
    let other = add_library(&fx.store, "films", extra.path()).await;
    // Libraries are named in id order, so either may be the second.
    let (films, empty) = if fx.films < other {
        ("Films", "films (2)")
    } else {
        ("Films (2)", "films")
    };
    let (_, listing) = fx.propfind("/dav/library/", &secret, "1").await;
    let mut names: Vec<&str> = listing.0[1..]
        .iter()
        .map(|e| e.prop("displayname"))
        .collect();
    names.sort_unstable();
    let mut want = vec![films, empty, "Shows"];
    want.sort_unstable();
    assert_eq!(names, want);

    let href = format!("/dav/library/{}/", bytes::segment(films));
    let (_, listing) = fx.propfind(&href, &secret, "1").await;
    assert_eq!(listing.hrefs().len(), 3, "{:?}", listing.hrefs());
    // The empty library is a folder with nothing in it.
    let href = format!("/dav/library/{}/", bytes::segment(empty));
    let (status, listing) = fx.propfind(&href, &secret, "1").await;
    assert_eq!(status, StatusCode::MULTI_STATUS);
    assert_eq!(listing.hrefs(), [href.as_str()]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_path_is_404() {
    let fx = Fixture::new().await;
    let (_, secret) = fx.key("u-admin").await;
    for path in [
        "/dav/nothing/",
        "/dav/library/Nothing/",
        "/dav/library/Films/Heat%20(1995)/Other.mkv",
        "/dav/library/Films/Heat%20(1995)/Heat%20(1995).mkv/deeper",
        "/dav/library/films/",
    ] {
        assert_eq!(
            fx.propfind(path, &secret, "1").await.0,
            StatusCode::NOT_FOUND,
            "{path}"
        );
        let response = fx.send("GET", path, Some(&secret), &[], b"").await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

/// Collects every `tracing` event written.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log").extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test(flavor = "current_thread")]
async fn the_secret_is_never_logged() {
    let log = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer({
            let log = log.clone();
            move || log.clone()
        })
        .finish();
    let _guard = moss_platform::testlog::capture(subscriber);

    let fx = Fixture::new().await;
    let (id, secret) = fx.key("u-bob").await;
    let response = fx.send("GET", HEAT_PATH, Some(&secret), &[], b"").await;
    assert_eq!(response.status(), StatusCode::OK);
    let wrong = format!("{secret}x");
    let response = fx
        .send("PROPFIND", "/dav/", Some(&wrong), &[("depth", "1")], b"")
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    fx.keys.revoke(&id, Timestamp(2_000)).await.expect("revoke");
    let response = fx
        .send("PROPFIND", "/dav/", Some(&secret), &[("depth", "1")], b"")
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let text = String::from_utf8(log.0.lock().expect("log").clone()).expect("utf-8");
    // The user name is logged, on success and on refusal; the secret never.
    assert!(text.contains("dav: signed in"), "{text}");
    assert!(text.contains("dav: refused a key"), "{text}");
    assert!(text.contains("infuse"), "{text}");
    assert!(!text.contains(&secret), "logged the secret:\n{text}");
    let header = basic("infuse", &secret);
    let encoded = header.trim_start_matches("Basic ");
    assert!(!text.contains(encoded), "logged the header:\n{text}");
}
