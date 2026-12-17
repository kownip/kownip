//! The built-in downloaders: keeping each one in step with its client's stored
//! settings, and finding the downloader that serves a stream file.
//!
//! Each built-in Usenet client runs a downloader of its own in
//! [`UsenetRuntimes`]; the built-in torrent client is the process's one torrent
//! engine. A stream file names the client that serves it
//! (`stream_sources.client_id`); when that client is gone or off, any enabled
//! on-demand Usenet client serves it (an article is the same on every
//! provider).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use moss_download::engine_usenet::{self, DownloaderConfig, UsenetRuntime, UsenetRuntimes};
use moss_download::{engine_torrent, ClientKind};
use moss_platform::db::Db;
use moss_platform::timestamp::Timestamp;

use crate::clients::model::ClientSettings;
use crate::clients::store::{Store as ClientStore, Stored};

/// Why no downloader can serve a stream file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unserved {
    /// No enabled on-demand Usenet client is set up.
    NoDownloader,
    /// The download clients could not be read, or the downloader did not start.
    Failed(String),
}

impl std::fmt::Display for Unserved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unserved::NoDownloader => f.write_str("no on-demand Usenet downloader is set up"),
            Unserved::Failed(why) => f.write_str(why),
        }
    }
}

/// Brings every built-in downloader in step with the stored clients: an
/// enabled Usenet client's downloader runs on its enabled accounts and takes
/// its stored pause and speed limit, a switched-off one stops (its jobs stay),
/// and the downloader of a client that is gone is removed with its jobs. The
/// torrent engine takes the built-in torrent client's pause and limit. Call it
/// at start and after any client changes. Returns the built-in Usenet clients.
pub async fn sync(
    db: &Db,
    runtimes: &UsenetRuntimes,
) -> Result<Vec<Stored<ClientSettings>>, String> {
    // A sync that read the clients before another must not decide after it.
    let _syncing = runtimes.syncing().await;
    let store = ClientStore::new(db.clone());
    let clients = store
        .list_clients()
        .await
        .map_err(|_| "cannot read the download clients".to_string())?;
    let usenet: Vec<_> = clients
        .iter()
        .filter(|c| c.settings.client_kind() == ClientKind::BuiltinUsenet)
        .cloned()
        .collect();
    let known: HashSet<&str> = usenet.iter().map(|c| c.id.as_str()).collect();
    for id in runtimes.ids().await {
        if !known.contains(id.as_str()) {
            runtimes.remove(&id).await;
        }
    }
    let mut errors = Vec::new();
    for client in &usenet {
        if !client.settings.enabled {
            runtimes.stop(&client.id).await;
            continue;
        }
        if let Err(e) = run(&store, runtimes, client).await {
            errors.push(format!("{}: {e}", client.settings.name));
        }
    }
    let torrent = clients
        .iter()
        .find(|c| c.settings.client_kind() == ClientKind::BuiltinTorrent);
    let (pause, limit) = match torrent {
        Some(torrent) => controls(&store, torrent).await?,
        None => (None, None),
    };
    // The engine starts on first use. It is started here only to hold it to a
    // pause or a limit; one that runs takes the change, and one that does not
    // run has nothing to hold.
    let engine = if (pause.is_some() || limit.is_some()) && engine_torrent::configured() {
        match engine_torrent::engine().await {
            Ok(engine) => Some(engine),
            Err(e) => {
                let name = torrent.map_or("torrent", |t| t.settings.name.as_str());
                errors.push(format!("{name}: {e}"));
                None
            }
        }
    } else {
        engine_torrent::running()
    };
    if let Some(engine) = engine {
        engine.set_speed_limit(limit);
        engine.set_pause(pause).await;
    }
    if errors.is_empty() {
        Ok(usenet)
    } else {
        Err(format!("a downloader cannot start: {}", errors.join("; ")))
    }
}

/// The pause and speed limit client `client` holds its downloads to now. A
/// timed pause that has run out is cleared in the store here.
async fn controls(
    store: &ClientStore,
    client: &Stored<ClientSettings>,
) -> Result<(Option<engine_usenet::Pause>, Option<u64>), String> {
    let now = Timestamp::now();
    let stored = store
        .settle_pause(&client.id, now)
        .await
        .map_err(|_| "cannot read the download clients".to_string())?;
    let s = &stored.settings;
    if !s.pausable() {
        return Ok((None, None));
    }
    Ok((s.pause(now).engine(), s.speed_limit_bytes_per_second))
}

/// Starts or updates the downloader of enabled Usenet client `client`, held to
/// its stored pause and speed limit.
async fn run(
    store: &ClientStore,
    runtimes: &UsenetRuntimes,
    client: &Stored<ClientSettings>,
) -> Result<Arc<UsenetRuntime>, String> {
    let runtime = runtimes
        .ensure(&DownloaderConfig::of(&client.connection()))
        .await
        .map_err(|e| e.to_string())?;
    runtime
        .apply_controls(async { controls(store, client).await })
        .await?;
    Ok(runtime)
}

/// The clients that can serve a stream file: the enabled on-demand Usenet
/// clients with an enabled account, first by priority.
pub async fn on_demand_clients(db: &Db) -> Result<Vec<Stored<ClientSettings>>, String> {
    let mut clients: Vec<_> = ClientStore::new(db.clone())
        .list_clients()
        .await
        .map_err(|_| "cannot read the download clients".to_string())?
        .into_iter()
        .filter(|c| {
            c.settings.enabled
                && c.settings.usenet_on_demand()
                && !c.settings.enabled_accounts().is_empty()
        })
        .collect();
    clients.sort_by(|a, b| (a.settings.priority, &a.id).cmp(&(b.settings.priority, &b.id)));
    Ok(clients)
}

/// Which of `clients` ([`on_demand_clients`]) serves a stream file of client
/// `client_id`: that client when it is one of them, else the first.
pub fn serving<'c>(
    clients: &'c [Stored<ClientSettings>],
    client_id: Option<&str>,
) -> Option<&'c Stored<ClientSettings>> {
    clients
        .iter()
        .find(|c| Some(c.id.as_str()) == client_id)
        .or_else(|| clients.first())
}

/// The downloader that serves a stream file of client `client_id`
/// ([`serving`]), and its client. Starts it when it does not run; a client
/// that the sync switched off since it was read here is read again.
pub async fn for_stream(
    db: &Db,
    runtimes: &UsenetRuntimes,
    client_id: Option<&str>,
) -> Result<(Arc<UsenetRuntime>, Stored<ClientSettings>), Unserved> {
    for _ in 0..3 {
        let clients = on_demand_clients(db).await.map_err(Unserved::Failed)?;
        let client = serving(&clients, client_id)
            .cloned()
            .ok_or(Unserved::NoDownloader)?;
        let started = runtimes
            .start(&DownloaderConfig::of(&client.connection()))
            .await
            .map_err(|e| Unserved::Failed(format!("the Usenet downloader cannot start: {e}")))?;
        if let Some(runtime) = started {
            return Ok((runtime, client));
        }
    }
    Err(Unserved::Failed(
        "the Usenet downloaders are changing; try again".to_string(),
    ))
}

/// Moves what was kept per provider account before each downloader had its
/// own: the saved jobs under `<folder>/.jobs/<host:port:user>/` go to the
/// client of the grab that has the job (`grabs.client_item_id`), else to the
/// first client by priority with an account of that provider; the fast start
/// store of a provider goes to the first on-demand client by priority with an
/// account of it. Stores no client owns are deleted. Moving again finds
/// nothing to move. Call it at start, before any downloader starts.
pub async fn move_legacy_files(db: &Db, runtimes: &UsenetRuntimes) -> Result<(), String> {
    let store = ClientStore::new(db.clone());
    let mut clients: Vec<_> = store
        .list_clients()
        .await
        .map_err(|_| "cannot read the download clients".to_string())?
        .into_iter()
        .filter(|c| c.settings.client_kind() == ClientKind::BuiltinUsenet)
        .collect();
    clients.sort_by(|a, b| (a.settings.priority, &a.id).cmp(&(b.settings.priority, &b.id)));
    let key_of =
        |a: &crate::clients::model::Account| format!("{}:{}:{}", a.host, a.port, a.username);
    // The first client by priority with an account of each provider.
    let mut by_dir: HashMap<String, String> = HashMap::new();
    for c in &clients {
        for a in &c.settings.accounts {
            by_dir
                .entry(engine_usenet::safe(&key_of(a)))
                .or_insert_with(|| c.id.clone());
        }
    }
    let ids: HashSet<String> = clients.iter().map(|c| c.id.clone()).collect();
    let rows = db
        .query("SELECT client_id, client_item_id FROM grabs WHERE client_id IS NOT NULL AND client_item_id IS NOT NULL")
        .fetch_all(db)
        .await
        .map_err(|e| format!("cannot read the grabs: {e}"))?;
    let mut by_job: HashMap<String, String> = HashMap::new();
    for row in rows {
        let (client, job): (String, String) = (
            row.get("client_id").map_err(|e| e.to_string())?,
            row.get("client_item_id").map_err(|e| e.to_string())?,
        );
        if ids.contains(&client) {
            by_job.insert(job, client);
        }
    }
    let folder = runtimes.folder().to_path_buf();
    let current: HashSet<String> = ids.iter().map(|id| engine_usenet::safe(id)).collect();
    let moved = {
        let folder = folder.clone();
        tokio::task::spawn_blocking(move || {
            engine_usenet::move_legacy_jobs(&folder, &current, |dir, job| {
                by_job.get(job).or_else(|| by_dir.get(dir)).cloned()
            })
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("cannot move the saved jobs: {e}"))?
    };
    if moved > 0 {
        tracing::info!(
            jobs = moved,
            "usenet engine: saved jobs moved to their downloaders"
        );
    }

    // Fast start stores: provider key → the first on-demand client with it.
    let mut stores: Vec<(std::path::PathBuf, std::path::PathBuf)> = Vec::new();
    let mut claimed = HashSet::new();
    for c in clients.iter().filter(|c| c.settings.usenet_on_demand()) {
        for a in &c.settings.accounts {
            let from = moss_download::fast_start::legacy_store_dir(&folder, &key_of(a));
            if claimed.insert(from.clone()) {
                stores.push((from, moss_download::fast_start::store_dir(&folder, &c.id)));
            }
        }
    }
    let owned: HashSet<std::path::PathBuf> = clients
        .iter()
        .filter(|c| c.settings.usenet_on_demand())
        .map(|c| moss_download::fast_start::store_dir(&folder, &c.id))
        .collect();
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        for (from, to) in stores {
            if from.is_dir() && !to.exists() {
                if let Some(parent) = to.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::rename(&from, &to)?;
            }
        }
        let Ok(entries) = std::fs::read_dir(folder.join("fast-start")) else {
            return Ok(());
        };
        for entry in entries.flatten() {
            if entry.file_type()?.is_dir() && !owned.contains(&entry.path()) {
                std::fs::remove_dir_all(entry.path())?;
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("cannot move the fast start stores: {e}"))
}

#[cfg(test)]
#[path = "downloaders_tests.rs"]
mod tests;
