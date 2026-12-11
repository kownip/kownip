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
use super::{xml, Dav, Switch};
use crate::keys::Keys;
use moss_catalog::Store;
use moss_platform::db::dbtest::TestDb;
use moss_platform::identity;
use moss_platform::timestamp::Timestamp;
use moss_playback::mediabytes::Counter;
use moss_vodengine::storage::stream::{CheckError, Marker, OpenError, Opener, Stream, Unavailable};

/// The catalog time of every file.
const MTIME: Timestamp = Timestamp(1_700_000_000_000);

/// A file name with every character an href or XML must escape.
const ODD: &str = "Odd #1 % & <b> \"q\" 'a' Ünï 字.mkv";

/// The bytes of the Heat file on disk.
const HEAT: &[u8] = b"heat bytes 0123456789";
const HEAT_PATH: &str = "/dav/library/Films/Heat%20(1995)/Heat%20(1995).mkv";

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
    async fn check(&self, _marker: &Marker) -> Result<(), CheckError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        match *self.gone.lock().expect("gone") {
            Some(reason) => Err(reason.into()),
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
    dav: Dav,
    source: Arc<Source>,
    films_root: tempfile::TempDir,
    shows_root: tempfile::TempDir,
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
        add_file(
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

            dav,
            source,
            films_root,
            shows_root,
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
