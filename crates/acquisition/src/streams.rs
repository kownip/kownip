//! The glue between the built-in engines, the importer and storage for
//! on-demand files: [`EngineStreams`] lists an on-demand download's files
//! for the importer, and [`EngineOpener`] opens a marker's bytes for vod.

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

use super::import::{StreamFile, StreamFiles};
use crate::clients::store::Store as ClientStore;
use moss_download::{engine_torrent, engine_usenet, ClientKind, STREAM_PREFIX};
use moss_vodengine::storage::stream::{CheckError, Marker, OpenError, Opener, Stream, Unavailable};

/// How long opening a stream may take (a torrent may need peers first).
const OPEN_TIMEOUT: Duration = Duration::from_secs(60);

/// Lists on-demand downloads of the built-in engines.
pub struct EngineStreams {
    usenet: Arc<engine_usenet::UsenetRuntime>,
}

impl EngineStreams {
    /// Lists on-demand downloads using `usenet` for built-in Usenet jobs.
    pub fn new(usenet: Arc<engine_usenet::UsenetRuntime>) -> EngineStreams {
        EngineStreams { usenet }
    }
}

#[async_trait]
impl StreamFiles for EngineStreams {
    async fn files(&self, output: &str) -> Result<Vec<StreamFile>, String> {
        if let Some(id) = output.strip_prefix(engine_usenet::STREAM_PREFIX) {
            let engine = self
                .usenet
                .with_job(id)
                .await
                .ok_or_else(|| "the Usenet engine no longer has the job".to_string())?;
            let files = engine
                .files(id)
                .ok_or_else(|| "the job's files are not known".to_string())?;
            return Ok(files
                .into_iter()
                .map(|(path, size, layout)| StreamFile {
                    path: path.clone(),
                    size,
                    marker: Marker::Usenet {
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
    usenet: Arc<engine_usenet::UsenetRuntime>,
    clients: Option<ClientStore>,
}

impl EngineOpener {
    /// An opener that drives the engines on `runtime`, using `usenet` for
    /// Usenet stream markers.
    pub fn new(
        runtime: tokio::runtime::Handle,
        usenet: Arc<engine_usenet::UsenetRuntime>,
    ) -> EngineOpener {
        EngineOpener {
            runtime,
            usenet,
            clients: None,
        }
    }

    /// Checks markers against the download clients in `clients`: a Usenet
    /// marker requires at least one enabled built-in Usenet client, and a
    /// torrent marker requires the built-in torrent client. Without a store,
    /// Usenet reads require at least one provider configured on `usenet`.
    pub fn with_clients(mut self, clients: ClientStore) -> EngineOpener {
        self.clients = Some(clients);
        self
    }
}

/// What a marker's source is, once [`source`] found it set up.
enum Source {
    /// Enabled Usenet provider settings from `clients` (`None` when the opener
    /// has no client store and `usenet` already holds providers).
    Usenet(Option<Vec<engine_usenet::Server>>),
    /// A torrent marker with the built-in torrent client set up.
    Torrent,
}

/// Finds the source of `marker` without network: the engine must be set up
/// in this process and its download client must still exist. A client store
/// that cannot be read is an error (not [`Unavailable`]).
async fn source(
    clients: Option<&ClientStore>,
    usenet: &engine_usenet::UsenetRuntime,
    marker: &Marker,
) -> Result<Source, OpenError> {
    match marker {
        Marker::Usenet { .. } => {
            let Some(clients) = clients else {
                return if usenet.has_providers() {
                    Ok(Source::Usenet(None))
                } else {
                    Err(Unavailable::ProviderRemoved.into())
                };
            };
            let list = clients
                .list_clients()
                .await
                .map_err(|e| OpenError::Failed(format!("cannot read the download clients: {e}")))?;
            let servers: Vec<engine_usenet::Server> = list
                .into_iter()
                .filter(|c| {
                    c.settings.client_kind() == ClientKind::BuiltinUsenet && c.settings.enabled
                })
                .map(|c| engine_usenet::Server::of(&c.settings.connection(&c.secret)))
                .collect();
            if servers.is_empty() {
                Err(Unavailable::ProviderRemoved.into())
            } else {
                Ok(Source::Usenet(Some(servers)))
            }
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
    async fn check(&self, marker: &Marker) -> Result<(), CheckError> {
        match source(self.clients.as_ref(), &self.usenet, marker).await {
            Ok(Source::Usenet(_)) => {
                if let Marker::Usenet { layout, .. } = marker {
                    engine_usenet::validate_layout(layout)
                        .map_err(|e| CheckError::InvalidMarker(format!("bad layout: {e}")))?;
                }
                Ok(())
            }
            Ok(Source::Torrent) => Ok(()),
            Err(OpenError::Unavailable(u)) => Err(u.into()),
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
        let usenet = Arc::clone(&self.usenet);
        let (tx, rx) = std::sync::mpsc::channel();
        self.runtime.spawn(async move {
            let result = async {
                let found = source(clients.as_ref(), &usenet, &marker).await?;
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
                            layout, name, job, ..
                        },
                        Source::Usenet(servers),
                    ) => {
                        if let Some(servers) = servers {
                            usenet
                                .sync_providers(servers)
                                .await
                                .map_err(|e| OpenError::Failed(e.to_string()))?;
                        }
                        usenet
                            .open_marker(&layout, &name, job.as_deref())
                            .await
                            .map_err(|e| OpenError::Failed(e.to_string()))
                    }
                    (Marker::Usenet { .. }, Source::Torrent) => {
                        unreachable!("Usenet marker checked as Usenet source")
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

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime() -> (tempfile::TempDir, Arc<engine_usenet::UsenetRuntime>) {
        let dir = tempfile::tempdir().expect("tempdir");
        let rt = Arc::new(engine_usenet::UsenetRuntime::new(dir.path().to_path_buf()));
        (dir, rt)
    }

    fn usenet_marker(layout: &str) -> Marker {
        Marker::Usenet {
            layout: layout.to_string(),
            size: 10,
            name: "a.mkv".to_string(),
            job: None,
        }
    }

    #[tokio::test]
    async fn check_rejects_invalid_usenet_layout_only_when_provider_is_present() {
        let (_dir, usenet) = runtime();
        let opener = EngineOpener::new(tokio::runtime::Handle::current(), Arc::clone(&usenet));

        // Without any provider configured, availability wins over layout parsing.
        assert_eq!(
            opener.check(&usenet_marker("AAAA")).await,
            Err(CheckError::Unavailable(Unavailable::ProviderRemoved))
        );

        usenet
            .sync_providers(vec![engine_usenet::Server {
                host: "news.example".to_string(),
                port: 563,
                tls: true,
                username: String::new(),
                password: String::new(),
                connections: 2,
                fast_start: Default::default(),
            }])
            .await
            .expect("sync providers");

        // Pre-U4 InfiniDysk base64 blobs fail layout validation as InvalidMarker.
        assert!(matches!(
            opener.check(&usenet_marker("SURCAQ==")).await,
            Err(CheckError::InvalidMarker(_))
        ));

        // Current Source JSON layout passes check without hitting the network.
        let valid_layout = r#"{"kind":"plain","layout":{"version":1,"segments":[{"message_id":"a@b","size":10}]}}"#;
        assert_eq!(opener.check(&usenet_marker(valid_layout)).await, Ok(()));
    }
}
