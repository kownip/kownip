//! Blackhole folders: for any client without an adapter. moss writes the
//! `.nzb` or `.torrent` (or a `.magnet` file holding the link) into a watch
//! folder the client picks up, and looks for the finished download in a
//! completed folder. Both paths are as moss sees them.
//!
//! An item's id is the name of the file moss wrote, without its extension;
//! a finished download is found by that name (a file's name without its
//! extension, or a folder's name) in the completed folder.

use std::path::{Path, PathBuf};

use async_trait::async_trait;

use super::{
    ClientKind, ClientStatus, Connection, DownloadClient, DownloadItem, Error, Grab, GrabSource,
    ItemStatus,
};
use moss_release::Protocol;

/// A pair of folders.
pub struct Blackhole {
    connection: Connection,
    protocol: Protocol,
}

impl Blackhole {
    /// A blackhole for `protocol` over the folders in `connection`.
    pub fn new(connection: Connection, protocol: Protocol) -> Blackhole {
        Blackhole {
            connection,
            protocol,
        }
    }

    fn watch(&self) -> PathBuf {
        PathBuf::from(self.connection.watch_folder.trim())
    }

    fn completed(&self) -> PathBuf {
        PathBuf::from(self.connection.completed_folder.trim())
    }

    fn extensions(&self) -> &'static [&'static str] {
        match self.protocol {
            Protocol::Usenet => &["nzb"],
            Protocol::Torrent => &["torrent", "magnet"],
        }
    }
}

fn io(path: &Path, e: std::io::Error) -> Error {
    Error::Refused(format!("{}: {e}", path.display()))
}

/// The entry name without its extension, for a file; the name, for a folder.
fn stem(path: &Path, is_dir: bool) -> String {
    if is_dir {
        path.file_name()
    } else {
        path.file_stem()
    }
    .and_then(|s| s.to_str())
    .unwrap_or("")
    .to_string()
}

async fn check_dir(path: &Path, what: &str) -> Result<(), Error> {
    if path.as_os_str().is_empty() {
        return Err(Error::Refused(format!("the {what} folder is not set")));
    }
    match tokio::fs::metadata(path).await {
        Ok(m) if m.is_dir() => Ok(()),
        Ok(_) => Err(Error::Refused(format!(
            "{} is not a folder",
            path.display()
        ))),
        Err(e) => Err(io(path, e)),
    }
}

/// Writes through a temporary name so the client never sees half a file.
async fn write_whole(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let tmp = path.with_extension("kownip-partial");
    tokio::fs::write(&tmp, bytes)
        .await
        .map_err(|e| io(&tmp, e))?;
    tokio::fs::rename(&tmp, path).await.map_err(|e| io(path, e))
}

#[async_trait]
impl DownloadClient for Blackhole {
    fn kind(&self) -> ClientKind {
        match self.protocol {
            Protocol::Usenet => ClientKind::UsenetBlackhole,
            Protocol::Torrent => ClientKind::TorrentBlackhole,
        }
    }

    async fn test(&self) -> Result<ClientStatus, Error> {
        let watch = self.watch();
        let completed = self.completed();
        check_dir(&watch, "watch").await?;
        check_dir(&completed, "completed").await?;
        // The watch folder must take a file.
        let probe = watch.join(".kownip-write-test");
        tokio::fs::write(&probe, b"")
            .await
            .map_err(|e| io(&probe, e))?;
        let _ = tokio::fs::remove_file(&probe).await;
        Ok(ClientStatus {
            version: "blackhole".into(),
            output_dirs: vec![completed.display().to_string()],
        })
    }

    async fn add(&self, grab: &Grab) -> Result<String, Error> {
        let watch = self.watch();
        check_dir(&watch, "watch").await?;
        let (name, bytes) = match (&grab.source, self.protocol) {
            (GrabSource::File { file_name, bytes }, _) => (file_name.clone(), bytes.clone()),
            (GrabSource::Magnet(m), Protocol::Torrent) => {
                (format!("{}.magnet", grab.name), m.clone().into_bytes())
            }
            (GrabSource::Magnet(_), Protocol::Usenet) => {
                return Err(Error::Refused(
                    "a Usenet blackhole cannot take a magnet link".into(),
                ))
            }
            (GrabSource::Url(_), _) => {
                return Err(Error::Refused(
                    "a blackhole needs the file, not a link".into(),
                ))
            }
        };
        // Only a plain file name goes into the watch folder.
        let name = Path::new(&name)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            return Err(Error::Refused("the file has no name".into()));
        }
        let path = watch.join(&name);
        write_whole(&path, &bytes).await?;
        Ok(stem(&path, false))
    }

    async fn items(&self) -> Result<Vec<DownloadItem>, Error> {
        let category = self.connection.category().to_string();
        let mut items = Vec::new();
        let completed = self.completed();
        let mut entries = tokio::fs::read_dir(&completed)
            .await
            .map_err(|e| io(&completed, e))?;
        while let Some(entry) = entries.next_entry().await.map_err(|e| io(&completed, e))? {
            let path = entry.path();
            let Ok(meta) = entry.metadata().await else {
                continue;
            };
            let name = stem(&path, meta.is_dir());
            if name.is_empty() || name.starts_with('.') || name.ends_with(".kownip-partial") {
                continue;
            }
            items.push(DownloadItem {
                id: name.clone(),
                title: name,
                category: category.clone(),
                status: ItemStatus::Completed,
                total_bytes: meta.is_file().then_some(meta.len()),
                remaining_bytes: Some(0),
                eta: None,
                rate: None,
                output_path: Some(path.display().to_string()),
                message: None,
                seeding: false,
                step: None,
                step_percent: None,
                finished_at: None,
                retryable: false,
            });
        }
        // Files the client has not picked up yet.
        let watch = self.watch();
        if let Ok(mut entries) = tokio::fs::read_dir(&watch).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let path = entry.path();
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !self.extensions().contains(&ext.as_str()) {
                    continue;
                }
                let name = stem(&path, false);
                if items.iter().any(|i| i.id == name) {
                    continue;
                }
                items.push(DownloadItem {
                    id: name.clone(),
                    title: name,
                    category: category.clone(),
                    status: ItemStatus::Queued,
                    total_bytes: None,
                    remaining_bytes: None,
                    eta: None,
                    rate: None,
                    output_path: None,
                    message: None,
                    seeding: false,
                    step: None,
                    step_percent: None,
                    finished_at: None,
                    retryable: false,
                });
            }
        }
        Ok(items)
    }

    async fn remove(&self, id: &str, delete_data: bool) -> Result<(), Error> {
        if id.is_empty() || id.contains(['/', '\\']) || id == "." || id == ".." {
            return Ok(());
        }
        for ext in self.extensions() {
            let _ = tokio::fs::remove_file(self.watch().join(format!("{id}.{ext}"))).await;
        }
        if !delete_data {
            return Ok(());
        }
        let completed = self.completed();
        let mut entries = tokio::fs::read_dir(&completed)
            .await
            .map_err(|e| io(&completed, e))?;
        while let Some(entry) = entries.next_entry().await.map_err(|e| io(&completed, e))? {
            let path = entry.path();
            let Ok(meta) = entry.metadata().await else {
                continue;
            };
            if stem(&path, meta.is_dir()) != id {
                continue;
            }
            let result = if meta.is_dir() {
                tokio::fs::remove_dir_all(&path).await
            } else {
                tokio::fs::remove_file(&path).await
            };
            result.map_err(|e| io(&path, e))?;
        }
        Ok(())
    }
}
