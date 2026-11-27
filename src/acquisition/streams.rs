//! The glue between the built-in engines, the importer and storage for
//! on-demand files: [`EngineStreams`] lists an on-demand download's files
//! for the importer, and [`EngineOpener`] opens a marker's bytes for vod.

use std::pin::Pin;
use std::time::Duration;

use async_trait::async_trait;

use super::import::{StreamFile, StreamFiles};
use crate::admin::acquisition::store::Store as ClientStore;
use crate::download::{engine_torrent, engine_usenet, ClientKind, STREAM_PREFIX};
use crate::storage::stream::{Marker, Opener, Stream};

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

    /// Finds a Usenet provider's settings in `clients` when its engine is
    /// not running yet (after a restart).
    pub fn with_clients(mut self, clients: ClientStore) -> EngineOpener {
        self.clients = Some(clients);
        self
    }
}

impl Opener for EngineOpener {
    fn open(
        &self,
        marker: &Marker,
    ) -> Result<(Pin<Box<dyn Stream>>, tokio::runtime::Handle), String> {
        let marker = marker.clone();
        let clients = self.clients.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.runtime.spawn(async move {
            let result = async {
                match marker {
                    Marker::Torrent { hash, file, .. } => {
                        let engine = engine_torrent::engine().await.map_err(|e| e.to_string())?;
                        engine
                            .open_file(&hash, file)
                            .await
                            .map_err(|e| e.to_string())
                    }
                    Marker::Usenet {
                        server,
                        layout,
                        name,
                        job,
                        ..
                    } => {
                        let engine = match engine_usenet::running(&server).await {
                            Some(e) => e,
                            None => {
                                let clients = clients
                                    .ok_or_else(|| "no Usenet provider is known".to_string())?;
                                let list =
                                    clients.list_clients().await.map_err(|e| e.to_string())?;
                                let stored = list
                                    .into_iter()
                                    .find(|c| {
                                        c.settings.client_kind() == ClientKind::BuiltinUsenet
                                            && engine_usenet::Server::of(
                                                &c.settings.connection(&c.secret),
                                            )
                                            .key()
                                                == server
                                    })
                                    .ok_or_else(|| {
                                        "the Usenet provider of this file is no longer set up"
                                            .to_string()
                                    })?;
                                engine_usenet::engine(&engine_usenet::Server::of(
                                    &stored.settings.connection(&stored.secret),
                                ))
                                .await
                                .map_err(|e| e.to_string())?
                            }
                        };
                        engine
                            .open_marker(&layout, &name, job.as_deref())
                            .map_err(|e| e.to_string())
                    }
                }
            }
            .await;
            let _ = tx.send(result);
        });
        let stream = rx
            .recv_timeout(OPEN_TIMEOUT)
            .map_err(|_| "the engine did not open the file in time".to_string())??;
        Ok((stream, self.runtime.clone()))
    }
}
