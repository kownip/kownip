//! Whether a file's source can be read now, for the playback start (see
//! [`start::Sources`]). A file on disk always can; an on-demand file (a
//! marker) asks the opener whether its download engine and client are still
//! set up.

use std::sync::Arc;

use async_trait::async_trait;

use crate::start;
use moss_catalog::VideoFile;
use moss_vodengine::storage::stream::{self, Marker, Opener, Unavailable};

/// Checks markers through the app's opener.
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
    async fn check(&self, file: &VideoFile) -> Result<(), Unavailable> {
        if !stream::is_marker(&file.rel_path) {
            return Ok(());
        }
        // A marker that cannot be found or read is not a fact about its
        // source: the probe or the play reports it as the file's error.
        let library = match self.store.get_library(&file.library_id).await {
            Ok(library) => library,
            Err(e) => {
                tracing::warn!(file = %file.id, error = %e, "start: cannot look up the file's library");
                return Ok(());
            }
        };
        let Some(path) =
            moss_vodengine::storage::local::file_path(&library.root_path, &file.rel_path)
        else {
            return Ok(());
        };
        let Ok(text) = tokio::fs::read_to_string(&path).await else {
            return Ok(());
        };
        let Ok(marker) = serde_json::from_str::<Marker>(&text) else {
            return Ok(());
        };
        stream::check(&marker, self.opener.as_ref()).await
    }
}
