//! The glue between the built-in engines, the importer and storage for
//! on-demand files: [`EngineStreams`] lists an on-demand download's files
//! for the importer, and [`EngineOpener`] opens a marker's bytes for vod.

use std::pin::Pin;
use std::time::Duration;

use async_trait::async_trait;

use super::import::{StreamFile, StreamFiles};
use crate::acquisition::clients::store::Store as ClientStore;
use crate::download::{engine_torrent, engine_usenet, ClientKind, STREAM_PREFIX};
use moss_vodengine::storage::stream::{Marker, OpenError, Opener, Stream, Unavailable};

/// How long opening a stream may take (a torrent may need peers first).
const OPEN_TIMEOUT: Duration = Duration::from_secs(60);

/// Lists on-demand downloads of the built-in engines.
pub struct EngineStreams;

#[async_trait]
impl StreamFiles for EngineStreams {
    async fn files(&self, output: &str) -> Result<Vec<StreamFile>, String> {
        if let Some(id) = output.strip_prefix(engine_usenet::STREAM_PREFIX) {
            let engine = engine_usenet::with_job(id)
                .await
                .ok_or_else(|| "the Usenet engine no longer has the job".to_string())?;
            let files = engine
                .files(id)
                .ok_or_else(|| "the job's files are not known".to_string())?;
            let server = engine_usenet::key_of(&engine).to_string();
            return Ok(files
                .into_iter()
                .map(|(path, size, layout)| StreamFile {
                    path: path.clone(),
                    size,
                    marker: Marker::Usenet {
                        server: server.clone(),
                        layout,
                        size,
                        name: path,
                        job: Some(id.to_string()),
                    },
                })
                .collect());
        }
        let hash = output
            .strip_prefix(STREAM_PREFIX)
            .ok_or_else(|| "not an on-demand download".to_string())?;
        let engine = engine_torrent::engine().await.map_err(|e| e.to_string())?;
        let files = engine
            .files(hash)
            .ok_or_else(|| "the torrent's files are not known yet".to_string())?;
        Ok(files
            .into_iter()
            .map(|f| StreamFile {
                path: f.path.clone(),
                size: f.size,
                marker: Marker::Torrent {
                    hash: hash.to_string(),
                    file: f.index,
                    size: f.size,
                    name: f.path,
                },
            })
            .collect())
    }
}

/// Opens markers on the app's runtime.
pub struct EngineOpener {
    runtime: tokio::runtime::Handle,
    clients: Option<ClientStore>,
}

impl EngineOpener {
    /// An opener that drives the engines on `runtime`.
    pub fn new(runtime: tokio::runtime::Handle) -> EngineOpener {
        EngineOpener {
            runtime,
            clients: None,
        }
    }

    /// Checks markers against the download clients in `clients`: a file
    /// whose client is gone is [`Unavailable`], and a Usenet engine runs on
    /// the stored provider settings (also after a restart). Without a store
    /// only running engines count.
    pub fn with_clients(mut self, clients: ClientStore) -> EngineOpener {
        self.clients = Some(clients);
        self
    }
}

/// What a marker's source is, once [`source`] found it set up.
enum Source {
    /// The stored provider of a Usenet marker; `None` when the opener has no
    /// client store and the provider's engine runs.
    Usenet(Option<engine_usenet::Server>),
    /// A torrent marker with the built-in torrent client set up.
    Torrent,
}

/// Finds the source of `marker` without network: the engine must be set up
/// in this process and its download client must still exist. A client store
/// that cannot be read is an error (not [`Unavailable`]).
async fn source(clients: Option<&ClientStore>, marker: &Marker) -> Result<Source, OpenError> {
    match marker {
        Marker::Usenet { server, .. } => {
            if !engine_usenet::configured() {
                return Err(Unavailable::EngineStopped.into());
            }
            let Some(clients) = clients else {
                return match engine_usenet::running(server).await {
                    Some(_) => Ok(Source::Usenet(None)),
                    None => Err(Unavailable::ProviderRemoved.into()),
                };
            };
            let list = clients
                .list_clients()
                .await
                .map_err(|e| OpenError::Failed(format!("cannot read the download clients: {e}")))?;
            list.into_iter()
                .filter(|c| c.settings.client_kind() == ClientKind::BuiltinUsenet)
                .map(|c| engine_usenet::Server::of(&c.settings.connection(&c.secret)))
                .find(|s| s.key() == *server)
                .map(|s| Source::Usenet(Some(s)))
                .ok_or(Unavailable::ProviderRemoved.into())
        }
        Marker::Torrent { hash, .. } => {
            if !engine_torrent::configured() {
                return Err(Unavailable::EngineStopped.into());
            }
            if let Some(clients) = clients {
                let list = clients.list_clients().await.map_err(|e| {
                    OpenError::Failed(format!("cannot read the download clients: {e}"))
                })?;
                if !list
                    .iter()
                    .any(|c| c.settings.client_kind() == ClientKind::BuiltinTorrent)
                {
                    return Err(Unavailable::TorrentRemoved.into());
                }
            }
            // A running engine knows its torrents; one not started yet is
            // asked when the file opens.
            if engine_torrent::running().is_some_and(|e| !e.has(hash)) {
                return Err(Unavailable::TorrentRemoved.into());
            }
            Ok(Source::Torrent)
        }
    }
}

#[async_trait]
impl Opener for EngineOpener {
    async fn check(&self, marker: &Marker) -> Result<(), Unavailable> {
        match source(self.clients.as_ref(), marker).await {
            Ok(_) => Ok(()),
            Err(OpenError::Unavailable(u)) => Err(u),
            // Not a fact about the source: the open reports it.
            Err(OpenError::Failed(e)) => {
                tracing::warn!(error = %e, "stream: cannot check the file's source");
                Ok(())
            }
        }
    }

    fn open(
        &self,
        marker: &Marker,
    ) -> Result<(Pin<Box<dyn Stream>>, tokio::runtime::Handle), OpenError> {
        let marker = marker.clone();
        let clients = self.clients.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.runtime.spawn(async move {
            let result = async {
                let found = source(clients.as_ref(), &marker).await?;
                match (marker, found) {
                    (Marker::Torrent { hash, file, .. }, _) => {
                        let engine = engine_torrent::engine()
                            .await
                            .map_err(|e| OpenError::Failed(e.to_string()))?;
                        if !engine.has(&hash) {
                            return Err(Unavailable::TorrentRemoved.into());
                        }
                        engine
                            .open_file(&hash, file)
                            .await
                            .map_err(|e| OpenError::Failed(e.to_string()))
                    }
                    (
                        Marker::Usenet {
                            server,
                            layout,
                            name,
                            job,
                            ..
                        },
                        found,
                    ) => {
                        let engine = match found {
                            // The stored settings apply to a running engine
                            // too (a new password reaches it here).
                            Source::Usenet(Some(stored)) => engine_usenet::engine(&stored)
                                .await
                                .map_err(|e| OpenError::Failed(e.to_string()))?,
                            _ => engine_usenet::running(&server)
                                .await
                                .ok_or(Unavailable::ProviderRemoved)?,
                        };
                        engine
                            .open_marker(&layout, &name, job.as_deref())
                            .map_err(|e| OpenError::Failed(e.to_string()))
                    }
                }
            }
            .await;
            let _ = tx.send(result);
        });
        // An engine that cannot open in time is waiting for peers or a
        // provider that does not answer.
        let stream = rx.recv_timeout(OPEN_TIMEOUT).map_err(|e| match e {
            std::sync::mpsc::RecvTimeoutError::Timeout => {
                OpenError::Unavailable(Unavailable::ProviderUnreachable)
            }
            std::sync::mpsc::RecvTimeoutError::Disconnected => {
                OpenError::Failed("the engine stopped opening the file".to_string())
            }
        })??;
        Ok((stream, self.runtime.clone()))
    }
}
