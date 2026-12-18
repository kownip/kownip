//! What a request carries: the parameters of the query and the form, and the
//! uploaded NZB.

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{ready, Context, Poll};

use axum::body::{Body, BodyDataStream, Bytes};
use futures_util::Stream;
use http::{header, HeaderMap};
use multer::{Constraints, Field, Multipart, SizeLimit};

use super::{Params, Refused};
use crate::jobs::MAX_NZB;

/// The largest text of a form: a URL-encoded body, or one field. Also how much of a
/// form may be read before the key in it is checked.
const MAX_TEXT: usize = 64 << 10;

/// The most text fields of a form.
const MAX_FIELDS: usize = 50;

/// The parameters of a query or a URL-encoded form.
pub(super) fn query(text: &str) -> Params {
    url::form_urlencoded::parse(text.as_bytes())
        .into_owned()
        .collect()
}

/// The last part of the path of `url`, as a file name.
pub(super) fn name_in_url(url: &str) -> String {
    let path = url::Url::parse(url).ok();
    let last = path
        .as_ref()
        .and_then(|url| url.path_segments()?.next_back());
    last.unwrap_or_default().to_string()
}

/// The uploaded file.
pub(super) struct File {
    pub(super) name: String,
    pub(super) bytes: Vec<u8>,
}

/// The body of a request.
pub(super) enum Form {
    /// It has none that says anything.
    None,
    /// A URL-encoded form.
    Text(Body),
    /// A multipart form, read up to its file (the field read last).
    Parts {
        parts: Box<Multipart<'static>>,
        file: Option<Box<Field<'static>>>,
        /// See [`Form::trust`].
        trusted: Arc<AtomicBool>,
    },
}

/// A body that gives one chunk and then lets its reader work. The form reader
/// takes every chunk that is there before it looks at one, so without this an
/// NZB would be in memory before the key in front of it was checked. The reader also
/// keeps a part's header of any length: until the request is `trusted`, the body
/// ends with an error after [`MAX_TEXT`].
struct ChunkByChunk {
    body: BodyDataStream,
    gave: bool,
    read: usize,
    trusted: Arc<AtomicBool>,
}

impl Stream for ChunkByChunk {
    type Item = Result<Bytes, axum::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if std::mem::take(&mut self.gave) {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        if self.read >= MAX_TEXT && !self.trusted.load(Ordering::Relaxed) {
            let error = axum::Error::new("the form has no key in its first fields");
            return Poll::Ready(Some(Err(error)));
        }
        let chunk = ready!(Pin::new(&mut self.body).poll_next(cx));
        self.gave = chunk.is_some();
        if let Some(Ok(chunk)) = &chunk {
            self.read += chunk.len();
        }
        Poll::Ready(chunk)
    }
}

fn unreadable() -> Refused {
    Refused::new("the form could not be read")
}

impl Form {
    /// The form in `body`, by the `Content-Type` in `headers`.
    pub(super) fn of(headers: &HeaderMap, body: Body) -> Result<Form, Refused> {
        let kind = headers.get(header::CONTENT_TYPE);
        let kind = kind.and_then(|v| v.to_str().ok()).unwrap_or_default();
        let essence = kind.split(';').next().unwrap_or_default().trim();
        if essence.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
            return Ok(Form::Text(body));
        }
        if !essence.eq_ignore_ascii_case("multipart/form-data") {
            return Ok(Form::None);
        }
        let boundary = multer::parse_boundary(kind).map_err(|_| unreadable())?;
        // One byte more than an NZB may have, so the read can tell.
        let whole = (MAX_NZB + MAX_FIELDS * MAX_TEXT) as u64;
        let limits = Constraints::new().size_limit(SizeLimit::new().whole_stream(whole));
        let trusted = Arc::new(AtomicBool::new(false));
        let body = ChunkByChunk {
            body: body.into_data_stream(),
            gave: false,
            read: 0,
            trusted: Arc::clone(&trusted),
        };
        Ok(Form::Parts {
            parts: Box::new(Multipart::with_constraints(body, boundary, limits)),
            file: None,
            trusted,
        })
    }

    /// The key of the request is good: all of the form may be read.
    pub(super) fn trust(&self) {
        if let Form::Parts { trusted, .. } = self {
            trusted.store(true, Ordering::Relaxed);
        }
    }

    /// Reads the fields into `params`, up to the file: its bytes are read only
    /// once the key is known to be good. A parameter in the query stays.
    pub(super) async fn read_fields(&mut self, params: &mut Params) -> Result<(), Refused> {
        match self {
            Form::None => {}
            Form::Text(body) => {
                let body = std::mem::take(body);
                let text = axum::body::to_bytes(body, MAX_TEXT).await;
                let text = text.map_err(|_| unreadable())?;
                for (name, value) in query(&String::from_utf8_lossy(&text)) {
                    params.entry(name).or_insert(value);
                }
            }
            Form::Parts { parts, file, .. } => {
                for _ in 0..MAX_FIELDS {
                    let Some(field) = parts.next_field().await.map_err(|_| unreadable())? else {
                        return Ok(());
                    };
                    if field.file_name().is_some() {
                        *file = Some(Box::new(field));
                        return Ok(());
                    }
                    let name = field.name().unwrap_or_default().to_string();
                    let value = read(field, MAX_TEXT).await?.ok_or_else(unreadable)?;
                    let value = String::from_utf8_lossy(&value).into_owned();
                    params.entry(name).or_insert(value);
                }
                return Err(unreadable());
            }
        }
        Ok(())
    }

    /// Reads the file, and the fields after it into `params`.
    pub(super) async fn read_file(&mut self, params: &mut Params) -> Result<Option<File>, Refused> {
        let Form::Parts { file, .. } = self else {
            return Ok(None);
        };
        let Some(field) = file.take() else {
            return Ok(None);
        };
        let name = field.file_name().unwrap_or_default().to_string();
        let bytes = read(*field, MAX_NZB)
            .await?
            .ok_or_else(|| Refused::new(format!("the NZB is larger than {} MB", MAX_NZB >> 20)))?;
        self.read_fields(params).await?;
        Ok(Some(File { name, bytes }))
    }
}

/// The bytes of `field`, `None` when there are more than `max`.
async fn read(mut field: Field<'static>, max: usize) -> Result<Option<Vec<u8>>, Refused> {
    let mut out = Vec::new();
    while let Some(chunk) = field.chunk().await.map_err(|_| unreadable())? {
        if out.len() + chunk.len() > max {
            return Ok(None);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(Some(out))
}
