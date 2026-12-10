//! Download ahead (`fast_start.prefetch`): fills the Usenet fast start store
//! with the head and tail of the files a user will likely play next, so they
//! start from disk.
//!
//! - What: per user with saved positions, the file each Continue Watching
//!   item would play (the same items, in the same order, as the row; at most
//!   [`LIMIT`]), and the next episode's file. Only Usenet stream files, and
//!   only when their client has `fast_start` and the reason's switch on
//!   (`prefetch_continue`, `prefetch_next_episode`).
//! - When: every [`EVERY`], and [`Timing::debounce`] after the last saved
//!   position (a trailing debounce, so playback does not queue a pass per
//!   save).
//! - How: one task per file, key `<file id>@<layout key>`, so a file queued
//!   again while pending is one task. Tasks share the `prefetch` lane (one
//!   at a time), wait while a Usenet stream or download is open, and read
//!   with the client's `prefetch_connections`.
//! - Warm (`fast_start.warm`): kow asks for the file Play would start when
//!   the pointer rests on a card or a title page opens
//!   ([`super::fast_start_http`]). Same task key and reads, but its own
//!   `prefetch_now` lane, and no wait for open streams.
//! - Once a day the timer drops store entries no live marker names. Any
//!   marker it cannot read skips that sweep, so an error never empties the
//!   store.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::usenet_health::{pick, read_marker, usenet_clients, Providers};
use crate::download::engine_usenet::{self, Server};
use crate::download::fast_start::{Filled, Settings, Store as FastStore, DEFAULT_HOVER_DWELL_MS};
use crate::download::{OnUnhealthy, Repair};
use crate::playback::progress::http::OwnerLibraries;
use crate::playback::progress::items::{CatalogItems, Items};
use crate::playback::progress::row::{self, MAX_CONTINUE_SCAN};
use crate::playback::progress::series;
use crate::playback::progress::{Store as ProgressStore, Thresholds};
use crate::playback::start;
use moss_accounts::users;
use moss_catalog::VideoFile;
use moss_platform::db::Db;
use moss_platform::identity;
use moss_platform::tasks::{
    self, JobSpec, Kind, NewTask, Priority, Scheduler, TaskFailure, LANE_PREFETCH,
    LANE_PREFETCH_NOW,
};
use moss_platform::timestamp::{Duration, Timestamp, MINUTE};
use moss_vodengine::storage::stream::{self, Marker};

/// The job kind; its key is the kind.
pub const JOB: &str = "fast-start";
/// One file's download ahead.
pub const KIND: &str = "fast_start.prefetch";
/// One file a user pointed at (hover, title page): the `prefetch_now` lane,
/// no wait for idle streams.
pub const KIND_WARM: &str = "fast_start.warm";
/// The timer's schedule id.
pub const SCHEDULE_ID: &str = "usenet.fast_start";
/// How often the timer queues.
pub const EVERY: Duration = Duration(15 * MINUTE.0);
/// Continue Watching items per user.
pub const LIMIT: usize = 20;

/// The timer's waits ([`Timing::default`] in the app; tests shorten them).
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Between timed passes.
    pub every: std::time::Duration,
    /// Quiet time after the last saved position before a pass.
    pub debounce: std::time::Duration,
    /// Between orphan sweeps.
    pub sweep_every: std::time::Duration,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            every: EVERY.std(),
            debounce: std::time::Duration::from_secs(30),
            sweep_every: std::time::Duration::from_secs(24 * 60 * 60),
        }
    }
}

/// Why a file is fetched ahead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// A Continue Watching item.
    Continue,
    /// The episode after one.
    NextEpisode,
    /// The pointer rested on a card.
    Hover,
    /// The title page opened.
    TitleOpen,
}

impl Reason {
    /// Whether `settings` allow it.
    pub fn on(self, settings: &Settings) -> bool {
        settings.fast_start
            && match self {
                Reason::Continue => settings.prefetch_continue,
                Reason::NextEpisode => settings.prefetch_next_episode,
                Reason::Hover => settings.prefetch_hover,
                Reason::TitleOpen => settings.prefetch_title_open,
            }
    }

    /// Whether the fetch waits until no Usenet stream or download is open.
    /// A user's pointer asks for a play that may come in seconds, so it
    /// does not wait.
    pub fn waits(self) -> bool {
        matches!(self, Reason::Continue | Reason::NextEpisode)
    }

    /// The task kind that fetches for it.
    pub fn kind(self) -> &'static str {
        if self.waits() {
            KIND
        } else {
            KIND_WARM
        }
    }
}

/// What kow needs to know to warm: the merge of the enabled built-in
/// Usenet clients that have fast start on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FastStartClient {
    /// Some client warms on hover.
    pub hover: bool,
    /// Some client warms when a title page opens.
    pub title_open: bool,
    /// The shortest hover dwell among the clients that warm on hover.
    pub hover_dwell_ms: u32,
}

impl FastStartClient {
    /// The merge of `clients` (only those with fast start on count).
    pub fn merge<'a>(clients: impl IntoIterator<Item = &'a Settings>) -> FastStartClient {
        let on: Vec<&Settings> = clients.into_iter().filter(|s| s.fast_start).collect();
        FastStartClient {
            hover: on.iter().any(|s| s.prefetch_hover),
            title_open: on.iter().any(|s| s.prefetch_title_open),
            hover_dwell_ms: on
                .iter()
                .filter(|s| s.prefetch_hover)
                .map(|s| s.prefetch_hover_dwell_ms)
                .min()
                .unwrap_or(DEFAULT_HOVER_DWELL_MS),
        }
    }
}

/// A file a warm request asks for, and its client's rate limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarmTarget {
    pub queued: Queued,
    /// The client's provider key.
    pub client: String,
    /// The client's `prefetch_per_minute`.
    pub per_minute: u32,
}

/// Why a warm request found nothing to look at.
#[derive(Debug, thiserror::Error)]
pub enum WarmError {
    /// No such item, or the user may not see it.
    #[error("not found")]
    Missing,
    #[error("{0}")]
    Failed(String),
}

/// The payload of a [`KIND`] task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Want {
    pub file_id: String,
    pub reason: Reason,
}

/// A file to fetch ahead and its layout key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Queued {
    pub want: Want,
    pub layout_key: String,
}

impl Queued {
    /// The task key.
    pub fn key(&self) -> String {
        format!("{}@{}", self.want.file_id, self.layout_key)
    }
}

/// How a task ended. It is the job result (`FastStartJobResult`), so it
/// serializes as an object: `{"outcome":"full"}`, or
/// `{"outcome":"filled","bytes":N}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    /// The file left the catalog.
    Gone,
    /// Not a Usenet stream file.
    NotUsenet,
    /// No enabled Usenet client.
    NoProvider,
    /// Fast start or the reason's switch is off.
    Off,
    /// The store marked the file poisoned.
    Poisoned,
    /// Everything in scope was stored.
    Full,
    /// The budget had no room.
    NoRoom,
    /// Read and stored this many bytes.
    Filled { bytes: u64 },
    /// Stopped.
    Cancelled,
    /// A fill of the same file was already running.
    InProgress,
}

impl From<Filled> for Outcome {
    fn from(f: Filled) -> Outcome {
        match f {
            Filled::Off => Outcome::Off,
            Filled::Poisoned => Outcome::Poisoned,
            Filled::Full => Outcome::Full,
            Filled::NoRoom => Outcome::NoRoom,
            Filled::Filled { bytes } => Outcome::Filled { bytes },
            Filled::Cancelled => Outcome::Cancelled,
            Filled::InProgress => Outcome::InProgress,
        }
    }
}

/// Picks and fetches the files.
pub struct FastStart {
    db: Db,
    progress: Arc<ProgressStore>,
    items: Arc<dyn Items>,
    files: Arc<dyn start::Items>,
    owners: Arc<dyn OwnerLibraries>,
    /// `None`: every user sees every library (as the progress routes).
    access: Option<Arc<dyn identity::Access>>,
    thresholds: Arc<Thresholds>,
}

type Clients = Vec<(Server, OnUnhealthy, Repair)>;

impl FastStart {
    pub fn new(
        db: Db,
        progress: Arc<ProgressStore>,
        catalog: Arc<moss_catalog::Store>,
        access: Option<Arc<dyn identity::Access>>,
        thresholds: Arc<Thresholds>,
    ) -> FastStart {
        FastStart {
            db,
            progress,
            items: Arc::new(CatalogItems::new(Arc::clone(&catalog))),
            files: Arc::clone(&catalog) as Arc<dyn start::Items>,
            owners: catalog,
            access,
            thresholds,
        }
    }

    /// The files to fetch ahead, in queue order: each user's row (most
    /// recent user first), each item's file then its next episode's.
    pub async fn wanted(&self) -> Result<Vec<Queued>, String> {
        let clients = usenet_clients(&self.db).await?;
        if clients.is_empty() {
            return Ok(Vec::new());
        }
        let mut seen = HashSet::new();
        let mut roots = HashMap::new();
        let mut out = Vec::new();
        for user_id in self.users().await? {
            let picks = match self.picks(&user_id).await {
                Ok(p) => p,
                Err(e) => {
                    tracing::warn!(user = %user_id, error = %e, "fast start: cannot read the row");
                    continue;
                }
            };
            for (file, reason) in picks {
                if !seen.insert(file.id.clone()) {
                    continue;
                }
                if let Some((q, _)) = self.usenet(&clients, &mut roots, file, reason).await {
                    out.push(q);
                }
            }
        }
        Ok(out)
    }

    /// Users with saved positions, the most recent first.
    async fn users(&self) -> Result<Vec<String>, String> {
        let rows = self
            .db
            .query(
                "SELECT user_id, MAX(updated_at) AS at FROM watch_progress \
                 GROUP BY user_id ORDER BY at DESC, user_id",
            )
            .fetch_all(&self.db)
            .await
            .map_err(|e| format!("cannot read the users: {e}"))?;
        rows.iter()
            .map(|r| r.get("user_id").map_err(|e| e.to_string()))
            .collect()
    }

    /// The files of `user_id`'s row and their reasons; nothing for a
    /// disabled user.
    async fn picks(&self, user_id: &str) -> Result<Vec<(VideoFile, Reason)>, String> {
        let user = if user_id.is_empty() {
            None
        } else {
            match users::Store::new(self.db.clone()).user_by_id(user_id).await {
                Ok(u) if u.disabled => return Ok(Vec::new()),
                Ok(u) => Some(identity::User {
                    id: u.id,
                    username: u.username,
                    display_name: u.display_name,
                    is_admin: u.is_admin,
                }),
                Err(users::Error::NotFound) => None,
                Err(e) => return Err(e.to_string()),
            }
        };
        let visible = identity::visible(user.as_ref(), self.access.as_deref())
            .await
            .map_err(|e| e.to_string())?;
        let entries = self
            .progress
            .list_continue(user_id, MAX_CONTINUE_SCAN)
            .await
            .map_err(|e| e.to_string())?;
        let viewer = self.access.is_some().then(|| row::Viewer {
            visible: &visible,
            owners: Some(&*self.owners),
        });
        let row = row::continue_row(entries, &*self.items, &self.thresholds, LIMIT, viewer)
            .await
            .map_err(|e| e.to_string())?;
        let mut picks = Vec::new();
        for item in row {
            if let Some(f) = self
                .file_for(&item.entry.owner_id, &item.entry.video_file_id)
                .await
            {
                picks.push((f, Reason::Continue));
            }
            if let Some(next) = item.next.next {
                if let Some(f) = self.file_for(&next.id, "").await {
                    picks.push((f, Reason::NextEpisode));
                }
            }
        }
        Ok(picks)
    }

    /// The file playing `item_id` would start: `file_id` when it still
    /// belongs to the item, else the start endpoint's own choice.
    async fn file_for(&self, item_id: &str, file_id: &str) -> Option<VideoFile> {
        let files = match self.files.item_files(item_id).await {
            Ok(f) => f.files,
            Err(moss_catalog::Error::NotFound) => return None,
            Err(e) => {
                tracing::warn!(item_id, error = %e, "fast start: cannot read the files");
                return None;
            }
        };
        start::choose_file(&files, file_id, true)
            .or_else(|_| start::choose_file(&files, "", true))
            .ok()
    }

    /// `file` queued for `reason` and its client, when it is a Usenet
    /// stream file whose client allows it.
    async fn usenet<'c>(
        &self,
        clients: &'c Clients,
        roots: &mut HashMap<String, Option<String>>,
        file: VideoFile,
        reason: Reason,
    ) -> Option<(Queued, &'c Server)> {
        if !stream::is_marker(&file.rel_path) {
            return None;
        }
        if !roots.contains_key(&file.library_id) {
            let root = self.root(&file.library_id).await;
            roots.insert(file.library_id.clone(), root);
        }
        let root = roots[&file.library_id].as_deref()?;
        let (server, layout) = match read_marker(root, &file.rel_path).await {
            Ok(Marker::Usenet { server, layout, .. }) => (server, layout),
            Ok(Marker::Torrent { .. }) => return None,
            Err(e) => {
                tracing::debug!(file = %file.id, error = %e, "fast start: skipped a file");
                return None;
            }
        };
        let (s, _, _) = pick(clients, &server)?;
        if !reason.on(&s.fast_start) {
            return None;
        }
        Some((
            Queued {
                want: Want {
                    file_id: file.id,
                    reason,
                },
                layout_key: stream::layout_key(&layout),
            },
            s,
        ))
    }

    /// The enabled built-in Usenet clients' fast start settings, merged.
    pub async fn client(&self) -> Result<FastStartClient, String> {
        let clients = usenet_clients(&self.db).await?;
        Ok(FastStartClient::merge(
            clients.iter().map(|(s, _, _)| &s.fast_start),
        ))
    }

    /// The file Play would start on `item_id` (a movie, an episode or a
    /// series) for `user`, when `reason` should warm it: a Usenet stream
    /// file whose client has fast start and the reason's switch on.
    pub async fn warm_target(
        &self,
        user: Option<&identity::User>,
        item_id: &str,
        reason: Reason,
    ) -> Result<Option<WarmTarget>, WarmError> {
        let (kind, found) = self
            .items
            .item_kind(item_id)
            .await
            .map_err(|e| WarmError::Failed(e.to_string()))?;
        let kind = if found {
            kind
        } else {
            moss_catalog::OWNER_SERIES.to_string()
        };
        let library = match self.owners.owner_library_id(&kind, item_id).await {
            Ok(l) => l,
            Err(moss_catalog::Error::NotFound) => return Err(WarmError::Missing),
            Err(e) => return Err(WarmError::Failed(e.to_string())),
        };
        if self.access.is_some() {
            let visible = identity::visible(user, self.access.as_deref())
                .await
                .map_err(|e| WarmError::Failed(e.to_string()))?;
            if !visible(&library) {
                return Err(WarmError::Missing);
            }
        }
        let clients = usenet_clients(&self.db).await.map_err(WarmError::Failed)?;
        if !clients.iter().any(|(s, _, _)| reason.on(&s.fast_start)) {
            return Ok(None);
        }
        let play = if kind == moss_catalog::OWNER_SERIES {
            let user_id = user.map(|u| u.id.as_str()).unwrap_or_default();
            let episode = series::play_episode(
                &*self.items,
                &self.progress,
                &self.thresholds,
                user_id,
                item_id,
            )
            .await
            .map_err(WarmError::Failed)?;
            let Some(episode) = episode else {
                return Ok(None);
            };
            episode
        } else {
            item_id.to_string()
        };
        let Some(file) = self.file_for(&play, "").await else {
            return Ok(None);
        };
        let mut roots = HashMap::new();
        Ok(self
            .usenet(&clients, &mut roots, file, reason)
            .await
            .map(|(queued, s)| WarmTarget {
                queued,
                client: s.key(),
                per_minute: s.fast_start.prefetch_per_minute,
            }))
    }

    /// Queues `target` in the `prefetch_now` lane.
    pub async fn queue_warm(
        &self,
        scheduler: &Arc<Scheduler>,
        target: &WarmTarget,
    ) -> Result<(), String> {
        let q = &target.queued;
        let task = NewTask {
            payload: Some(serde_json::to_value(&q.want).expect("a payload is JSON")),
            ..NewTask::new(q.want.reason.kind(), &q.key())
        };
        scheduler
            .enqueue(Priority::Background, vec![task])
            .await
            .map_err(|e| e.to_string())
    }

    async fn root(&self, library_id: &str) -> Option<String> {
        let row = self
            .db
            .query("SELECT root_path FROM libraries WHERE id = ?")
            .bind(library_id)
            .fetch_optional(&self.db)
            .await;
        match row {
            Ok(Some(r)) => r.get("root_path").ok(),
            Ok(None) => None,
            Err(e) => {
                tracing::warn!(library_id, error = %e, "fast start: cannot read the library");
                None
            }
        }
    }

    /// The timer's pass: queues [`Self::wanted`] as a timed job (none when
    /// nothing is wanted, and no history when it stored nothing); returns
    /// how many tasks it asked for.
    pub async fn queue(&self, scheduler: &Arc<Scheduler>) -> Result<usize, String> {
        let tasks = self.wanted_tasks().await?;
        let n = tasks.len();
        scheduler
            .start_timed(&spec(Priority::Background, ""), tasks)
            .await
            .map_err(|e| e.to_string())?;
        Ok(n)
    }

    /// "Run now": queues [`Self::wanted`] at `requested` for `created_by`,
    /// with the job when anything was wanted.
    pub async fn queue_for(
        &self,
        scheduler: &Arc<Scheduler>,
        created_by: &str,
    ) -> Result<(usize, Option<(tasks::Job, bool)>), String> {
        let tasks = self.wanted_tasks().await?;
        if tasks.is_empty() {
            return Ok((0, None));
        }
        let n = tasks.len();
        let started = scheduler
            .start_job(&spec(Priority::Requested, created_by), tasks)
            .await
            .map_err(|e| e.to_string())?;
        Ok((n, Some(started)))
    }

    async fn wanted_tasks(&self) -> Result<Vec<NewTask>, String> {
        Ok(self
            .wanted()
            .await?
            .iter()
            .map(|q| NewTask {
                payload: Some(serde_json::to_value(&q.want).expect("a payload is JSON")),
                ..NewTask::new(KIND, &q.key())
            })
            .collect())
    }

    /// Fetches ahead one file: checks the switches again (they may have
    /// changed since it was queued), waits until no Usenet stream or
    /// download is open (when the reason [`Reason::waits`]), then fills the
    /// store.
    pub async fn prefetch(
        &self,
        want: &Want,
        cancel: &CancellationToken,
    ) -> Result<Outcome, String> {
        let row = self
            .db
            .query(
                "SELECT v.rel_path, l.root_path FROM video_files v \
                 JOIN libraries l ON l.id = v.library_id \
                 WHERE v.id = ? AND v.removed_at IS NULL",
            )
            .bind(want.file_id.as_str())
            .fetch_optional(&self.db)
            .await
            .map_err(|e| format!("cannot read the file: {e}"))?;
        let Some(row) = row else {
            return Ok(Outcome::Gone);
        };
        let rel: String = row.get("rel_path").map_err(|e| e.to_string())?;
        let root: String = row.get("root_path").map_err(|e| e.to_string())?;
        if !stream::is_marker(&rel) {
            return Ok(Outcome::NotUsenet);
        }
        let (server, layout, job) = match read_marker(&root, &rel).await? {
            Marker::Usenet {
                server,
                layout,
                job,
                ..
            } => (server, layout, job),
            Marker::Torrent { .. } => return Ok(Outcome::NotUsenet),
        };
        let clients = usenet_clients(&self.db).await?;
        let Some((server, _, _)) = pick(&clients, &server).cloned() else {
            return Ok(Outcome::NoProvider);
        };
        if !want.reason.on(&server.fast_start) {
            return Ok(Outcome::Off);
        }
        if want.reason.waits() {
            let providers = Providers::of(&self.db).await.map_err(|e| e.to_string())?;
            tokio::select! {
                () = cancel.cancelled() => return Ok(Outcome::Cancelled),
                () = providers.wait_idle() => {}
            }
        }
        if let Some(job) = &job {
            engine_usenet::load_patches(job);
        }
        let engine = engine_usenet::engine(&server)
            .await
            .map_err(|_| "the Usenet engine cannot start".to_string())?;
        let filled = engine
            .prefetch(
                &layout,
                server.fast_start.prefetch_connections as usize,
                cancel,
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(filled.into())
    }
}

/// The download-ahead job.
fn spec(priority: Priority, created_by: &str) -> JobSpec {
    JobSpec {
        kind: JOB.to_string(),
        key: JOB.to_string(),
        subject: None,
        priority,
        created_by: created_by.to_string(),
        params: None,
    }
}

/// Adds [`KIND`] and [`KIND_WARM`] to `scheduler`. Call it before the
/// scheduler runs.
pub fn register(scheduler: &Arc<Scheduler>, fast: &Arc<FastStart>) -> tasks::Result<()> {
    register_kind(scheduler, fast, KIND, LANE_PREFETCH)?;
    register_kind(scheduler, fast, KIND_WARM, LANE_PREFETCH_NOW)
}

fn register_kind(
    scheduler: &Arc<Scheduler>,
    fast: &Arc<FastStart>,
    kind: &str,
    lane: &str,
) -> tasks::Result<()> {
    let fast = Arc::clone(fast);
    scheduler.register(Kind {
        max_attempts: 1,
        lanes: vec![lane.to_string()],
        ..Kind::new(kind, move |task, rt| {
            let fast = Arc::clone(&fast);
            Box::pin(async move {
                let want: Want = task
                    .payload
                    .clone()
                    .and_then(|p| serde_json::from_value(p).ok())
                    .ok_or_else(|| TaskFailure::plain("fast start: the task has no file"))?;
                let outcome = fast
                    .prefetch(&want, &rt.cancel_token())
                    .await
                    .map_err(|e| TaskFailure::plain(format!("fast start: {e}")))?;
                rt.set_result(|_| tasks::to_raw(&outcome)).await;
                // Only a fill is worth history: a timed pass whose files were
                // all stored already leaves none ([`Scheduler::start_timed`]).
                if let Outcome::Filled { bytes } = outcome {
                    rt.log(
                        tasks::Level::Info,
                        "stored the start and end of a file",
                        vec![
                            ("file", serde_json::json!(want.file_id)),
                            ("bytes", serde_json::json!(bytes)),
                        ],
                    );
                }
                Ok(())
            })
        })
    })
}

/// The layout keys of every live Usenet marker. Any marker it cannot read
/// is an error, so a caller never takes a partial set for the whole.
pub async fn live_keys(db: &Db) -> Result<HashSet<String>, String> {
    let rows = db
        .query(
            "SELECT v.rel_path, l.root_path FROM video_files v \
             JOIN libraries l ON l.id = v.library_id \
             WHERE v.removed_at IS NULL AND LOWER(v.rel_path) LIKE ?",
        )
        .bind(format!("%{}", stream::MARKER_EXTENSION))
        .fetch_all(db)
        .await
        .map_err(|e| format!("cannot read the files: {e}"))?;
    let mut keys = HashSet::new();
    for row in rows {
        let rel: String = row.get("rel_path").map_err(|e| e.to_string())?;
        let root: String = row.get("root_path").map_err(|e| e.to_string())?;
        match read_marker(&root, &rel).await {
            Ok(Marker::Usenet { layout, .. }) => {
                keys.insert(stream::layout_key(&layout));
            }
            Ok(Marker::Torrent { .. }) => {}
            Err(e) => return Err(format!("{rel}: {e}")),
        }
    }
    Ok(keys)
}

/// Drops from each store the entries no live marker names. An error reading
/// the markers changes nothing.
pub async fn sweep(db: &Db, stores: &[Arc<FastStore>]) -> Result<(), String> {
    let keys = live_keys(db).await?;
    for store in stores {
        store.retain(&keys);
    }
    Ok(())
}

/// The stores of the engines that run now.
async fn running_stores() -> Vec<Arc<FastStore>> {
    engine_usenet::all_running()
        .await
        .iter()
        .filter_map(|e| e.fast_start().cloned())
        .collect()
}

/// The timer: queues every [`Timing::every`] and [`Timing::debounce`] after
/// the last `saved` wake; sweeps orphans with the first timed pass and then
/// every [`Timing::sweep_every`]. Runs on `background` until it is cancelled.
pub fn start_timer(
    fast: Arc<FastStart>,
    scheduler: Arc<Scheduler>,
    schedules: Arc<moss_platform::schedules::Registry>,
    saved: Arc<Notify>,
    timing: Timing,
    background: &moss_platform::background::Background,
) -> tokio::task::JoinHandle<()> {
    let cancel = background.token();
    let every = Duration(timing.every.as_nanos() as i64);
    schedules.register(
        SCHEDULE_ID,
        "Usenet fast start",
        &moss_platform::schedule::Schedule::Every(every),
        true,
    );
    {
        let (fast, scheduler) = (Arc::clone(&fast), Arc::clone(&scheduler));
        schedules.set_runner(
            SCHEDULE_ID,
            Arc::new(move |user| {
                let (fast, scheduler) = (Arc::clone(&fast), Arc::clone(&scheduler));
                Box::pin(async move {
                    let (_, started) = fast
                        .queue_for(&scheduler, &user)
                        .await
                        .map_err(moss_platform::schedules::RunError::Failed)?;
                    Ok(started.into_iter().collect())
                })
            }),
        );
    }
    background.spawn("fast_start", async move {
        let mut next = tokio::time::Instant::now() + timing.every;
        let mut quiet: Option<tokio::time::Instant> = None;
        let mut swept: Option<tokio::time::Instant> = None;
        loop {
            schedules.planned(
                SCHEDULE_ID,
                Timestamp::now().add(Duration(
                    next.saturating_duration_since(tokio::time::Instant::now())
                        .as_nanos() as i64,
                )),
            );
            tokio::select! {
                () = cancel.cancelled() => return,
                () = saved.notified() => {
                    quiet = Some(tokio::time::Instant::now() + timing.debounce);
                    continue;
                }
                () = tokio::time::sleep_until(quiet.unwrap_or(next)), if quiet.is_some() => {
                    quiet = None;
                    pass(&fast, &scheduler).await;
                    continue;
                }
                () = tokio::time::sleep_until(next) => {}
            }
            next = tokio::time::Instant::now() + timing.every;
            quiet = None;
            if pass(&fast, &scheduler).await {
                schedules.ran(SCHEDULE_ID);
            }
            if swept.is_none_or(|at| at.elapsed() >= timing.sweep_every) {
                match sweep(&fast.db, &running_stores().await).await {
                    Ok(()) => swept = Some(tokio::time::Instant::now()),
                    Err(e) => tracing::warn!(error = %e, "fast start: skipped the orphan sweep"),
                }
            }
        }
    })
}

/// One queue pass; false when it failed.
async fn pass(fast: &FastStart, scheduler: &Arc<Scheduler>) -> bool {
    match fast.queue(scheduler).await {
        Ok(n) => {
            tracing::debug!(files = n, "fast start: queued");
            true
        }
        Err(e) => {
            tracing::warn!(error = %e, "fast start: cannot queue");
            false
        }
    }
}
