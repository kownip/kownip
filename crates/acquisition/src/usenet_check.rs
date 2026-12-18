//! A full article check: STAT every segment of a release.
//!
//! The `usenet-check` command uses it on an NZB or on an on-demand file's
//! post list. Moss code can use it on a stored file too: take the runtime's
//! client ([`moss_download::engine_usenet::UsenetRuntime::client`]), get the
//! ids from the file's [`StoredLayout::segments`], then call [`check`].
//!
//! A 430 (no such article) is a miss. Any other error is tried again up to
//! [`ATTEMPTS`] times; when it still fails, the segment counts as an error
//! and the verdict is `inconclusive`, not `missing`.

use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt as _;
use moss_download::engine_usenet::{
    self, client_for_servers, ArticleError, DownloaderConfig, LayoutStore, Server, StoredLayout,
    UsenetClient, UsenetRuntime, UsenetRuntimes, Workload,
};
use moss_vodengine::storage::stream::OnDemand;
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};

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
    client: &UsenetClient,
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
                    match client.stat(id, Workload::Queue).await {
                        Ok(()) => return Answer::Found,
                        Err(ArticleError::NotFound) => {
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
    engine_usenet::nzb_segments(nzb)
}

/// What the `usenet-check` command checks or benchmarks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// An NZB file.
    Nzb(PathBuf),
    /// A catalog file id; its kept post list is read.
    File(String),
    /// A post list blob file on disk (`usenet/layouts/../<file id>.layout`).
    Layout(PathBuf),
}

/// Playback benchmark options (`--bench`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchOptions {
    /// Number of cold-cache seeks to measure (`0` skips seeks).
    pub seeks: usize,
    /// Optional byte cap per sequential reader (`None` reads the full file).
    pub bytes: Option<u64>,
    /// Number of concurrent sequential playback readers.
    pub readers: usize,
    /// Optional override for `ReaderOpts::initial_ahead`.
    pub initial_ahead: Option<usize>,
    /// Optional override for `ReaderOpts::max_ahead`.
    pub max_ahead: Option<usize>,
}

/// The `usenet-check` command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// What to check or benchmark.
    pub input: Input,
    /// The moss database (SQLite path) with the Usenet client.
    pub db: String,
    /// Connections to open (at most the client's own setting in STAT mode).
    pub connections: usize,
    /// Explicit `--connections` override when passed on the CLI.
    pub connections_override: Option<usize>,
    /// Count every miss instead of stopping at the first (STAT mode).
    pub all: bool,
    /// Present when `--bench` is enabled.
    pub bench: Option<BenchOptions>,
}

/// The default `--connections` in STAT mode.
pub const DEFAULT_CONNECTIONS: usize = 20;

/// The default `--seeks` in benchmark mode.
pub const DEFAULT_SEEKS: usize = 10;

/// The default `--readers` in benchmark mode.
pub const DEFAULT_READERS: usize = 1;

/// Bytes read from each seek offset (`4 MiB`).
const SEEK_PROBE_BYTES: u64 = 4 * 1024 * 1024;

/// Read buffer size for sequential and seek benchmark reads (`1 MiB`).
const BENCH_READ_BUF: usize = 1024 * 1024;

/// The usage line.
pub const USAGE: &str = "\
usage: usenet-check (<nzb path> | --file <catalog file id>) --db <moss.db> [--connections N] [--all]\n       \
usenet-check --bench (--file <catalog file id> | --layout <path>) --db <moss.db> [--connections N] [--seeks N] [--bytes N] [--readers N] [--initial-ahead N] [--max-ahead N]";

fn parse_positive_usize(flag: &str, v: &str) -> Result<usize, String> {
    v.parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| format!("{flag} must be a number above 0, not {v:?}"))
}

fn parse_positive_u64(flag: &str, v: &str) -> Result<u64, String> {
    v.parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| format!("{flag} must be a number above 0, not {v:?}"))
}

impl Command {
    /// Parses the arguments (without the program name).
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
        let mut args = args.into_iter();
        let (mut nzb, mut file, mut layout, mut db, mut all, mut bench) =
            (None, None, None, None, false, false);
        let mut connections = DEFAULT_CONNECTIONS;
        let mut connections_override = None;
        let mut seeks = None;
        let mut bytes = None;
        let mut readers = None;
        let mut initial_ahead = None;
        let mut max_ahead = None;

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
                "--bench" => bench = true,
                "--file" => file = Some(value("--file")?),
                "--layout" => layout = Some(PathBuf::from(value("--layout")?)),
                "--db" => db = Some(value("--db")?),
                "--connections" => {
                    let v = value("--connections")?;
                    let parsed = parse_positive_usize("--connections", &v)?;
                    connections = parsed;
                    connections_override = Some(parsed);
                }
                "--seeks" => {
                    let v = value("--seeks")?;
                    let parsed: usize = v.parse().map_err(|_| {
                        format!("--seeks must be a non-negative integer, not {v:?}")
                    })?;
                    seeks = Some(parsed);
                }
                "--bytes" => {
                    let v = value("--bytes")?;
                    bytes = Some(parse_positive_u64("--bytes", &v)?);
                }
                "--readers" => {
                    let v = value("--readers")?;
                    readers = Some(parse_positive_usize("--readers", &v)?);
                }
                "--initial-ahead" => {
                    let v = value("--initial-ahead")?;
                    initial_ahead = Some(parse_positive_usize("--initial-ahead", &v)?);
                }
                "--max-ahead" => {
                    let v = value("--max-ahead")?;
                    max_ahead = Some(parse_positive_usize("--max-ahead", &v)?);
                }
                "--all" => all = true,
                "-h" | "--help" => return Err(USAGE.into()),
                s if s.starts_with('-') => return Err(format!("unknown flag {s:?}; {USAGE}")),
                _ if nzb.is_none() => nzb = Some(PathBuf::from(arg)),
                _ => return Err(format!("unexpected argument {arg:?}; {USAGE}")),
            }
        }

        let (input, bench_opts) = if bench {
            if all {
                return Err(format!("--all cannot be used with --bench; {USAGE}"));
            }
            if nzb.is_some() {
                return Err(format!(
                    "--bench takes --file or --layout, not an NZB path; {USAGE}"
                ));
            }
            if let (Some(init), Some(max)) = (initial_ahead, max_ahead) {
                if init > max {
                    return Err("--initial-ahead cannot exceed --max-ahead".into());
                }
            }
            let input = match (file, layout) {
                (Some(id), None) => Input::File(id),
                (None, Some(path)) => Input::Layout(path),
                (Some(_), Some(_)) => {
                    return Err(format!("give --file or --layout, not both; {USAGE}"));
                }
                (None, None) => {
                    return Err(format!("--bench requires --file or --layout; {USAGE}"))
                }
            };
            (
                input,
                Some(BenchOptions {
                    seeks: seeks.unwrap_or(DEFAULT_SEEKS),
                    bytes,
                    readers: readers.unwrap_or(DEFAULT_READERS),
                    initial_ahead,
                    max_ahead,
                }),
            )
        } else {
            if layout.is_some()
                || seeks.is_some()
                || bytes.is_some()
                || readers.is_some()
                || initial_ahead.is_some()
                || max_ahead.is_some()
            {
                return Err(format!(
                    "benchmark flags (--layout, --seeks, --bytes, --readers, --initial-ahead, --max-ahead) require --bench; {USAGE}"
                ));
            }
            let input = match (nzb, file) {
                (Some(p), None) => Input::Nzb(p),
                (None, Some(id)) => Input::File(id),
                _ => return Err(format!("give an NZB path or --file, not both; {USAGE}")),
            };
            (input, None)
        };

        let db = db.ok_or_else(|| format!("--db is required; {USAGE}"))?;
        Ok(Command {
            input,
            db,
            connections,
            connections_override,
            all,
            bench: bench_opts,
        })
    }
}

/// Output of [`execute`] (`usenet-check` CLI).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(untagged)]
pub enum CommandReport {
    Check(Report),
    Bench(BenchReport),
}

/// Playback benchmark report (`--bench`). Never holds provider host, user name, or password.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct BenchReport {
    /// Target label (`file:<id>` or `marker:<filename>`).
    pub target: String,
    /// File name stored in the stream marker.
    pub file_name: String,
    /// Full plaintext byte length of the stream.
    pub file_size: u64,
    /// Effective NNTP connection limit across enabled providers.
    pub connections: usize,
    /// Active initial read-ahead window (segments).
    pub initial_ahead: usize,
    /// Active maximum read-ahead window (segments).
    pub max_ahead: usize,
    /// Straight sequential read metrics.
    pub sequential: SequentialStats,
    /// Cold-cache seek latency metrics.
    pub seek: SeekSummary,
}

/// Sequential playback throughput metrics.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SequentialStats {
    /// Concurrent sequential playback readers.
    pub readers: usize,
    /// Bytes read by each reader.
    pub bytes_per_reader: u64,
    /// Combined bytes read across all readers (`readers * bytes_per_reader`).
    pub total_bytes: u64,
    /// Total wall time for all readers to finish, in milliseconds.
    pub elapsed_ms: f64,
    /// Aggregate throughput in decimal MB/s (`total_bytes / elapsed_secs / 1_000_000`).
    pub mb_per_s: f64,
    /// Time from start until reader 0 received its first byte, in milliseconds.
    pub first_byte_ms: f64,
    /// Per-reader throughput in decimal MB/s.
    pub per_reader_mb_per_s: Vec<f64>,
}

/// Summary and per-sample cold-cache seek latency metrics.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SeekSummary {
    /// Number of seeks measured.
    pub seeks_count: usize,
    /// Median seek time to first byte, in milliseconds.
    pub median_first_byte_ms: f64,
    /// Maximum seek time to first byte, in milliseconds.
    pub max_first_byte_ms: f64,
    /// Median seek time to read `min(4 MiB, remaining)` bytes, in milliseconds.
    pub median_first_4mb_ms: f64,
    /// Maximum seek time to read `min(4 MiB, remaining)` bytes, in milliseconds.
    pub max_first_4mb_ms: f64,
    /// Individual seek measurements.
    pub seeks: Vec<SeekSample>,
}

/// One seek latency measurement.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SeekSample {
    /// Byte offset sought to.
    pub offset: u64,
    /// Time from seek to receiving the first byte, in milliseconds.
    pub first_byte_ms: f64,
    /// Time from seek to reading `min(4 MiB, remaining)` bytes, in milliseconds.
    pub first_4mb_ms: f64,
}

/// The post list and name of on-demand Usenet file `id`, read from its blob in
/// the data folder of `db_path` (`<data>/usenet/layouts`).
async fn read_file_layout(
    db: &moss_platform::db::Db,
    db_path: &str,
    id: &str,
) -> Result<(StoredLayout, String), String> {
    let stream = moss_vodengine::storage::stream_sources::get(db, id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("file {id} is not an on-demand file"))?;
    let OnDemand::Usenet {
        file_id,
        layout_key,
        name,
        ..
    } = stream
    else {
        return Err(format!("file {id} is not a Usenet stream"));
    };
    let data = Path::new(db_path)
        .parent()
        .ok_or_else(|| "the database has no folder".to_string())?;
    let store = LayoutStore::new(data.join("usenet").join("layouts"));
    let path = store.path(&file_id).map_err(|e| e.to_string())?;
    let (header, layout) = StoredLayout::read_blob(&path)?;
    if header.layout_key != layout_key {
        return Err(format!(
            "the post list of file {id} is not the one its row names"
        ));
    }
    Ok((layout, name))
}

async fn load_servers(
    db: &moss_platform::db::Db,
    limit: Option<usize>,
    cap_with_db: bool,
) -> Result<Vec<Server>, String> {
    let store = crate::clients::store::Store::new(db.clone());
    let mut clients: Vec<_> = store
        .list_clients()
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|c| c.settings.client_kind() == moss_download::ClientKind::BuiltinUsenet)
        .filter(|c| c.settings.enabled && !c.settings.enabled_accounts().is_empty())
        .collect();
    // The downloader that serves stream files first, as playback reads.
    clients.sort_by(|a, b| {
        (!a.settings.on_demand(), a.settings.priority, &a.id).cmp(&(
            !b.settings.on_demand(),
            b.settings.priority,
            &b.id,
        ))
    });
    let Some(client) = clients.first() else {
        return Err("no enabled usenet download client in the database".into());
    };
    let mut servers = client.settings.servers(&client.secret);
    for s in &mut servers {
        s.connections = match (limit, cap_with_db) {
            (Some(n), true) => s.connections.min(n).max(1),
            (Some(n), false) => n.max(1),
            (None, _) => s.connections.max(1),
        };
    }
    Ok(servers)
}

/// Runs either the STAT check or `--bench` playback benchmark on an open database.
pub async fn execute(cmd: &Command, db: &moss_platform::db::Db) -> Result<CommandReport, String> {
    if cmd.bench.is_some() {
        run_bench(cmd, db).await.map(CommandReport::Bench)
    } else {
        run(cmd, db).await.map(CommandReport::Check)
    }
}

/// Runs the STAT check command on an open database. Errors never hold the
/// provider's host, user name or password.
pub async fn run(cmd: &Command, db: &moss_platform::db::Db) -> Result<Report, String> {
    if cmd.bench.is_some() {
        return Err("use run_bench for --bench commands".into());
    }
    let ids = match &cmd.input {
        Input::Nzb(path) => {
            let bytes = std::fs::read(path).map_err(|e| format!("cannot read the NZB: {e}"))?;
            nzb_segments(&bytes)?
        }
        Input::File(id) => read_file_layout(db, &cmd.db, id).await?.0.segments(),
        Input::Layout(_) => return Err("--layout requires --bench".into()),
    };
    let servers = load_servers(db, Some(cmd.connections), true).await?;
    let concurrency = servers.iter().map(|s| s.connections).sum::<usize>() * 4;
    let client =
        client_for_servers(&servers).map_err(|_| "cannot set up the provider".to_string())?;
    Ok(check(&client, &ids, concurrency, !cmd.all).await)
}

struct TempBenchDir(PathBuf);

impl TempBenchDir {
    fn create() -> Result<Self, String> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "moss-usenet-bench-{}-{nanos}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path)
            .map_err(|e| format!("cannot create temporary benchmark folder: {e}"))?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempBenchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn read_exact_bench(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    limit: u64,
    started: Instant,
) -> Result<(f64, Duration), String> {
    let mut buf = vec![0u8; BENCH_READ_BUF];
    let mut read_bytes = 0u64;
    let mut first_byte_ms = None;
    while read_bytes < limit {
        let want = ((limit - read_bytes) as usize).min(buf.len());
        let n = reader
            .read(&mut buf[..want])
            .await
            .map_err(|e| format!("playback read failed ({:?})", e.kind()))?;
        if n == 0 {
            return Err("unexpected end of stream during benchmark".into());
        }
        if first_byte_ms.is_none() {
            first_byte_ms = Some(started.elapsed().as_secs_f64() * 1000.0);
        }
        read_bytes += n as u64;
    }
    let elapsed = started.elapsed();
    Ok((
        first_byte_ms.unwrap_or(elapsed.as_secs_f64() * 1000.0),
        elapsed,
    ))
}

fn median(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    }
}

/// Runs the playback benchmark (`--bench`) on an open database using a fresh
/// temporary [`UsenetRuntime`]. Errors never hold the provider's host, user
/// name, or password.
pub async fn run_bench(cmd: &Command, db: &moss_platform::db::Db) -> Result<BenchReport, String> {
    let bench = cmd
        .bench
        .as_ref()
        .ok_or_else(|| "run_bench requires --bench".to_string())?;
    let (target, (layout, file_name)) = match &cmd.input {
        Input::File(id) => (
            format!("file:{id}"),
            read_file_layout(db, &cmd.db, id).await?,
        ),
        Input::Layout(path) => {
            let label = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("layout");
            let (header, layout) = StoredLayout::read_blob(path)?;
            (format!("layout:{label}"), (layout, header.name))
        }
        Input::Nzb(_) => return Err("--bench requires --file or --layout".into()),
    };
    let file_size = layout.size();
    if file_size == 0 {
        return Err("cannot benchmark an empty file".into());
    }

    let servers = load_servers(db, cmd.connections_override, false).await?;
    let connections: usize = servers.iter().map(|s| s.connections).sum();
    let (default_initial, default_max) = UsenetRuntime::playback_window_defaults();
    let max_ahead = bench.max_ahead.unwrap_or(default_max).max(1);
    let initial_ahead = bench
        .initial_ahead
        .unwrap_or(default_initial)
        .clamp(1, max_ahead);

    let temp_dir = TempBenchDir::create()?;
    let runtimes = UsenetRuntimes::new(temp_dir.path().to_path_buf());
    let runtime = runtimes
        .ensure(&DownloaderConfig {
            id: "bench".to_string(),
            servers,
            active_jobs: moss_download::ActiveJobs::All,
            pause: None,
            speed_limit: None,
        })
        .await
        .map_err(|_| "cannot set up the provider".to_string())?;

    let bytes_per_reader = bench.bytes.unwrap_or(file_size).min(file_size);
    let mut readers = Vec::with_capacity(bench.readers);
    for _ in 0..bench.readers {
        let reader = runtime
            .open_cold_playback_with_window(
                &layout,
                &file_name,
                bench.initial_ahead,
                bench.max_ahead,
            )
            .map_err(|_| "cannot open playback reader".to_string())?;
        readers.push(reader);
    }

    let seq_started = Instant::now();
    let reader_results =
        futures_util::future::try_join_all(readers.into_iter().map(|mut reader| async move {
            let started = Instant::now();
            read_exact_bench(&mut reader, bytes_per_reader, started).await
        }))
        .await?;
    let seq_elapsed = seq_started.elapsed();
    let total_bytes = bytes_per_reader.saturating_mul(bench.readers as u64);
    let seq_secs = seq_elapsed.as_secs_f64();
    let mb_per_s = if seq_secs > 0.0 {
        total_bytes as f64 / seq_secs / 1_000_000.0
    } else {
        0.0
    };
    let first_byte_ms = reader_results.first().map_or(0.0, |(fb, _)| *fb);
    let per_reader_mb_per_s = reader_results
        .into_iter()
        .map(|(_, elapsed)| {
            let secs = elapsed.as_secs_f64();
            if secs > 0.0 {
                bytes_per_reader as f64 / secs / 1_000_000.0
            } else {
                0.0
            }
        })
        .collect();

    let mut seeks = Vec::with_capacity(bench.seeks);
    for i in 0..bench.seeks {
        let offset = (((i as u128 + 1) * file_size as u128) / (bench.seeks as u128 + 1)) as u64;
        let offset = offset.min(file_size.saturating_sub(1));
        let want = SEEK_PROBE_BYTES.min(file_size - offset);
        let mut reader = runtime
            .open_cold_playback_with_window(
                &layout,
                &file_name,
                bench.initial_ahead,
                bench.max_ahead,
            )
            .map_err(|_| "cannot open playback reader".to_string())?;
        let started = Instant::now();
        reader
            .seek(SeekFrom::Start(offset))
            .await
            .map_err(|e| format!("seek failed ({:?})", e.kind()))?;
        let (fb_ms, full_elapsed) = read_exact_bench(&mut reader, want, started).await?;
        seeks.push(SeekSample {
            offset,
            first_byte_ms: fb_ms,
            first_4mb_ms: full_elapsed.as_secs_f64() * 1000.0,
        });
    }

    let first_bytes: Vec<f64> = seeks.iter().map(|s| s.first_byte_ms).collect();
    let first_4mbs: Vec<f64> = seeks.iter().map(|s| s.first_4mb_ms).collect();
    let seek = SeekSummary {
        seeks_count: seeks.len(),
        median_first_byte_ms: median(&first_bytes),
        max_first_byte_ms: first_bytes.iter().copied().fold(0.0, f64::max),
        median_first_4mb_ms: median(&first_4mbs),
        max_first_4mb_ms: first_4mbs.iter().copied().fold(0.0, f64::max),
        seeks,
    };

    Ok(BenchReport {
        target,
        file_name,
        file_size,
        connections,
        initial_ahead,
        max_ahead,
        sequential: SequentialStats {
            readers: bench.readers,
            bytes_per_reader,
            total_bytes,
            elapsed_ms: seq_secs * 1000.0,
            mb_per_s,
            first_byte_ms,
            per_reader_mb_per_s,
        },
        seek,
    })
}
