//! The glue between the built-in engines, the importer and storage for
//! on-demand files: [`EngineStreams`] lists an on-demand download's files
//! for the importer, and [`EngineOpener`] opens a marker's bytes for vod.

use std::pin::Pin;
use std::time::Duration;

use async_trait::async_trait;

use super::import::{StreamFile, StreamFiles};
use crate::download::{engine_torrent, STREAM_PREFIX};
use crate::storage::stream::{Marker, Opener, Stream};

/// How long opening a stream may take (a torrent may need peers first).
const OPEN_TIMEOUT: Duration = Duration::from_secs(60);

/// Lists on-demand downloads of the built-in engines.
pub struct EngineStreams;

#[async_trait]
impl StreamFiles for EngineStreams {
    async fn files(&self, output: &str) -> Result<Vec<StreamFile>, String> {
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
}

impl EngineOpener {
    /// An opener that drives the engines on `runtime`.
    pub fn new(runtime: tokio::runtime::Handle) -> EngineOpener {
        EngineOpener { runtime }
    }
}

impl Opener for EngineOpener {
    fn open(
        &self,
        marker: &Marker,
    ) -> Result<(Pin<Box<dyn Stream>>, tokio::runtime::Handle), String> {
        let marker = marker.clone();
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
