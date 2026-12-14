//! Whether a file's source can be read now, for the playback start (see
//! [`start::Sources`]). A file on disk always can; an on-demand file (one with
//! a `stream_sources` row) asks the opener whether its download engine and
//! client are still set up and its post list can be read.

use std::sync::Arc;

use async_trait::async_trait;

use crate::start;
use moss_catalog::VideoFile;
use moss_vodengine::storage::stream::{self, CheckError, Opener};

/// Checks on-demand files through the app's opener.
pub struct StreamSources {
    store: Arc<moss_catalog::Store>,
    opener: Option<Arc<dyn Opener>>,
}

impl StreamSources {
    /// Checks the files of `store`'s libraries; with no opener an on-demand
    /// file's engine is stopped.
    pub fn new(store: Arc<moss_catalog::Store>) -> StreamSources {
        StreamSources {
            store,
            opener: None,
        }
    }

    /// Checks with `opener`.
    pub fn with_opener(mut self, opener: Arc<dyn Opener>) -> StreamSources {
        self.opener = Some(opener);
        self
    }
}

#[async_trait]
impl start::Sources for StreamSources {
    async fn check(&self, file: &VideoFile) -> Result<(), CheckError> {
        // A row that cannot be read falls through to open or probe, which
        // report it.
        let found = moss_vodengine::storage::stream_sources::get(self.store.db(), &file.id).await;
        let stream = match found {
            Ok(Some(stream)) => stream,
            Ok(None) => return Ok(()),
            Err(e) => {
                tracing::warn!(file = %file.id, error = %e, "start: cannot read the file's stream source");
                return Ok(());
            }
        };
        stream::check(&stream, self.opener.as_ref()).await
    }
}
