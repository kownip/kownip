//! Downloads again the titles of on-demand files whose download client was
//! deleted or moved to another provider (`dependents=redownload`).
//!
//! The administrator's request lists the files on the gone source (see
//! [`super::stream_sources`]) before it changes the client and starts a
//! `download-client-redownload` job with that list. The job, for each file
//! that is still live: removes it from the catalog (and its marker), writes
//! one `source_removed` history event, and, when the file was removed and
//! its film or episode is monitored, searches that title again (once per
//! title). It never blocklists: the release was fine, the source went away.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::usenet_health::{monitored_owner, Research};
use crate::catalog::history;
use crate::catalog::libraries::{delete_catalog_file, Invalidator, Removed};
use crate::platform::db::{self, Db};
use crate::platform::tasks::{self, JobSpec, Kind, NewTask, Priority, Scheduler, TaskFailure};

/// The job kind; its key is the download client id and a fresh id.
pub const JOB: &str = "download-client-redownload";
/// The one task of a job.
pub const KIND: &str = "download-client-redownload.run";

/// What a job works on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// The client that was deleted or changed.
    pub client_id: String,
    /// The catalog files on its gone source, listed before the change.
    pub files: Vec<String>,
}

/// What a job did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    /// Files in the plan.
    pub files: usize,
    /// Files removed from the catalog.
    pub removed: usize,
    /// Files that could not be removed (they stay).
    pub failed: usize,
    /// Titles searched again.
    pub searched: usize,
}

/// Removes the files of a plan and searches their titles again.
pub struct Redownload {
    db: Db,
    catalog: Arc<crate::catalog::Store>,
    invalidator: Option<Arc<dyn Invalidator>>,
    research: Option<Arc<dyn Research>>,
}

impl Redownload {
    /// Removes files from `catalog` (telling `invalidator`) and searches with
    /// `research`; without it nothing is searched.
    pub fn new(
        catalog: Arc<crate::catalog::Store>,
        invalidator: Option<Arc<dyn Invalidator>>,
        research: Option<Arc<dyn Research>>,
    ) -> Redownload {
        Redownload {
            db: catalog.db().clone(),
            catalog,
            invalidator,
            research,
        }
    }

    /// Works through `plan`. A file that already left the catalog is
    /// skipped; a file that cannot be removed stays and is logged.
    pub async fn run(&self, plan: &Plan) -> Result<Report, db::Error> {
        let mut report = Report {
            files: plan.files.len(),
            ..Report::default()
        };
        let mut owners = BTreeSet::new();
        for id in &plan.files {
            let row = self
                .db
                .query(
                    "SELECT v.rel_path, v.owner_kind, v.owner_id, l.root_path FROM video_files v \
                     JOIN libraries l ON l.id = v.library_id \
                     WHERE v.id = ? AND v.removed_at IS NULL",
                )
                .bind(id.as_str())
                .fetch_optional(&self.db)
                .await?;
            let Some(row) = row else { continue };
            let rel: String = row.get("rel_path")?;
            let root: String = row.get("root_path")?;
            let owner_kind: String = row.get("owner_kind")?;
            let owner_id: String = row.get("owner_id")?;
            let facts = history::file_facts(&self.db, id).await?;
            let removed = match delete_catalog_file(
                &self.catalog,
                self.invalidator.as_ref(),
                &root,
                id,
                &rel,
            )
            .await
            {
                Removed::Deleted | Removed::Missing => {
                    super::stream_sources::drop_row(&self.db, id).await?;
                    report.removed += 1;
                    true
                }
                Removed::Failed(e) => {
                    tracing::warn!(client = %plan.client_id, file = %id, error = %e, "download client: cannot remove a file of a removed source");
                    report.failed += 1;
                    false
                }
            };
            if let Some(facts) = &facts {
                history::source_removed(&self.db, facts, removed).await;
            }
            if removed {
                owners.insert((owner_kind, owner_id));
            }
        }
        if let Some(research) = &self.research {
            for (kind, id) in owners {
                if let Some(owner) = monitored_owner(&self.db, &kind, &id).await? {
                    research.search(&owner).await;
                    report.searched += 1;
                }
            }
        }
        tracing::info!(
            client = %plan.client_id,
            files = report.files,
            removed = report.removed,
            failed = report.failed,
            searched = report.searched,
            "download client: removed the files of a removed source"
        );
        Ok(report)
    }
}

/// Adds the job's task kind to `scheduler`. One attempt: a file removed
/// before a retry would be skipped anyway, and its search already ran.
pub fn register(scheduler: &Arc<Scheduler>, redownload: Arc<Redownload>) -> tasks::Result<()> {
    scheduler.register(Kind {
        max_attempts: 1,
        ..Kind::new(KIND, move |task, rt| {
            let redownload = Arc::clone(&redownload);
            Box::pin(async move {
                let plan: Plan = task
                    .payload
                    .clone()
                    .and_then(|p| serde_json::from_value(p).ok())
                    .ok_or_else(|| TaskFailure::plain("download client redownload: no plan"))?;
                let report = redownload
                    .run(&plan)
                    .await
                    .map_err(|e| TaskFailure::plain(format!("download client redownload: {e}")))?;
                rt.report(tasks::to_raw(&report));
                rt.set_result(|_| tasks::to_raw(&report)).await;
                Ok(())
            })
        })
    })
}

/// Starts a job for `plan`, by `created_by`.
pub async fn start(scheduler: &Arc<Scheduler>, plan: &Plan, created_by: &str) -> tasks::Result<()> {
    let key = format!("{}:{}", plan.client_id, crate::catalog::new_id());
    scheduler
        .start_job(
            &JobSpec {
                kind: JOB.to_string(),
                key: key.clone(),
                subject: Some(plan.client_id.clone()),
                priority: Priority::Requested,
                created_by: created_by.to_string(),
                params: Some(serde_json::json!({
                    "client_id": plan.client_id,
                    "files": plan.files.len(),
                })),
            },
            vec![NewTask {
                payload: Some(serde_json::to_value(plan).expect("a plan is JSON")),
                ..NewTask::new(KIND, &key)
            }],
        )
        .await?;
    Ok(())
}
