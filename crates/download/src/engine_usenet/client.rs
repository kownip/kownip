use std::sync::Arc;
use std::time::Duration;

use moss_usenet::nntp::{
    Client, ClientOptions, Error as NntpError, NoMetrics, Provider, Secret,
    Workload as NntpWorkload,
};
use moss_usenet::plan;

use crate::{Connection, Error};

/// How many connections the engine opens to one provider by default.
pub const DEFAULT_CONNECTIONS: usize = 8;

/// How long a provider connection may idle before it closes, down to the
/// kept-open ones (`fast_start.idle_connections`), which get a keepalive instead.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// A provider.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Server {
    /// Host name.
    pub host: String,
    /// Port (563 for TLS, 119 plain).
    pub port: u16,
    /// Implicit TLS with certificate checks.
    pub tls: bool,
    /// User name; empty for none.
    pub username: String,
    /// Password.
    pub password: String,
    /// Connections to open.
    pub connections: usize,
    /// Fast start and download ahead.
    pub fast_start: crate::fast_start::Settings,
}

/// The key of the provider at `host`, `port` for `username` (never holds
/// the password).
pub fn provider_key(host: &str, port: u16, username: &str) -> String {
    format!("{host}:{port}:{username}")
}

impl Server {
    /// A stable key for the provider (never holds the password).
    pub fn key(&self) -> String {
        provider_key(&self.host, self.port, &self.username)
    }

    /// Whether `other` is the same provider account with the same
    /// connections, kept-open ones included (other settings may differ).
    pub(super) fn same_provider(&self, other: &Server) -> bool {
        self.host == other.host
            && self.port == other.port
            && self.tls == other.tls
            && self.username == other.username
            && self.password == other.password
            && self.connections == other.connections
            && self.fast_start.idle_connections == other.fast_start.idle_connections
    }

    /// The provider of a `usenet` client's connection.
    pub fn of(connection: &Connection) -> Server {
        Server {
            host: connection.host.trim().to_string(),
            port: if connection.port == 0 {
                if connection.tls {
                    563
                } else {
                    119
                }
            } else {
                connection.port
            },
            tls: connection.tls,
            username: connection.username.clone(),
            password: connection.secret.reveal().to_string(),
            connections: connection
                .connections
                .map_or(DEFAULT_CONNECTIONS, |n| n as usize),
            fast_start: connection.fast_start,
        }
    }
}

/// The parts of an NZB kept after import: the PAR2 set, the data files
/// and the posted date.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct UsenetRelease {
    /// The earliest file date in the NZB, in Unix ms.
    pub posted_at: Option<i64>,
    /// The PAR2 volumes, in NZB order.
    pub par2: Vec<Par2Volume>,
    /// The other files (what the PAR2 set protects), in NZB order. Empty in
    /// a release kept before they were.
    #[serde(default)]
    pub files: Vec<DataFile>,
}

/// One file of a post that is not a PAR2 volume.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DataFile {
    /// The file name from the NZB subject.
    pub name: String,
    /// The segments, in order (`size` is `None`).
    pub segments: Vec<Par2Segment>,
}

/// One PAR2 file of a post.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Par2Volume {
    /// The file name from the NZB subject.
    pub name: String,
    /// The decoded size of the whole file (from the first article); `None`
    /// when the article could not be read.
    pub size: Option<u64>,
    /// The segments, in order.
    pub segments: Vec<Par2Segment>,
}

/// One article of a PAR2 file.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Par2Segment {
    /// The message id, without angle brackets.
    pub id: String,
    /// The article size in the NZB (encoded bytes).
    pub bytes: u32,
    /// The decoded size; `None` when the file size is not known.
    #[serde(default)]
    pub size: Option<u32>,
}

pub(super) fn release_from_plan(release: plan::Release) -> UsenetRelease {
    let map_seg = |s: plan::ReleaseSegment| Par2Segment {
        id: s.id,
        bytes: s.bytes,
        size: s.size,
    };
    UsenetRelease {
        posted_at: release.posted_at,
        par2: release
            .par2
            .into_iter()
            .map(|v| Par2Volume {
                name: v.name,
                size: v.size,
                segments: v.segments.into_iter().map(map_seg).collect(),
            })
            .collect(),
        files: release
            .files
            .into_iter()
            .map(|f| DataFile {
                name: f.name,
                segments: f.segments.into_iter().map(map_seg).collect(),
            })
            .collect(),
    }
}

/// Priority lane for adapter NNTP calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Workload {
    Queue,
    Health,
}

impl Workload {
    fn to_nntp(self) -> NntpWorkload {
        match self {
            Self::Queue => NntpWorkload::Queue,
            Self::Health => NntpWorkload::Health,
        }
    }
}

/// A decoded article body returned by [`UsenetClient::body`].
#[derive(Debug, Clone)]
pub struct ArticleBody {
    pub data: bytes::Bytes,
    pub offset: u64,
    pub file_size: u64,
}

/// Safe NNTP article failure exposed by [`UsenetClient`]. Never leaks
/// provider hosts, user names, or passwords.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArticleError {
    /// Article missing (430).
    NotFound,
    /// Article corrupt or failed yEnc/CRC decoding.
    Corrupt,
    /// Transient or connection/configuration failure, safe to log or surface.
    Transient(&'static str),
}

fn map_nntp_error(e: &NntpError) -> ArticleError {
    match e {
        NntpError::NotFound => ArticleError::NotFound,
        NntpError::Yenc(_) | NntpError::CrcMismatch { .. } | NntpError::TooLarge => {
            ArticleError::Corrupt
        }
        NntpError::Io(_) | NntpError::Closed => {
            ArticleError::Transient("the connection to the provider failed")
        }
        NntpError::Timeout => ArticleError::Transient("the provider did not answer in time"),
        NntpError::AuthRejected { .. } => {
            ArticleError::Transient("the provider refused the login")
        }
        NntpError::Tls(_) => ArticleError::Transient("the TLS connection to the provider failed"),
        NntpError::Unavailable => ArticleError::Transient("the provider is unavailable"),
        _ => ArticleError::Transient("the provider answered with an error"),
    }
}

/// Adapter wrapper around the NNTP client for health checks, repairs, and
/// `usenet-check`.
#[derive(Clone)]
pub struct UsenetClient(pub(super) Arc<Client>);

impl UsenetClient {
    /// Whether the article exists on any provider or local repair.
    pub async fn stat(&self, id: &str, workload: Workload) -> Result<(), ArticleError> {
        self.0
            .stat(id, workload.to_nntp())
            .await
            .map_err(|e| map_nntp_error(&e))
    }

    /// Fetches and decodes one article body.
    pub async fn body(&self, id: &str, workload: Workload) -> Result<ArticleBody, ArticleError> {
        let body = self
            .0
            .body(id, workload.to_nntp(), Default::default())
            .await
            .map_err(|e| map_nntp_error(&e))?;
        Ok(ArticleBody {
            data: body.data,
            offset: body.offset,
            file_size: body.file_size,
        })
    }

    /// Opens kept-open connections up to `min_connections`.
    pub async fn warm(&self) {
        self.0.warm().await;
    }

    /// Opens up to `connections` on the first healthy provider level and checks
    /// for any immediate connection/authentication error.
    pub async fn verify_connection(&self) -> Result<(), Error> {
        self.0.prewarm(1).await;
        if let Some(err) = self
            .0
            .providers()
            .into_iter()
            .find_map(|p| p.connect_error)
        {
            return Err(Error::Refused(err.to_string()));
        }
        Ok(())
    }
}

pub(super) fn to_provider(server: &Server, priority: u32) -> Provider {
    let max_connections = server.connections.max(1);
    Provider {
        key: server.key(),
        host: server.host.clone(),
        port: server.port,
        tls: server.tls,
        user: server.username.clone(),
        secret: Secret::new(server.password.clone()),
        max_connections,
        min_connections: (server.fast_start.idle_connections as usize).min(max_connections),
        priority,
        backup: false,
    }
}

/// A standalone NNTP client for `server`, apart from any [`super::UsenetRuntime`]
/// (used by `BuiltinUsenet::test` and `usenet-check`).
pub fn client_for(server: &Server) -> Result<UsenetClient, Error> {
    client_for_servers(std::slice::from_ref(server))
}

/// A standalone multi-provider NNTP client for `servers`, ordered by slice order.
pub fn client_for_servers(servers: &[Server]) -> Result<UsenetClient, Error> {
    let providers: Vec<Provider> = servers
        .iter()
        .enumerate()
        .map(|(i, s)| to_provider(s, i as u32))
        .collect();
    let options = ClientOptions {
        pipeline_depth: 4,
        timeout: Duration::from_secs(30),
        idle_timeout: IDLE_TIMEOUT,
    };
    let client = Client::new(providers, options, Arc::new(NoMetrics)).map_err(super::err)?;
    Ok(UsenetClient(Arc::new(client)))
}
