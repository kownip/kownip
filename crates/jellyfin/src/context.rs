//! What every handler can reach: the moss services the layer translates for,
//! and the facts about this server that the apps read.

use std::path::PathBuf;
use std::sync::Arc;

use moss_accounts::{auth, devicesignin, users};
use moss_catalog::reads::Reads;
use moss_files::download::Downloads;
use moss_platform::config::publicurl::PublicUrl;
use moss_platform::db::Db;
use moss_platform::http::client_addr::TrustedProxies;
use moss_playback::mediabytes::Counter;
use moss_playback::sessions::{Registry, Stopper};
use moss_playback::{progress, start};

/// The shared state of every handler. It holds only `Arc`s, so a clone is
/// cheap. An area that needs another moss service adds a field here.
#[derive(Clone)]
pub struct Context {
    /// Sign-in and sessions: the same service `/api/v1` uses, so the counts
    /// of failed sign-ins are shared.
    pub auth: Arc<auth::Service>,
    /// The accounts.
    pub users: Arc<users::Service>,
    /// Device sign-in, which Quick Connect uses: the same service as the
    /// sign-in of a TV in `/api/v1`.
    pub device_signin: Arc<devicesignin::Service>,
    /// This server's name, id and address.
    pub server: Arc<Server>,
    /// The proxies whose `X-Forwarded-For` gives the client address.
    pub trusted_proxies: Arc<TrustedProxies>,
    /// The library: titles, watch state, art and segments.
    pub media: Arc<Media>,
    /// Playback: starts, file bytes, subtitles and sessions.
    pub playback: Arc<Playback>,
}

/// The moss services the playback routes translate for: the same ones the
/// `/api/v1` playback, download and session routes use.
pub struct Playback {
    /// Starts playback: file choice, grants, the direct-play decision and
    /// the session.
    pub start: start::Service,
    /// Serves a file's bytes (ranges, validators, on-demand files).
    pub downloads: Downloads,
    /// The open playback sessions, which the streams list shows.
    pub sessions: Arc<Registry>,
    /// Ends a session as `DELETE /api/v1/playback/sessions/{id}` does.
    pub stopper: Stopper,
    /// The vod engine, which serves the subtitle documents of a file.
    pub engine: Arc<dyn moss_vodengine::Engine>,
    /// Counts the media bytes served.
    pub counter: Arc<Counter>,
}

/// The moss services the library routes read through. Each applies the
/// caller's library grants itself.
pub struct Media {
    /// The catalog reads, with the library grants.
    pub reads: Reads,
    /// Watch progress, Continue Watching and Next Up, with the grants.
    pub progress: progress::Service,
    /// The database, for the media segments of a file.
    pub db: Db,
    /// The data folder the art is stored under.
    pub data_dir: PathBuf,
}

/// Reads a live value.
pub type Read<T> = Arc<dyn Fn() -> T + Send + Sync>;

/// The facts about this server that the apps read.
pub struct Server {
    /// The id the apps keep the server by: 32 lower-case hex characters,
    /// made once and stored.
    pub id: String,
    name: Read<String>,
    public_url: Read<Option<PublicUrl>>,
}

impl Server {
    /// A server with the stored `id`, whose name and public URL are read
    /// live through `name` and `public_url`.
    pub fn new(id: String, name: Read<String>, public_url: Read<Option<PublicUrl>>) -> Server {
        Server {
            id,
            name,
            public_url,
        }
    }

    /// The name the apps show: the server name setting, or "kownip" when it
    /// is empty (an app needs a name to show).
    pub fn name(&self) -> String {
        let name = (self.name)();
        let name = name.trim();
        if name.is_empty() {
            "kownip".to_string()
        } else {
            name.to_string()
        }
    }

    /// The public URL setting, when it is set.
    pub fn public_url(&self) -> Option<PublicUrl> {
        (self.public_url)()
    }
}
