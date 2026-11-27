//! Polling: follow open grabs in their clients, import what finished,
//! blocklist what failed.
//!
//! One pass reads each client with open grabs once. A grab moves:
//! - queued, paused, downloading or warning in the client → `downloading`;
//! - failed → `failed`, on the blocklist, removed from the client when the
//!   client says so;
//! - completed → imported (`imported`, removed from the client when set and
//!   no longer seeding) or, when the import fails, `completed` with the
//!   reason, tried again next pass;
//! - not in the client for [`LOST_AFTER`] passes, or its client deleted →
//!   `lost`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::blocklist::Blocklist;
use super::grab::{state, GrabRecord, GrabStore};
use super::import::{Importer, Target};
use crate::admin::acquisition::store::{Error as StoreError, Store as ClientStore};
use crate::download::{self, map_path, DownloadItem, ItemStatus, RemotePathMapping};
use crate::timestamp::Timestamp;

/// Passes without the grab in its client before it is lost.
pub const LOST_AFTER: i64 = 3;

/// How often the timer polls.
pub const POLL_EVERY: Duration = Duration::from_secs(60);

/// What one pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PollReport {
    /// Open grabs looked at.
    pub checked: usize,
    /// Grabs imported.
    pub imported: usize,
    /// Grabs that failed.
    pub failed: usize,
    /// Grabs lost.
    pub lost: usize,
    /// Clients that could not be read, with the reason.
    pub client_errors: Vec<String>,
}

/// Told when a grab ends, so whatever asked for it can move on.
#[async_trait::async_trait]
pub trait GrabEvents: Send + Sync {
    /// The grab was imported.
    async fn imported(&self, grab_id: &str);
    /// The grab failed (its release is blocklisted by now).
    async fn failed(&self, grab_id: &str, reason: &str);
    /// An administrator removed the grab from its client; `blocked` when the
    /// release went on the blocklist too.
    async fn removed(&self, grab_id: &str, blocked: bool) {
        let _ = (grab_id, blocked);
    }
}

/// Follows open grabs.
pub struct Poller {
    grabs: GrabStore,
    clients: ClientStore,
    blocklist: Blocklist,
    importer: Importer,
    events: Option<Arc<dyn GrabEvents>>,
    http: reqwest::Client,
}

impl Poller {
    /// A poller over the stores, importing with `importer`.
    pub fn new(
        grabs: GrabStore,
        clients: ClientStore,
        blocklist: Blocklist,
        importer: Importer,
    ) -> Poller {
        Poller {
            grabs,
            clients,
            blocklist,
            importer,
            events: None,
            http: download::http_client(),
        }
    }

    /// Tells `events` when a grab is imported or fails.
    pub fn with_events(mut self, events: Arc<dyn GrabEvents>) -> Poller {
        self.events = Some(events);
        self
    }

    /// Runs a pass every [`POLL_EVERY`] until `cancel`.
    pub fn start(self: Arc<Self>, cancel: CancellationToken) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(POLL_EVERY);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = tick.tick() => {}
                }
                let report = self.poll_once().await;
                if !report.client_errors.is_empty() {
                    tracing::warn!(errors = ?report.client_errors, "downloads: some clients could not be read");
                }
            }
        })
    }

    async fn set(&self, grab: &GrabRecord, new_state: &str, message: Option<&str>) {
        if let Err(e) = self
            .grabs
            .set_state(&grab.id, new_state, message, Timestamp::now())
            .await
        {
            tracing::error!(grab = %grab.id, error = %e, "downloads: cannot save the grab");
        }
    }

    /// One pass over every open grab.
    pub async fn poll_once(&self) -> PollReport {
        let mut report = PollReport::default();
        let open = match self.grabs.open().await {
            Ok(open) => open,
            Err(e) => {
                report.client_errors.push(e.to_string());
                return report;
            }
        };
        report.checked = open.len();
        let mut by_client: BTreeMap<Option<String>, Vec<GrabRecord>> = BTreeMap::new();
        for grab in open {
            by_client
                .entry(grab.client_id.clone())
                .or_default()
                .push(grab);
        }
        let mappings: Vec<RemotePathMapping> = match self.clients.list_mappings().await {
            Ok(list) => list
                .into_iter()
                .map(|m| RemotePathMapping {
                    host: m.mapping.host,
                    remote_path: m.mapping.remote_path,
                    local_path: m.mapping.local_path,
                })
                .collect(),
            Err(e) => {
                report.client_errors.push(e.to_string());
                return report;
            }
        };

        for (client_id, grabs) in by_client {
            let stored = match client_id {
                None => Err(StoreError::NotFound),
                Some(id) => self.clients.get_client(&id).await,
            };
            let stored = match stored {
                Ok(s) => s,
                Err(StoreError::NotFound) => {
                    for grab in &grabs {
                        self.set(grab, state::LOST, Some("the download client was deleted"))
                            .await;
                        report.lost += 1;
                    }
                    continue;
                }
                Err(e) => {
                    report.client_errors.push(e.to_string());
                    continue;
                }
            };
            let adapter = download::build(
                stored.settings.client_kind(),
                stored.settings.connection(&stored.secret),
                self.http.clone(),
            );
            let items = match adapter.items().await {
                Ok(items) => items,
                Err(e) => {
                    report
                        .client_errors
                        .push(format!("{}: {e}", stored.settings.name));
                    continue;
                }
            };
            for grab in &grabs {
                let item = items
                    .iter()
                    .find(|i| i.id.eq_ignore_ascii_case(&grab.client_item_id));
                let Some(item) = item else {
                    match self.grabs.mark_missing(&grab.id, Timestamp::now()).await {
                        Ok(n) if n >= LOST_AFTER => {
                            self.set(
                                grab,
                                state::LOST,
                                Some("the download client no longer has it"),
                            )
                            .await;
                            report.lost += 1;
                        }
                        Ok(_) => {}
                        Err(e) => report.client_errors.push(e.to_string()),
                    }
                    continue;
                };
                match item.status {
                    ItemStatus::Queued
                    | ItemStatus::Paused
                    | ItemStatus::Downloading
                    | ItemStatus::Warning => {
                        self.set(grab, state::DOWNLOADING, item.message.as_deref())
                            .await;
                    }
                    ItemStatus::Failed => {
                        self.fail(grab, item, adapter.as_ref(), stored.settings.remove_failed)
                            .await;
                        report.failed += 1;
                    }
                    ItemStatus::Completed => {
                        let done = self
                            .complete(
                                grab,
                                item,
                                adapter.as_ref(),
                                &mappings,
                                &stored.settings.host,
                                stored.settings.remove_completed,
                            )
                            .await;
                        if done {
                            report.imported += 1;
                        }
                    }
                }
            }
        }
        report
    }

    async fn fail(
        &self,
        grab: &GrabRecord,
        item: &DownloadItem,
        adapter: &dyn download::DownloadClient,
        remove: bool,
    ) {
        let reason = item
            .message
            .clone()
            .unwrap_or_else(|| "the download failed".to_string());
        if let Err(e) = self
            .blocklist
            .add(
                &grab.release_title,
                grab.info_hash.as_deref(),
                grab.protocol,
                grab.indexer_id.as_deref(),
                Some(&grab.id),
                &reason,
                Timestamp::now(),
            )
            .await
        {
            tracing::error!(grab = %grab.id, error = %e, "downloads: cannot blocklist the release");
        }
        self.set(grab, state::FAILED, Some(&reason)).await;
        crate::catalog::history::download_failed(self.grabs.db(), grab, &reason, false).await;
        if remove {
            if let Err(e) = adapter.remove(&grab.client_item_id, true).await {
                tracing::warn!(grab = %grab.id, error = %e, "downloads: cannot remove the failed download");
            }
        }
        if let Some(events) = &self.events {
            events.failed(&grab.id, &reason).await;
        }
    }

    /// Stores the PAR2 set and posted date of a built-in Usenet job, before
    /// the job (and its NZB) is removed. A failure is logged.
    async fn keep_usenet_release(&self, grab: &GrabRecord) {
        let id = &grab.client_item_id;
        let Some(engine) = download::engine_usenet::with_job(id).await else {
            return;
        };
        let Some(release) = engine.release(id) else {
            return;
        };
        let store = super::usenet_release::UsenetReleases::new(self.grabs.db().clone());
        if let Err(e) = store
            .save(
                id,
                Some(&grab.id),
                &grab.release_title,
                &release,
                Timestamp::now(),
            )
            .await
        {
            tracing::warn!(grab = %grab.id, error = %e, "downloads: cannot store the PAR2 set");
            return;
        }
        // A `full` import counts as the first health check.
        if let Some(verify) = engine.verify(id) {
            if let Err(e) = store.set_verify(id, verify.key()).await {
                tracing::warn!(grab = %grab.id, error = %e, "downloads: cannot store the import check");
            }
        }
    }

    /// Imports a completed download; whether it was imported.
    async fn complete(
        &self,
        grab: &GrabRecord,
        item: &DownloadItem,
        adapter: &dyn download::DownloadClient,
        mappings: &[RemotePathMapping],
        host: &str,
        remove: bool,
    ) -> bool {
        let Some(remote) = item.output_path.as_deref() else {
            self.set(
                grab,
                state::COMPLETED,
                Some("the client gave no output path"),
            )
            .await;
            return false;
        };
        let local = map_path(mappings, host, remote);
        let target: Option<Target> = grab
            .target
            .clone()
            .and_then(|t| serde_json::from_value(t).ok());
        match self
            .importer
            .import_grab(
                target.as_ref(),
                &local,
                &grab.release_title,
                grab.protocol,
                Some(&grab.id),
            )
            .await
        {
            Ok(imported) => {
                let message = format!("imported {} file(s)", imported.files.len());
                self.keep_usenet_release(grab).await;
                self.set(grab, state::IMPORTED, Some(&message)).await;
                if let Some(events) = &self.events {
                    events.imported(&grab.id).await;
                }
                if remove && !item.seeding {
                    if let Err(e) = adapter.remove(&grab.client_item_id, true).await {
                        tracing::warn!(grab = %grab.id, error = %e, "downloads: cannot remove the imported download");
                    }
                }
                true
            }
            Err(e) => {
                self.set(grab, state::COMPLETED, Some(&e.to_string())).await;
                false
            }
        }
    }
}
