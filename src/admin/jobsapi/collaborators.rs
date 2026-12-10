//! The jobs API's collaborators, as the scan and metadata packages supply them:
//! starting scans and metadata jobs, reading a library's files and failed
//! probes, resolving title links, and rendering a job's kind-specific result.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Serialize;

use super::files::FailedProbe;
use super::{
    JobFuture, JobResults, Libraries, MetadataStarter, Probes, ScanStarter, TitleLinkRef, Titles,
};
use moss_catalog::{Library, Store, VideoFile};
use moss_metadata::Tasks;
use moss_platform::tasks::{self, Job, Priority, RawJson, TaskState};
use moss_playback::scan::{self, Starter};

#[async_trait::async_trait]
impl ScanStarter for Starter {
    fn start<'a>(
        &'a self,
        library_id: &'a str,
        created_by: &'a str,
    ) -> JobFuture<'a, moss_catalog::Result<(Job, bool)>> {
        Box::pin(async move { Starter::start(self, library_id, created_by).await })
    }

    fn latest<'a>(
        &'a self,
        library_id: &'a str,
    ) -> JobFuture<'a, moss_catalog::Result<Option<Job>>> {
        Box::pin(async move { Starter::latest(self, library_id).await })
    }
}

#[async_trait::async_trait]
impl MetadataStarter for Tasks {
    fn start_library<'a>(
        &'a self,
        library_id: &'a str,
        priority: Priority,
        created_by: &'a str,
    ) -> JobFuture<'a, moss_catalog::Result<(Job, bool)>> {
        Box::pin(async move {
            Tasks::start_library(self, library_id, priority, created_by)
                .await
                .map_err(to_catalog)
        })
    }

    fn refresh_title<'a>(
        &'a self,
        kind: &'a str,
        id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = moss_catalog::Result<()>> + Send + 'a>>
    {
        Box::pin(async move {
            Tasks::refresh_title(
                self,
                &moss_metadata::TitleRef {
                    kind: kind.to_string(),
                    id: id.to_string(),
                },
            )
            .await
            .map_err(to_catalog)
        })
    }

    fn latest_library<'a>(
        &'a self,
        library_id: &'a str,
    ) -> JobFuture<'a, moss_catalog::Result<Option<Job>>> {
        Box::pin(async move {
            Tasks::latest_library(self, library_id)
                .await
                .map_err(to_catalog)
        })
    }
}

fn to_catalog(error: moss_metadata::Error) -> moss_catalog::Error {
    if error.is_not_found() {
        return moss_catalog::Error::NotFound;
    }
    moss_catalog::Error::Message(error.to_string())
}

#[async_trait::async_trait]
impl Titles for Store {
    fn title_exists<'a>(
        &'a self,
        id: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = moss_catalog::Result<()>> + Send + 'a>>
    {
        Box::pin(async move { self.get_title_metadata(id).await.map(|_| ()) })
    }

    fn title_links<'a>(
        &'a self,
        id: &'a str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = moss_catalog::Result<Vec<TitleLinkRef>>> + Send + 'a>,
    > {
        Box::pin(async move {
            Ok(self
                .title_links(id)
                .await?
                .into_iter()
                .map(|link| TitleLinkRef {
                    owner_kind: link.owner_kind,
                    owner_id: link.owner_id,
                })
                .collect())
        })
    }
}

#[async_trait::async_trait]
impl Libraries for Store {
    fn get_library<'a>(&'a self, id: &'a str) -> JobFuture<'a, moss_catalog::Result<Library>> {
        Box::pin(async move { Store::get_library(self, id).await })
    }

    fn get_video_file<'a>(&'a self, id: &'a str) -> JobFuture<'a, moss_catalog::Result<VideoFile>> {
        Box::pin(async move { Store::get_video_file(self, id).await })
    }

    fn unprobed_files<'a>(
        &'a self,
        library_id: &'a str,
        after: &'a str,
        limit: i64,
    ) -> JobFuture<'a, moss_catalog::Result<(Vec<VideoFile>, i64)>> {
        Box::pin(async move { Store::unprobed_files(self, library_id, after, limit).await })
    }
}

/// Reads the failed probe tasks the file list marks.
pub struct ScanProbes {
    store: Arc<tasks::Store>,
}

impl ScanProbes {
    /// A reader over the task store.
    pub fn new(store: Arc<tasks::Store>) -> ScanProbes {
        ScanProbes { store }
    }
}

#[async_trait::async_trait]
impl Probes for ScanProbes {
    fn failed_probes<'a>(
        &'a self,
    ) -> JobFuture<'a, Result<BTreeMap<String, FailedProbe>, moss_catalog::Error>> {
        Box::pin(async move {
            let failed = scan::failed_probes(&self.store).await?;
            Ok(failed
                .into_iter()
                .map(|(file_id, probe)| {
                    (
                        file_id,
                        FailedProbe {
                            version: probe.version,
                            error: probe.error,
                            task_id: probe.task_id,
                            attempts: probe.attempts,
                            at: probe.at,
                        },
                    )
                })
                .collect())
        })
    }
}

/// Renders a scan's probe failures and a metadata job's errors.
pub struct Results {
    store: Arc<tasks::Store>,
}

impl Results {
    /// A renderer over the task store.
    pub fn new(store: Arc<tasks::Store>) -> Results {
        Results { store }
    }
}

/// The metadata job result the API returns.
#[derive(Debug, Clone, Default, Serialize)]
pub struct MetadataResultJson {
    /// Titles that matched.
    pub matched: i64,
    /// Titles no provider matched.
    pub unmatched: i64,
    /// Titles left alone.
    pub skipped: i64,
    /// Titles the feed named.
    #[serde(skip_serializing_if = "is_zero")]
    pub changed: i64,
    /// Failed tasks.
    pub failed: i64,
    /// Their messages.
    pub errors: Vec<String>,
    /// How many failed in total.
    pub errors_total: i64,
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

impl Results {
    async fn metadata_result(&self, job: &Job) -> tasks::Result<MetadataResultJson> {
        let counts: moss_metadata::Counts = match &job.result {
            Some(value) => serde_json::from_str(value.get()).unwrap_or_default(),
            None => moss_metadata::Counts::default(),
        };
        let mut out = MetadataResultJson {
            matched: counts.matched,
            unmatched: counts.unmatched,
            skipped: counts.skipped,
            changed: counts.changed,
            failed: job.tasks_failed,
            errors: Vec::new(),
            errors_total: job.tasks_failed,
        };
        if job.tasks_failed > 0 {
            let failed = self
                .store
                .job_tasks(&job.id, TaskState::Failed, 100)
                .await?;
            for task in failed {
                out.errors.push(task.last_error);
            }
        }
        Ok(out)
    }
}

impl JobResults for Results {
    fn render<'a>(
        &'a self,
        job: &'a Job,
    ) -> JobFuture<'a, std::result::Result<Option<RawJson>, tasks::Error>> {
        Box::pin(async move {
            // A job that never started has no result yet (Go's `started` check).
            let started = !job.started_at.is_zero() || !job.state.active();
            if !started {
                return Ok(None);
            }
            match job.kind.as_str() {
                scan::JOB_KIND => {
                    let result = scan::job_result(&self.store, job)
                        .await
                        .map_err(|e| tasks::Error::Message(e.to_string()))?;
                    Ok(Some(tasks::to_raw(&result)))
                }
                moss_metadata::JOB_KIND => {
                    let result = self.metadata_result(job).await?;
                    Ok(Some(tasks::to_raw(&result)))
                }
                _ => Ok(None),
            }
        })
    }
}
