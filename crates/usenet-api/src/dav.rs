//! The jobs in the WebDAV share (`moss_files::serve::dav`), for administrators'
//! keys:
//!
//! - `/dav/content/<category>/<job>/<file>`: the files of completed jobs, read
//!   through the share's byte server: a download's from disk, an on-demand job's
//!   as its stream from Usenet (an archive member as its own bytes).
//! - `/dav/nzbs/<category>/<job>.nzb`: the NZB of every job. A `PUT` there adds a
//!   job; `<category>` must be one other apps may use. The NZBs of the default
//!   category are in `/dav/nzbs/` itself.
//!
//! The password of a post can be in the name of its NZB (`Name{{password}}.nzb`); the
//! share lists the NZB without it.
//!
//! An upload does not replace: a name that a job has is 409, so a client that
//! sends its file again adds no second job. Nothing else changes a job here.

use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use http::{header, HeaderValue, Method, StatusCode};

use moss_download::engine_usenet::{JobFile, StoredLayout, UsenetRuntime};
use moss_files::bytes::{self, text_page, Disposition, Loose};
use moss_files::keys::Holder;
use moss_files::serve::dav::{Error, Props, Resource, Root};
use moss_platform::timestamp::Timestamp;
use moss_playback::mediabytes::Counter;
use moss_vodengine::storage::local::Located;
use moss_vodengine::storage::stream::{
    CheckError, OnDemand, OpenError, Opener, Stream, Unavailable,
};

use crate::jobs::{without_password, AddError, Job, Jobs, Taken, DEFAULT_CATEGORY, MAX_NZB};

/// The folder of completed jobs under `/dav/`.
pub const CONTENT: &str = "content";

/// The path of [`CONTENT`].
pub const CONTENT_PATH: &str = "/dav/content";

/// The folder of NZBs under `/dav/`.
pub const NZBS: &str = "nzbs";

/// The ending of an NZB's name.
const NZB_ENDING: &str = ".nzb";

/// The media type of an NZB.
const NZB_TYPE: &str = "application/x-nzb";

/// The moment `at`.
fn timestamp(at: std::time::SystemTime) -> Timestamp {
    let since = at.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    Timestamp(i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
}

/// When `job` finished, else when it was added.
fn modified(job: &Job) -> Timestamp {
    timestamp(job.entry.job.finished_at.unwrap_or(job.entry.job.added_at))
}

/// The folder at `path` with `children`, sorted by name, and the newest of them
/// as its time.
fn folder(path: &[String], mut children: Vec<Props>) -> Resource {
    children.sort_by(|a, b| a.path.cmp(&b.path));
    let newest = children.iter().filter_map(|c| c.modified).max();
    Resource::Folder {
        props: Props::folder(path.to_vec(), newest),
        children,
    }
}

/// `path` with `name` after it.
fn child(path: &[String], name: &str) -> Vec<String> {
    let mut out = path.to_vec();
    out.push(name.to_string());
    out
}

/// The categories of `jobs`, as folders at the top of a root.
fn categories<'j>(jobs: impl Iterator<Item = &'j Job>) -> Vec<Props> {
    let mut newest = std::collections::BTreeMap::new();
    for job in jobs {
        let at = newest.entry(job.category_folder()).or_insert(Timestamp(0));
        *at = (*at).max(modified(job));
    }
    newest
        .into_iter()
        .map(|(name, at)| Props::folder(vec![name], Some(at)))
        .collect()
}

/// Logs a failure (never the path) and answers 500.
fn internal(what: &str, error: &(dyn std::error::Error + 'static), method: &Method) -> Response {
    tracing::error!(error = %error, "usenet api: {what}");
    text_page(StatusCode::INTERNAL_SERVER_ERROR, method)
}

/// The root [`CONTENT`].
pub struct Content {
    jobs: Arc<Jobs>,
    counter: Arc<Counter>,
}

impl Content {
    /// The files of `jobs`; the bytes served are counted by `counter`.
    pub fn new(jobs: Arc<Jobs>, counter: Arc<Counter>) -> Content {
        Content { jobs, counter }
    }

    async fn complete(&self) -> Vec<Job> {
        let mut jobs = self.jobs.all().await;
        jobs.retain(Job::is_complete);
        jobs
    }
}

/// The id of the file of `job` at `path`.
fn file_id(job: &Job, path: &str) -> String {
    format!("{}/{path}", job.id())
}

/// The version of the file of `job` at `path`: a job's files do not change. An entity
/// tag holds ASCII only.
fn version(job: &Job, path: &str) -> String {
    let path: String = url::form_urlencoded::byte_serialize(path.as_bytes()).collect();
    format!("{}-{path}", job.id())
}

/// What a PROPFIND lists of `file` of `job`, at `path`.
fn file_props(job: &Job, file: &JobFile, path: Vec<String>) -> Props {
    let name = path.last().map_or("", String::as_str);
    Props {
        collection: false,
        size: Some(file.size),
        content_type: Some(bytes::content_type(name)),
        modified: Some(modified(job)),
        etag: bytes::etag(&version(job, &file.path)),
        path,
    }
}

/// The folder or file at `inner` in `job`, which has `files`, listed at `path`.
fn in_job(job: &Job, files: &[JobFile], path: &[String], inner: &[String]) -> Option<Resource> {
    let wanted = inner.join("/");
    let mut children: Vec<Props> = Vec::new();
    for file in files {
        if file.path == wanted {
            return Some(Resource::File {
                props: file_props(job, file, path.to_vec()),
                id: file_id(job, &file.path),
            });
        }
        let below = match wanted.as_str() {
            "" => Some(file.path.as_str()),
            folder => file
                .path
                .strip_prefix(folder)
                .and_then(|rest| rest.strip_prefix('/')),
        };
        match below.map(|below| below.split_once('/').ok_or(below)) {
            None => {}
            Some(Err(name)) => children.push(file_props(job, file, child(path, name))),
            Some(Ok((name, _))) => {
                let at = child(path, name);
                if !children.iter().any(|c| c.path == at) {
                    children.push(Props::folder(at, Some(modified(job))));
                }
            }
        }
    }
    (inner.is_empty() || !children.is_empty()).then(|| folder(path, children))
}

#[async_trait]
impl Root for Content {
    fn name(&self) -> &'static str {
        CONTENT
    }

    fn visible(&self, holder: &Holder) -> bool {
        holder.user.is_admin
    }

    async fn find(&self, _holder: &Holder, path: &[String]) -> Result<Option<Resource>, Error> {
        let jobs = self.complete().await;
        let Some((category, rest)) = path.split_first() else {
            return Ok(Some(folder(path, categories(jobs.iter()))));
        };
        let mut jobs = jobs.iter().filter(|j| j.category_folder() == *category);
        let Some((name, inner)) = rest.split_first() else {
            let children: Vec<Props> = jobs
                .map(|job| Props::folder(child(path, &job.folder), Some(modified(job))))
                .collect();
            return Ok((!children.is_empty()).then(|| folder(path, children)));
        };
        let Some(job) = jobs.find(|job| job.folder == *name) else {
            return Ok(None);
        };
        Ok(in_job(job, &job.files().await?, path, inner))
    }

    async fn read(&self, _holder: &Holder, id: &str, request: Request) -> Response {
        let method = request.method().clone();
        let jobs = self.complete().await;
        let found = id
            .split_once('/')
            .and_then(|(job, path)| Some((jobs.iter().find(|j| j.id() == job)?, path)));
        let Some((job, path)) = found else {
            return text_page(StatusCode::NOT_FOUND, &method);
        };
        let files = match job.files().await {
            Ok(files) => files,
            Err(e) => return internal("read the folder of a download", e.as_ref(), &method),
        };
        let Some(file) = files.iter().find(|file| file.path == path) else {
            return text_page(StatusCode::NOT_FOUND, &method);
        };
        let (stream, opener) = if job.entry.on_demand {
            let (engine, path) = (Arc::clone(job.downloader.engine()), file.path.clone());
            let id = job.id().to_string();
            // It makes the key of the whole post list.
            let layout = tokio::task::spawn_blocking(move || engine.file_layout(&id, &path)).await;
            let layout = match layout {
                Ok(Some(layout)) => layout,
                Ok(None) => return text_page(StatusCode::NOT_FOUND, &method),
                Err(e) => return internal("read a post list", &e, &method),
            };
            let opener = JobOpener::new(job, file, layout);
            let stream = opener.stream.clone();
            (Some(stream), Some(Arc::new(opener) as Arc<dyn Opener>))
        } else {
            (None, None)
        };
        let loose = Loose {
            id: id.to_string(),
            version: version(job, &file.path),
            at: Located {
                root: job.entry.folder.display().to_string(),
                rel: file.path.clone(),
                stream,
                mtime_ms: modified(job).0,
            },
        };
        let response = bytes::serve_loose(loose, Disposition::Inline, opener, request).await;
        self.counter.wrap(None, response)
    }
}

/// Opens one file of an on-demand job on its own downloader.
struct JobOpener {
    downloader: Arc<UsenetRuntime>,
    job: String,
    layout: StoredLayout,
    stream: OnDemand,
    runtime: tokio::runtime::Handle,
}

impl JobOpener {
    fn new(job: &Job, file: &JobFile, layout: StoredLayout) -> JobOpener {
        JobOpener {
            stream: OnDemand::Usenet {
                file_id: format!("{}/{}", job.id(), file.path),
                layout_key: layout.key().to_string(),
                size: file.size,
                name: file.path.clone(),
                job: Some(job.id().to_string()),
                client: Some(job.downloader.id().to_string()),
            },
            downloader: Arc::clone(&job.downloader),
            job: job.id().to_string(),
            layout,
            runtime: tokio::runtime::Handle::current(),
        }
    }
}

#[async_trait]
impl Opener for JobOpener {
    async fn check(&self, _stream: &OnDemand) -> Result<(), CheckError> {
        if self.downloader.has_providers() {
            Ok(())
        } else {
            Err(Unavailable::ProviderRemoved.into())
        }
    }

    fn open(
        &self,
        stream: &OnDemand,
    ) -> Result<(Pin<Box<dyn Stream>>, tokio::runtime::Handle), OpenError> {
        // Its readers start tasks.
        let _entered = self.runtime.enter();
        self.downloader
            .open_job_file(&self.job, stream.name(), &self.layout)
            .map(|stream| (stream, self.runtime.clone()))
            .map_err(|e| OpenError::Failed(e.to_string()))
    }
}

/// The root [`NZBS`].
pub struct Nzbs {
    jobs: Arc<Jobs>,
}

impl Nzbs {
    /// The NZBs of `jobs`.
    pub fn new(jobs: Arc<Jobs>) -> Nzbs {
        Nzbs { jobs }
    }
}

/// What a PROPFIND lists of the NZB of `job`.
fn nzb_props(job: &Job, folder: &[String]) -> Props {
    Props {
        path: child(folder, &format!("{}{NZB_ENDING}", job.folder)),
        collection: false,
        size: Some(job.entry.nzb_size),
        content_type: Some(NZB_TYPE),
        modified: Some(timestamp(job.entry.job.added_at)),
        etag: bytes::etag(&format!("{}-nzb", job.id())),
    }
}

/// `name` without `.nzb`, for a name that is more than the ending.
fn nzb_stem(name: &str) -> Option<&str> {
    let cut = name.len().checked_sub(NZB_ENDING.len())?;
    (cut > 0 && name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(NZB_ENDING))
        .then(|| &name[..cut])
}

#[async_trait]
impl Root for Nzbs {
    fn name(&self) -> &'static str {
        NZBS
    }

    fn visible(&self, holder: &Holder) -> bool {
        holder.user.is_admin
    }

    async fn find(&self, _holder: &Holder, path: &[String]) -> Result<Option<Resource>, Error> {
        let jobs = self.jobs.all().await;
        let nzbs = |category: &str, at: &[String]| -> Vec<(Props, String)> {
            jobs.iter()
                .filter(|job| job.category_folder() == category)
                .map(|job| (nzb_props(job, at), job.id().to_string()))
                .collect()
        };
        // Every category an app may add to is a folder, also an empty one.
        let mut folders = categories(
            jobs.iter()
                .filter(|j| j.category_folder() != DEFAULT_CATEGORY),
        );
        for name in self.jobs.categories().await? {
            if !folders.iter().any(|f| f.path[0] == name) {
                folders.push(Props::folder(vec![name], None));
            }
        }
        let (category, name) = match path {
            [] => {
                folders.extend(nzbs(DEFAULT_CATEGORY, path).into_iter().map(|(p, _)| p));
                return Ok(Some(folder(path, folders)));
            }
            [category] if folders.iter().any(|f| f.path[0] == *category) => {
                let children = nzbs(category, path).into_iter().map(|(p, _)| p).collect();
                return Ok(Some(folder(path, children)));
            }
            [name] => (DEFAULT_CATEGORY, name),
            [category, name] => (category.as_str(), name),
            _ => return Ok(None),
        };
        // An app looks for what it uploaded under the name it gave.
        let (name, _) = without_password(name);
        let at = &path[..path.len() - 1];
        Ok(nzbs(category, at)
            .into_iter()
            .find(|(props, _)| props.path.last() == Some(&name))
            .map(|(props, id)| Resource::File { props, id }))
    }

    async fn read(&self, _holder: &Holder, id: &str, request: Request) -> Response {
        let method = request.method().clone();
        let jobs = self.jobs.all().await;
        let job = jobs.iter().find(|job| job.id() == id);
        let Some((job, nzb)) = job.and_then(|j| Some((j, j.downloader.engine().nzb(id)?))) else {
            return text_page(StatusCode::NOT_FOUND, &method);
        };
        let length = nzb.len();
        let body = match method {
            Method::HEAD => Body::empty(),
            _ => Body::from(nzb),
        };
        let mut response = Response::new(body);
        let headers = response.headers_mut();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(NZB_TYPE));
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private"));
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        let etag = nzb_props(job, &[]).etag;
        if let Some(etag) = etag.and_then(|e| HeaderValue::from_str(&e).ok()) {
            headers.insert(header::ETAG, etag);
        }
        response
    }

    fn takes_upload(&self, path: &[String]) -> bool {
        matches!(path, [name] | [_, name] if nzb_stem(name).is_some())
    }

    async fn upload(&self, _holder: &Holder, path: &[String], request: Request) -> Response {
        let method = request.method().clone();
        let (category, name) = match path {
            [name] => (DEFAULT_CATEGORY, name),
            [category, name] => (category.as_str(), name),
            _ => return text_page(StatusCode::NOT_FOUND, &method),
        };
        // A part of a file is not an NZB (RFC 9110, 14.4).
        if request.headers().contains_key(header::CONTENT_RANGE) {
            return text_page(StatusCode::BAD_REQUEST, &method);
        }
        let Ok(nzb) = axum::body::to_bytes(request.into_body(), MAX_NZB).await else {
            return text_page(StatusCode::PAYLOAD_TOO_LARGE, &method);
        };
        let added = self
            .jobs
            .add(nzb.into(), name, None, category, Taken::Refuse)
            .await;
        match added {
            Ok(_) => text_page(StatusCode::CREATED, &method),
            Err(AddError::Failed(e)) => internal("add a download", e.as_ref(), &method),
            Err(refused) => {
                tracing::info!(reason = %refused, "usenet api: refused an uploaded NZB");
                text_page(
                    match refused {
                        // Its folder does not exist (RFC 4918, 9.7.1), or the name is taken.
                        AddError::UnknownCategory | AddError::Exists => StatusCode::CONFLICT,
                        AddError::Refused(_) => StatusCode::UNPROCESSABLE_ENTITY,
                        _ => StatusCode::SERVICE_UNAVAILABLE,
                    },
                    &method,
                )
            }
        }
    }
}
