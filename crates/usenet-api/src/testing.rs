//! The fixture of this crate's tests: a database with an administrator and a
//! user, the built-in downloaders over a local NNTP server, and the routes of
//! both ways in, as the product registers them.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::response::Response;
use axum::Router;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use http::{header, Method, Request, StatusCode};
use http_body_util::BodyExt as _;
use tokio::sync::watch;
use tower::ServiceExt as _;

use moss_acquisition::clients::model::{ClientSettings, Mode};
use moss_acquisition::clients::store::Store as ClientStore;
use moss_acquisition::testing::{account, passwords, usenet_client};
use moss_download::engine_usenet::UsenetRuntimes;
use moss_download::indexer::Outbound;
use moss_download::usenet_testkit::{nzb_of, posted, Article, LoopbackServer, Posted};
use moss_files::keys::Keys;
use moss_files::serve::dav::Switch;
use moss_files::Exports;
use moss_platform::db::dbtest::TestDb;
use moss_platform::http::address::Lookup;
use moss_platform::timestamp::Timestamp;
use moss_playback::mediabytes::Counter;

use crate::dav::{Content, Nzbs};
use crate::jobs::{Job, Jobs};
use crate::sabnzbd::{Sabnzbd, PATH};

/// The categories setting of the tests.
pub(crate) const CATEGORIES: &str = "tv,movies";

/// When every post was made.
const POSTED: i64 = 1_700_000_000;

/// Every name is an address on this machine that counts as a public one.
struct PublicLoopback;

#[async_trait::async_trait]
impl Lookup for PublicLoopback {
    async fn lookup(&self, _host: &str) -> std::io::Result<Vec<IpAddr>> {
        Ok(vec![IpAddr::from([127, 0, 0, 1])])
    }
}

/// One file posted as `name`, and its NZB.
pub(crate) fn post(name: &str, data: &[u8]) -> (Posted, Vec<u8>) {
    let file = posted(name, name, data, POSTED);
    let nzb = nzb_of(std::slice::from_ref(&file));
    (file, nzb)
}

/// The fixture. Nothing in it waits for time.
pub(crate) struct Fixture {
    pub(crate) db: TestDb,
    pub(crate) jobs: Arc<Jobs>,
    pub(crate) clients: ClientStore,
    pub(crate) downloaders: Arc<UsenetRuntimes>,
    pub(crate) sabnzbd: Arc<Switch>,
    pub(crate) webdav: Arc<Switch>,
    /// The secret of the administrator's key.
    pub(crate) admin: String,
    /// The secret of the key of a user who is not an administrator.
    pub(crate) bob: String,
    pub(crate) server: LoopbackServer,
    pub(crate) folder: tempfile::TempDir,
    settled: watch::Receiver<()>,
    router: Router,
}

impl Fixture {
    /// Both ways in on, over one built-in Usenet client in `mode` whose
    /// provider has `articles`.
    pub(crate) async fn new(mode: Mode, articles: Vec<Article>) -> Fixture {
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
        let keys = Keys::new(db.db().clone());
        let mut secrets = Vec::new();
        for user in ["u-admin", "u-bob"] {
            let (_, secret) = keys.create("app", user, Timestamp(1)).await.expect("key");
            secrets.push(secret.reveal().to_string());
        }
        let (admin, bob) = (secrets.remove(0), secrets.remove(0));

        let server = LoopbackServer::start(articles).await.expect("server");
        let clients = ClientStore::new(db.db().clone());
        let folder = tempfile::tempdir().expect("folder");
        let downloaders = Arc::new(UsenetRuntimes::new(folder.path().to_path_buf()));
        let (changed, settled) = watch::channel(());
        downloaders.on_settled(move || {
            changed.send_replace(());
        });
        let http =
            Outbound::with_lookup(Arc::new(PublicLoopback), vec![IpAddr::from([127, 0, 0, 1])]);
        let jobs = Jobs::new(clients.clone(), Arc::clone(&downloaders), CATEGORIES);
        let jobs = Arc::new(jobs.with_http(http));

        let (sabnzbd, webdav) = (Arc::new(Switch::new(true)), Arc::new(Switch::new(true)));
        let counter = Counter::new(None);
        let store = Arc::new(moss_catalog::Store::new(db.db().clone()));
        let mut mux = moss_platform::api::Mux::new();
        Arc::new(
            Exports::new(store, Arc::clone(&counter))
                .with_webdav(Arc::clone(&webdav))
                .with_roots(vec![
                    Arc::new(Content::new(Arc::clone(&jobs), counter)),
                    Arc::new(Nzbs::new(Arc::clone(&jobs))),
                ]),
        )
        .routes(&mut mux);
        Arc::new(Sabnzbd::new(Arc::clone(&sabnzbd), keys, Arc::clone(&jobs))).routes(&mut mux);

        let fixture = Fixture {
            db,
            jobs,
            clients,
            downloaders,
            sabnzbd,
            webdav,
            admin,
            bob,
            server,
            folder,
            settled,
            router: mux.router(),
        };
        let settings = fixture.settings("Usenet", mode);
        fixture.client("c-usenet", &settings).await;
        fixture
    }

    /// Settings of a client over the fixture's provider.
    pub(crate) fn settings(&self, name: &str, mode: Mode) -> ClientSettings {
        let account = account("a1", "127.0.0.1", self.server.addr().port(), 4);
        usenet_client(name, mode, vec![account])
    }

    /// Keeps a client with `settings`.
    pub(crate) async fn client(&self, id: &str, settings: &ClientSettings) {
        self.clients
            .create_client(id, settings, &passwords(&[("a1", "")]), Timestamp(1))
            .await
            .expect("client");
    }

    /// The job `id`, once it completed or failed.
    pub(crate) async fn settled(&self, id: &str) -> Job {
        let mut settled = self.settled.clone();
        loop {
            settled.mark_unchanged();
            let jobs = self.jobs.all().await;
            let job = jobs.into_iter().find(|job| job.id() == id);
            let job = job.expect("the job is there");
            if !job.entry.job.is_active() {
                return job;
            }
            settled.changed().await.expect("the downloaders run");
        }
    }

    /// Sends `request` through the routes.
    pub(crate) async fn send(&self, request: Request<Body>) -> Response {
        self.router.clone().oneshot(request).await.expect("answer")
    }

    /// GETs the SABnzbd API with `params` and the administrator's key, as
    /// Sonarr does, and returns the JSON.
    pub(crate) async fn sab(&self, params: &[(&str, &str)]) -> serde_json::Value {
        let key = [("apikey", self.admin.as_str()), ("output", "json")];
        self.sab_with(&[params, &key].concat()).await
    }

    /// GETs the SABnzbd API with `params` alone.
    pub(crate) async fn sab_with(&self, params: &[(&str, &str)]) -> serde_json::Value {
        let request = Request::get(sab_uri(params)).body(Body::empty());
        json(self.send(request.expect("request")).await).await
    }

    /// Adds `nzb` as Sonarr does: the parameters in the query, the NZB as the
    /// form's `name`.
    pub(crate) async fn add_file(
        &self,
        file: &str,
        nzb: &[u8],
        params: &[(&str, &str)],
    ) -> serde_json::Value {
        let key = [
            ("mode", "addfile"),
            ("apikey", self.admin.as_str()),
            ("output", "json"),
        ];
        let request = Request::post(sab_uri(&[&key, params].concat()))
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=xyz")
            .body(Body::from(form_file("name", file, nzb)));
        json(self.send(request.expect("request")).await).await
    }

    /// A request to the share with the administrator's key.
    pub(crate) async fn dav(
        &self,
        method: &str,
        path: &str,
        headers: &[(header::HeaderName, &str)],
        body: impl Into<Body>,
    ) -> Response {
        self.dav_as(&self.admin, method, path, headers, body).await
    }

    /// A request to the share with the key `secret`.
    pub(crate) async fn dav_as(
        &self,
        secret: &str,
        method: &str,
        path: &str,
        headers: &[(header::HeaderName, &str)],
        body: impl Into<Body>,
    ) -> Response {
        let method = Method::from_bytes(method.as_bytes()).expect("method");
        let mut request = Request::builder().method(method).uri(path).header(
            header::AUTHORIZATION,
            format!("Basic {}", STANDARD.encode(format!("x:{secret}"))),
        );
        for (name, value) in headers {
            request = request.header(name, *value);
        }
        self.send(request.body(body.into()).expect("request")).await
    }
}

/// [`PATH`] with `params`.
pub(crate) fn sab_uri(params: &[(&str, &str)]) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(params)
        .finish();
    format!("{PATH}?{query}")
}

/// A multipart body (boundary `xyz`) with the file `bytes`.
pub(crate) fn form_file(field: &str, file: &str, bytes: &[u8]) -> Vec<u8> {
    let mut body = format!(
        "--xyz\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{file}\"\r\n\
         Content-Type: application/x-nzb\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(b"\r\n--xyz--\r\n");
    body
}

/// The bytes of `response`.
pub(crate) async fn bytes(response: Response) -> Vec<u8> {
    let body = response.into_body().collect().await.expect("body");
    body.to_bytes().to_vec()
}

/// The JSON of `response`, which is a 200.
pub(crate) async fn json(response: Response) -> serde_json::Value {
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&bytes(response).await).expect("JSON")
}

/// The header `name` of `response`.
pub(crate) fn header(response: &Response, name: header::HeaderName) -> &str {
    let value = response.headers().get(name);
    value.map_or("", |v| v.to_str().expect("text"))
}

/// A log that a test reads.
#[derive(Clone, Default)]
pub(crate) struct Log(Arc<std::sync::Mutex<Vec<u8>>>);

impl Log {
    pub(crate) fn text(&self) -> String {
        String::from_utf8(self.0.lock().expect("log").clone()).expect("UTF-8")
    }
}

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Log {
    type Writer = Log;

    fn make_writer(&'a self) -> Log {
        self.clone()
    }
}

/// The headers and the body of an answer of [`web`]. `status` is its code.
pub(crate) type Page = (Vec<(&'static str, String)>, Vec<u8>);

/// Serves `answers` by path over HTTP on this machine, and returns its port.
pub(crate) async fn web(answers: HashMap<&'static str, Page>) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("address").port();
    let answers = Arc::new(answers);
    let app = Router::new().fallback(move |request: Request<Body>| {
        let answers = Arc::clone(&answers);
        async move {
            let mut response = Response::builder();
            match answers.get(request.uri().path()) {
                None => response.status(404).body(Body::empty()),
                Some((headers, body)) => {
                    for (name, value) in headers {
                        response = match *name {
                            "status" => response.status(value.as_str()),
                            name => response.header(name, value),
                        };
                    }
                    response.body(Body::from(body.clone()))
                }
            }
            .expect("response")
        }
    });
    tokio::spawn(async move { axum::serve(listener, app).await });
    port
}

/// A compressed 7z archive of `files`.
pub(crate) fn compressed(files: &[(&str, &[u8])]) -> Vec<u8> {
    let out = std::io::Cursor::new(Vec::new());
    let mut writer = sevenz_rust2::ArchiveWriter::new(out).expect("archive");
    for (name, data) in files {
        let entry = sevenz_rust2::ArchiveEntry::new_file(name);
        writer
            .push_archive_entry(entry, Some(*data))
            .expect("member");
    }
    writer.finish().expect("archive").into_inner()
}

/// An archive that only the password `secret` opens, and its `Movie.mkv`.
pub(crate) fn locked() -> (Vec<u8>, Vec<u8>) {
    let archive = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../usenet/src/archive/testdata/movie-encrypted-headers.7z"
    ));
    let mut movie: Vec<u8> = (0..9_001u32)
        .map(|i| 7u8.wrapping_add(((i * 13 + i / 251) % 241) as u8))
        .collect();
    movie[..4].copy_from_slice(&[0x1A, 0x45, 0xDF, 0xA3]);
    (archive.expect("the fixture"), movie)
}
