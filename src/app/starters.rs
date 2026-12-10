//! The starters of admin's jobs API over the feature crates' own starters.
//! moss-admin sits below moss-search and moss-files, so the trait impls live
//! here, where both sides are in view.

#[cfg(test)]
mod tests;

use std::sync::Arc;

use moss_admin::jobsapi::{JobFuture, ReindexStarter, StrmStarter};
use moss_platform::tasks::{self, Job};

/// Starts a search index rebuild.
pub struct Reindex(pub Arc<moss_search::tasks::Starter>);

impl ReindexStarter for Reindex {
    fn start<'a>(
        &'a self,
        created_by: &'a str,
    ) -> JobFuture<'a, moss_catalog::Result<(Job, bool)>> {
        Box::pin(self.0.start(created_by))
    }
}

/// Starts a `.strm` export pass.
pub struct Strm(pub moss_files::jobs::strm::Starter);

impl StrmStarter for Strm {
    fn start<'a>(
        &'a self,
        created_by: &'a str,
    ) -> JobFuture<'a, tasks::Result<Option<(Job, bool)>>> {
        Box::pin(self.0.start(created_by))
    }
}
