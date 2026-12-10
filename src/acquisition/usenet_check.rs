//! A full article check: STAT every segment of a release.
//!
//! The `usenet-check` command uses it on an NZB or on the layout in a
//! stream marker. Moss code can use it on a stored file too: take the
//! engine's client ([`crate::download::engine_usenet::UsenetEngine::client`]), get the
//! ids with [`layout_segments`] from the marker's layout, then call
//! [`check`].
//!
//! A 430 (no such article) is a miss. Any other error is tried again up to
//! [`ATTEMPTS`] times; when it still fails, the segment counts as an error
//! and the verdict is `inconclusive`, not `missing`.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use futures_util::StreamExt as _;
use infinidysk_core::FileMeta;
use infinidysk_nntp::{Client, Workload};

/// Tries per segment for an error that is not a 430.
pub const ATTEMPTS: usize = 3;

/// How many missing ids a report lists.
pub const MISSING_SHOWN: usize = 5;

/// The result of a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Every segment is on the provider.
    Healthy,
    /// One or more segments are gone (430).
    Missing,
    /// No segment is gone, but some could not be checked.
    Inconclusive,
}

/// What a check found.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Report {
    /// Distinct segments in the release.
    pub segments: usize,
    /// Segments with an answer (found or gone).
    pub checked: usize,
    /// Segments gone from the provider.
    pub missing: usize,
    /// The first [`MISSING_SHOWN`] missing message ids.
    pub missing_ids: Vec<String>,
    /// Segments that failed with an error other than a 430.
    pub errors: usize,
    /// The verdict.
    pub verdict: Verdict,
    /// Time the check took.
    pub elapsed_ms: u64,
}

enum Answer {
    Found,
    Gone(String),
    Failed,
    Skipped,
}

/// STATs every id in `ids` with up to `concurrency` requests in flight. The
/// client's pool sets the connection limit. With `stop_at_first_miss`, the
/// check stops when one segment is gone (the rest are not checked).
pub async fn check(
    client: &Client,
    ids: &[String],
    concurrency: usize,
    stop_at_first_miss: bool,
) -> Report {
    let started = Instant::now();
    let stop = AtomicBool::new(false);
    let answers: Vec<Answer> = futures_util::stream::iter(ids)
        .map(|id| {
            let stop = &stop;
            async move {
                if stop.load(Ordering::Relaxed) {
                    return Answer::Skipped;
                }
                for attempt in 0..ATTEMPTS {
                    match client.stat(id, Workload::Queue, None).await {
                        Ok(()) => return Answer::Found,
                        Err(infinidysk_nntp::Error::NotFound) => {
                            if stop_at_first_miss {
                                stop.store(true, Ordering::Relaxed);
                            }
                            return Answer::Gone(id.clone());
                        }
                        Err(_) if attempt + 1 < ATTEMPTS => {
                            tokio::time::sleep(Duration::from_millis(200 * (attempt as u64 + 1)))
                                .await;
                        }
                        Err(_) => {}
                    }
                }
                Answer::Failed
            }
        })
        .buffer_unordered(concurrency.max(1))
        .collect()
        .await;
    let mut report = Report {
        segments: ids.len(),
        checked: 0,
        missing: 0,
        missing_ids: Vec::new(),
        errors: 0,
        verdict: Verdict::Healthy,
        elapsed_ms: 0,
    };
    for answer in answers {
        match answer {
            Answer::Found => report.checked += 1,
            Answer::Gone(id) => {
                report.checked += 1;
                report.missing += 1;
                if report.missing_ids.len() < MISSING_SHOWN {
                    report.missing_ids.push(id);
                }
            }
            Answer::Failed => report.errors += 1,
            Answer::Skipped => {}
        }
    }
    report.verdict = if report.missing > 0 {
        Verdict::Missing
    } else if report.checked < report.segments {
        Verdict::Inconclusive
    } else {
        Verdict::Healthy
    };
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    report
}

/// The distinct segment ids of the playable files in an NZB (video, audio,
/// books, archives and their volumes; not PAR2, NFO or other sidecars), in
/// NZB order. This is the set a `full` import checks.
pub fn nzb_segments(nzb: &[u8]) -> Result<Vec<String>, String> {
    let xml = infinidysk_queue::nzb::decompress(nzb).map_err(|e| e.to_string())?;
    let parsed = infinidysk_queue::nzb::parse(&xml).map_err(|e| e.to_string())?;
    let mut seen = HashSet::new();
    Ok(parsed
        .files
        .iter()
        .filter(|f| infinidysk_core::media::is_checkable(f.name()))
        .flat_map(|f| f.segments.iter().map(|s| s.id.clone()))
        .filter(|id| seen.insert(id.clone()))
        .collect())
}

/// The distinct segment ids of a stored layout (the base64 blob in a
/// stream marker), in file order.
pub fn layout_segments(blob: &str) -> Result<Vec<String>, String> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(blob.trim())
        .map_err(|e| e.to_string())?;
    let meta = infinidysk_core::blob::decode_meta(&raw).map_err(|e| e.to_string())?;
    let items: Vec<&infinidysk_core::Segment> = match &meta {
        FileMeta::Nzb(f) => f.segments.items.iter().collect(),
        FileMeta::Multipart(m) => m.parts.iter().flat_map(|p| &p.segments.items).collect(),
    };
    let mut seen = HashSet::new();
    Ok(items
        .into_iter()
        .map(|s| s.id.clone())
        .filter(|id| seen.insert(id.clone()))
        .collect())
}

/// What the `usenet-check` command checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// An NZB file.
    Nzb(std::path::PathBuf),
    /// A catalog file id; its stream marker gives the layout.
    File(String),
}

/// The `usenet-check` command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// What to check.
    pub input: Input,
    /// The moss database (SQLite path) with the Usenet client.
    pub db: String,
    /// Connections to open (at most the client's own setting).
    pub connections: usize,
    /// Count every miss instead of stopping at the first.
    pub all: bool,
}

/// The default `--connections`.
pub const DEFAULT_CONNECTIONS: usize = 20;

/// The usage line.
pub const USAGE: &str =
    "usage: usenet-check (<nzb path> | --file <catalog file id>) --db <moss.db> [--connections N] [--all]";

impl Command {
    /// Parses the arguments (without the program name).
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
        let mut args = args.into_iter();
        let (mut nzb, mut file, mut db, mut all) = (None, None, None, false);
        let mut connections = DEFAULT_CONNECTIONS;
        while let Some(arg) = args.next() {
            let (name, inline) = match arg.split_once('=') {
                Some((n, v)) if arg.starts_with("--") => (n.to_string(), Some(v.to_string())),
                _ => (arg.clone(), None),
            };
            let mut value = |flag: &str| {
                inline
                    .clone()
                    .or_else(|| args.next())
                    .ok_or_else(|| format!("{flag} needs a value; {USAGE}"))
            };
            match name.as_str() {
                "--file" => file = Some(value("--file")?),
                "--db" => db = Some(value("--db")?),
                "--connections" => {
                    let v = value("--connections")?;
                    connections = v.parse().ok().filter(|n| *n > 0).ok_or_else(|| {
                        format!("--connections must be a number above 0, not {v:?}")
                    })?;
                }
                "--all" => all = true,
                "-h" | "--help" => return Err(USAGE.into()),
                s if s.starts_with('-') => return Err(format!("unknown flag {s:?}; {USAGE}")),
                _ if nzb.is_none() => nzb = Some(std::path::PathBuf::from(arg)),
                _ => return Err(format!("unexpected argument {arg:?}; {USAGE}")),
            }
        }
        let input = match (nzb, file) {
            (Some(p), None) => Input::Nzb(p),
            (None, Some(id)) => Input::File(id),
            _ => return Err(format!("give an NZB path or --file, not both; {USAGE}")),
        };
        let db = db.ok_or_else(|| format!("--db is required; {USAGE}"))?;
        Ok(Command {
            input,
            db,
            connections,
            all,
        })
    }
}

/// Runs the command on an open database. Errors never hold the provider's
/// host, user name or password.
pub async fn run(cmd: &Command, db: &moss_platform::db::Db) -> Result<Report, String> {
    use crate::download::engine_usenet::{client_for, Server};
    use moss_vodengine::storage::stream::Marker;

    let (ids, marker_server) = match &cmd.input {
        Input::Nzb(path) => {
            let bytes = std::fs::read(path).map_err(|e| format!("cannot read the NZB: {e}"))?;
            (nzb_segments(&bytes)?, None)
        }
        Input::File(id) => {
            let row = db
                .query(
                    "SELECT l.root_path, v.rel_path FROM video_files v \
                     JOIN libraries l ON l.id = v.library_id WHERE v.id = ?",
                )
                .bind(id.as_str())
                .fetch_optional(db)
                .await
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("no catalog file {id}"))?;
            let root: String = row.get("root_path").map_err(|e| e.to_string())?;
            let rel: String = row.get("rel_path").map_err(|e| e.to_string())?;
            let text = std::fs::read_to_string(std::path::Path::new(&root).join(&rel))
                .map_err(|e| format!("cannot read the marker of file {id}: {e}"))?;
            match serde_json::from_str::<Marker>(&text) {
                Ok(Marker::Usenet { layout, server, .. }) => {
                    (layout_segments(&layout)?, Some(server))
                }
                Ok(_) => return Err(format!("file {id} is not a Usenet stream")),
                Err(_) => return Err(format!("file {id} has no stream marker")),
            }
        }
    };
    let clients = crate::acquisition::clients::store::Store::new(db.clone())
        .list_clients()
        .await
        .map_err(|e| e.to_string())?;
    let servers: Vec<Server> = clients
        .iter()
        .filter(|c| c.settings.client_kind() == crate::download::ClientKind::BuiltinUsenet)
        .filter(|c| c.settings.enabled)
        .map(|c| Server::of(&c.settings.connection(&c.secret)))
        .collect();
    let mut server = marker_server
        .and_then(|key| servers.iter().find(|s| s.key() == key).cloned())
        .or_else(|| servers.first().cloned())
        .ok_or("no enabled usenet download client in the database")?;
    server.connections = server.connections.min(cmd.connections).max(1);
    let client = client_for(&server).map_err(|_| "cannot set up the provider".to_string())?;
    Ok(check(&client, &ids, server.connections * 4, !cmd.all).await)
}
