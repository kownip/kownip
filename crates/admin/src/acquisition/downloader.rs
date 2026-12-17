//! `GET /api/v1/admin/downloader`: what the built-in download engines are doing now,
//! for the Downloader page. One Usenet downloader with several servers (its built-in
//! Usenet clients), and the torrent engine. Each is `null` while no enabled built-in
//! client of its protocol exists. The page polls it about every two seconds.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::SystemTime;

use axum::extract::State;
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;

use super::Handler;
use moss_acquisition::clients::model::ClientSettings;
use moss_acquisition::clients::store::Stored;
use moss_download::engine_torrent::{self, TorrentState};
use moss_download::engine_usenet::{
    provider_key, JobState, Level, ServerState, UsenetSnapshot, DEFAULT_CONNECTIONS,
};
use moss_download::ClientKind;
use moss_platform::api::{self, Failure};
use moss_platform::timestamp::Timestamp;

/// The answer.
#[derive(Serialize)]
struct DownloaderBody {
    usenet: Option<UsenetBody>,
    torrent: Option<TorrentBody>,
}

#[derive(Serialize)]
pub(super) struct UsenetBody {
    paused: bool,
    resume_at: Option<Timestamp>,
    speed_limit_bytes_per_second: Option<u64>,
    rate_bytes_per_second: u64,
    rate_history: Vec<u64>,
    remaining_bytes: u64,
    eta_seconds: Option<u64>,
    working_folder: String,
    free_bytes: Option<u64>,
    activity: ActivityBody,
    cache: CacheBody,
    servers: Vec<ServerBody>,
    jobs: Vec<JobBody>,
    warnings: Vec<WarningBody>,
}

#[derive(Serialize)]
struct ActivityBody {
    streams: usize,
    downloads: usize,
}

#[derive(Serialize)]
struct CacheBody {
    used_bytes: u64,
    capacity_bytes: u64,
    hits: u64,
    misses: u64,
}

#[derive(Serialize)]
struct ServerBody {
    key: String,
    client_ids: Vec<String>,
    name: String,
    host: String,
    port: u16,
    tls: bool,
    username: String,
    priority: u32,
    backup: bool,
    state: &'static str,
    connections: ConnectionsBody,
    rate_bytes_per_second: u64,
    articles: ArticlesBody,
    bytes: u64,
    error: Option<String>,
    error_at: Option<Timestamp>,
}

#[derive(Serialize)]
struct ConnectionsBody {
    open: usize,
    busy: usize,
    connecting: usize,
    limit: usize,
}

#[derive(Serialize)]
struct ArticlesBody {
    ok: u64,
    missing: u64,
    failed: u64,
}

#[derive(Serialize)]
struct JobBody {
    id: String,
    client_id: Option<String>,
    grab_id: Option<String>,
    name: String,
    category: String,
    state: &'static str,
    step: Option<String>,
    step_percent: Option<u32>,
    total_bytes: Option<u64>,
    remaining_bytes: Option<u64>,
    rate_bytes_per_second: Option<u64>,
    eta_seconds: Option<u64>,
    articles: JobArticlesBody,
    message: Option<String>,
    added_at: Timestamp,
    finished_at: Option<Timestamp>,
}

#[derive(Serialize)]
struct JobArticlesBody {
    done: u64,
    missing: u64,
}

#[derive(Serialize)]
struct WarningBody {
    at: Timestamp,
    level: &'static str,
    server: Option<String>,
    job: Option<String>,
    text: String,
    repeats: u32,
}

#[derive(Serialize)]
struct TorrentBody {
    rate_bytes_per_second: u64,
    upload_bytes_per_second: u64,
    torrents: Vec<TorrentJobBody>,
}

#[derive(Serialize)]
struct TorrentJobBody {
    id: String,
    client_id: Option<String>,
    grab_id: Option<String>,
    name: String,
    state: &'static str,
    progress_percent: u32,
    total_bytes: Option<u64>,
    done_bytes: Option<u64>,
    rate_bytes_per_second: u64,
    upload_bytes_per_second: u64,
    peers: u32,
    ratio: Option<f64>,
    eta_seconds: Option<u64>,
    message: Option<String>,
}

fn timestamp(at: SystemTime) -> Timestamp {
    match at.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => Timestamp(i64::try_from(d.as_millis()).unwrap_or(i64::MAX)),
        Err(e) => Timestamp(-i64::try_from(e.duration().as_millis()).unwrap_or(i64::MAX)),
    }
}

/// The grab that follows a job, and the client it went to.
pub(super) struct Followed {
    pub(super) grab_id: String,
    pub(super) client_id: Option<String>,
}

/// The enabled and the disabled built-in clients of one provider, in priority order.
pub(super) struct Account<'a> {
    clients: Vec<&'a Stored<ClientSettings>>,
}

impl Account<'_> {
    fn first(&self) -> &Stored<ClientSettings> {
        self.clients[0]
    }

    fn disabled(&self) -> bool {
        self.clients.iter().all(|c| !c.settings.enabled)
    }
}

/// The built-in Usenet clients grouped by provider key, each group in priority order
/// (then name), and the groups in the order of their first client.
pub(super) fn accounts(clients: &[Stored<ClientSettings>]) -> Vec<(String, Account<'_>)> {
    let mut usenet: Vec<&Stored<ClientSettings>> = clients
        .iter()
        .filter(|c| c.settings.client_kind() == ClientKind::BuiltinUsenet)
        .collect();
    usenet.sort_by(|a, b| {
        (a.settings.priority, &a.settings.name).cmp(&(b.settings.priority, &b.settings.name))
    });
    let mut groups: Vec<(String, Account<'_>)> = Vec::new();
    for client in usenet {
        let s = &client.settings;
        let key = provider_key(&s.host, s.port, &s.username);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, account)) => account.clients.push(client),
            None => groups.push((
                key,
                Account {
                    clients: vec![client],
                },
            )),
        }
    }
    groups
}

pub(super) fn usenet_body(
    snapshot: UsenetSnapshot,
    accounts: &[(String, Account<'_>)],
    grabs: &HashMap<String, Followed>,
) -> UsenetBody {
    let account_of = |key: &str| accounts.iter().find(|(k, _)| k == key).map(|(_, a)| a);
    let mut servers: Vec<ServerBody> = Vec::new();
    for server in &snapshot.servers {
        let account = account_of(&server.key);
        let disabled = account.is_some_and(Account::disabled);
        servers.push(ServerBody {
            key: server.key.clone(),
            client_ids: account
                .map(|a| a.clients.iter().map(|c| c.id.clone()).collect())
                .unwrap_or_default(),
            name: account.map_or_else(|| server.host.clone(), |a| a.first().settings.name.clone()),
            host: server.host.clone(),
            port: server.port,
            tls: server.tls,
            username: server.username.clone(),
            priority: account.map_or(server.priority + 1, |a| {
                u32::from(a.first().settings.priority)
            }),
            backup: server.backup,
            state: if disabled {
                "disabled"
            } else {
                match server.state {
                    ServerState::Connected => "connected",
                    ServerState::Connecting => "connecting",
                    ServerState::Idle => "idle",
                    ServerState::Error => "error",
                }
            },
            connections: ConnectionsBody {
                open: server.connections.open,
                busy: server.connections.busy,
                connecting: server.connections.connecting,
                limit: server.connections.limit,
            },
            rate_bytes_per_second: server.rate_bytes_per_second,
            articles: ArticlesBody {
                ok: server.articles.ok,
                missing: server.articles.missing,
                failed: server.articles.failed,
            },
            bytes: server.bytes,
            error: server.error.clone(),
            error_at: server.error_at.map(timestamp),
        });
    }
    // A provider whose clients are all disabled is not in the engine; it is still a server
    // of the page, switched off.
    for (key, account) in accounts {
        if snapshot.servers.iter().any(|s| s.key == *key) {
            continue;
        }
        let first = account.first();
        let s = &first.settings;
        servers.push(ServerBody {
            key: key.clone(),
            client_ids: account.clients.iter().map(|c| c.id.clone()).collect(),
            name: s.name.clone(),
            host: s.host.clone(),
            port: s.port,
            tls: s.use_tls,
            username: s.username.clone(),
            priority: u32::from(s.priority),
            backup: false,
            state: if account.disabled() {
                "disabled"
            } else {
                "idle"
            },
            connections: ConnectionsBody {
                open: 0,
                busy: 0,
                connecting: 0,
                limit: s.connections.map_or(DEFAULT_CONNECTIONS, |c| c as usize),
            },
            rate_bytes_per_second: 0,
            articles: ArticlesBody {
                ok: 0,
                missing: 0,
                failed: 0,
            },
            bytes: 0,
            error: None,
            error_at: None,
        });
    }

    let jobs = snapshot
        .jobs
        .into_iter()
        .map(|job| {
            let followed = grabs.get(&job.id);
            JobBody {
                client_id: followed.and_then(|f| f.client_id.clone()),
                grab_id: followed.map(|f| f.grab_id.clone()),
                id: job.id,
                name: job.name,
                category: job.category,
                state: match job.state {
                    JobState::Waiting => "waiting",
                    JobState::Checking => "checking",
                    JobState::Downloading => "downloading",
                    JobState::Completed => "completed",
                    JobState::Failed => "failed",
                },
                step: job.step,
                step_percent: job.step_percent,
                total_bytes: job.total_bytes,
                remaining_bytes: job.remaining_bytes,
                rate_bytes_per_second: job.rate_bytes_per_second,
                eta_seconds: job.eta_seconds,
                articles: JobArticlesBody {
                    done: job.articles_done,
                    missing: job.articles_missing,
                },
                message: job.message,
                added_at: timestamp(job.added_at),
                finished_at: job.finished_at.map(timestamp),
            }
        })
        .collect();

    // A warning names its server by the name the page shows.
    let name_of = |key: &str| {
        servers
            .iter()
            .find(|s| s.key == key)
            .map_or_else(|| key.to_string(), |s| s.name.clone())
    };
    let warnings = snapshot
        .warnings
        .into_iter()
        .map(|w| WarningBody {
            at: timestamp(w.at),
            level: match w.level {
                Level::Warning => "warning",
                Level::Error => "error",
            },
            server: w.server.as_deref().map(name_of),
            job: w.job,
            text: w.text,
            repeats: w.repeats,
        })
        .collect();

    UsenetBody {
        paused: snapshot.paused,
        resume_at: snapshot.resume_at.map(timestamp),
        speed_limit_bytes_per_second: snapshot.speed_limit_bytes_per_second,
        rate_bytes_per_second: snapshot.rate_bytes_per_second,
        rate_history: snapshot.rate_history,
        remaining_bytes: snapshot.remaining_bytes,
        eta_seconds: snapshot.eta_seconds,
        working_folder: snapshot.working_folder.display().to_string(),
        free_bytes: snapshot.free_bytes,
        activity: ActivityBody {
            streams: snapshot.streams,
            downloads: snapshot.downloads,
        },
        cache: CacheBody {
            used_bytes: snapshot.cache.used_bytes,
            capacity_bytes: snapshot.cache.capacity_bytes,
            hits: snapshot.cache.hits,
            misses: snapshot.cache.misses,
        },
        servers,
        jobs,
        warnings,
    }
}

fn torrent_body(
    snapshot: engine_torrent::TorrentSnapshot,
    grabs: &HashMap<String, Followed>,
) -> TorrentBody {
    TorrentBody {
        rate_bytes_per_second: snapshot.rate_bytes_per_second,
        upload_bytes_per_second: snapshot.upload_bytes_per_second,
        torrents: snapshot
            .torrents
            .into_iter()
            .map(|t| {
                let followed = grabs.get(&t.id.to_ascii_lowercase());
                TorrentJobBody {
                    client_id: followed.and_then(|f| f.client_id.clone()),
                    grab_id: followed.map(|f| f.grab_id.clone()),
                    id: t.id,
                    name: t.name,
                    state: match t.state {
                        TorrentState::Checking => "checking",
                        TorrentState::Downloading => "downloading",
                        TorrentState::Seeding => "seeding",
                        TorrentState::Paused => "paused",
                        TorrentState::Completed => "completed",
                        TorrentState::Failed => "failed",
                    },
                    progress_percent: t.progress_percent,
                    total_bytes: t.total_bytes,
                    done_bytes: t.done_bytes,
                    rate_bytes_per_second: t.rate_bytes_per_second,
                    upload_bytes_per_second: t.upload_bytes_per_second,
                    peers: t.peers,
                    ratio: t.ratio,
                    eta_seconds: t.eta_seconds,
                    message: t.message,
                }
            })
            .collect(),
    }
}

pub(super) async fn get_downloader(State(h): State<Arc<Handler>>) -> Result<Response, Failure> {
    let clients = h.store.list_clients().await.map_err(Failure::internal)?;
    let accounts = accounts(&clients);
    let usenet_on = accounts.iter().any(|(_, a)| !a.disabled());
    let torrent_on = clients
        .iter()
        .any(|c| c.settings.enabled && c.settings.client_kind() == ClientKind::BuiltinTorrent);

    let mut grabs: HashMap<String, Followed> = HashMap::new();
    if usenet_on || torrent_on {
        for grab in h.grab_store.active().await.map_err(Failure::internal)? {
            grabs.insert(
                grab.client_item_id.to_ascii_lowercase(),
                Followed {
                    grab_id: grab.id,
                    client_id: grab.client_id,
                },
            );
        }
    }
    // Usenet job ids are random UUIDs and torrent ids are hashes: one map serves both.
    let usenet = match (&h.usenet, usenet_on) {
        (Some(runtime), true) => Some(usenet_body(runtime.snapshot().await, &accounts, &grabs)),
        _ => None,
    };
    let torrent = torrent_on.then(|| {
        let snapshot = engine_torrent::running().map_or(
            engine_torrent::TorrentSnapshot {
                rate_bytes_per_second: 0,
                upload_bytes_per_second: 0,
                torrents: Vec::new(),
            },
            |engine| engine.snapshot(),
        );
        torrent_body(snapshot, &grabs)
    });
    Ok(api::write_json(
        StatusCode::OK,
        &DownloaderBody { usenet, torrent },
    ))
}
