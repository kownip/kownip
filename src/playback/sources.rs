//! Whether a file's source can be read now, for the playback start (see
//! [`start::Sources`]). A file on disk always can; an on-demand file (a
//! marker) asks the opener whether its download engine and client are still
//! set up.

use std::sync::Arc;

use async_trait::async_trait;

use crate::catalog::{self, VideoFile};
use crate::playback::start;
use crate::storage::stream::{self, Marker, Opener, Unavailable};

/// Checks markers through an opener (the process's one unless given).
pub struct StreamSources {
    store: Arc<catalog::Store>,
    opener: Option<Arc<dyn Opener>>,
}

impl StreamSources {
    /// Checks the files of `store`'s libraries with the process's opener.
    pub fn new(store: Arc<catalog::Store>) -> StreamSources {
        StreamSources {
            store,
            opener: None,
        }
    }

    /// Checks with `opener` instead of the process's one (tests).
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
        let Some(path) = crate::storage::local::file_path(&library.root_path, &file.rel_path)
        else {
            return Ok(());
        };
        let Ok(text) = tokio::fs::read_to_string(&path).await else {
            return Ok(());
        };
        let Ok(marker) = serde_json::from_str::<Marker>(&text) else {
            return Ok(());
        };
        match &self.opener {
            Some(opener) => opener.check(&marker).await,
            None => stream::check(&marker).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::sync::Mutex;

    use super::*;
    use crate::catalog::{Library, KIND_MOVIES};
    use crate::platform::db::dbtest;
    use crate::playback::start::Sources as _;
    use crate::storage::stream::{OpenError, Stream};

    /// Answers each check with `answer` and counts the checks.
    #[derive(Default)]
    struct Answer {
        answer: Option<Unavailable>,
        checks: Mutex<usize>,
    }

    #[async_trait]
    impl Opener for Answer {
        async fn check(&self, _marker: &Marker) -> Result<(), Unavailable> {
            *self.checks.lock().unwrap() += 1;
            self.answer.map_or(Ok(()), Err)
        }

        fn open(
            &self,
            _marker: &Marker,
        ) -> Result<(Pin<Box<dyn Stream>>, tokio::runtime::Handle), OpenError> {
            unreachable!("a check never opens")
        }
    }

    struct Env {
        _db: dbtest::TestDb,
        store: Arc<catalog::Store>,
        library: Library,
        root: tempfile::TempDir,
    }

    async fn env() -> Env {
        let db = dbtest::open_test_db().await;
        let store = Arc::new(catalog::Store::new(db.db().clone()));
        let root = tempfile::tempdir().unwrap();
        let mut library = Library {
            name: "Films".into(),
            kind: KIND_MOVIES.into(),
            root_path: root.path().to_str().unwrap().into(),
            ..Library::default()
        };
        store.create_library(&mut library).await.unwrap();
        Env {
            _db: db,
            store,
            library,
            root,
        }
    }

    impl Env {
        fn file(&self, rel: &str, body: Option<&str>) -> VideoFile {
            if let Some(body) = body {
                std::fs::write(self.root.path().join(rel), body).unwrap();
            }
            VideoFile {
                id: "f1".into(),
                library_id: self.library.id.clone(),
                rel_path: rel.into(),
                ..VideoFile::default()
            }
        }

        async fn check(&self, file: &VideoFile, opener: Arc<Answer>) -> Result<(), Unavailable> {
            StreamSources::new(Arc::clone(&self.store))
                .with_opener(opener)
                .check(file)
                .await
        }
    }

    fn marker() -> String {
        serde_json::to_string(&Marker::Usenet {
            server: "news.example:563:u".into(),
            layout: "AAAA".into(),
            size: 10,
            name: "Film (2000).mkv".into(),
            job: None,
        })
        .unwrap()
    }

    #[tokio::test]
    async fn a_marker_answers_its_opener_check() {
        let env = env().await;
        let rel = format!("Film (2000){}", stream::MARKER_EXTENSION);
        let file = env.file(&rel, Some(&marker()));
        for why in [
            Unavailable::EngineStopped,
            Unavailable::ProviderRemoved,
            Unavailable::TorrentRemoved,
            Unavailable::ProviderUnreachable,
        ] {
            let opener = Arc::new(Answer {
                answer: Some(why),
                ..Answer::default()
            });
            assert_eq!(env.check(&file, opener).await, Err(why));
        }
        assert_eq!(env.check(&file, Arc::new(Answer::default())).await, Ok(()));
    }

    #[tokio::test]
    async fn files_on_disk_and_unreadable_markers_pass_without_a_check() {
        let env = env().await;
        let missing = format!("Gone (2000){}", stream::MARKER_EXTENSION);
        let bad = format!("Bad (2000){}", stream::MARKER_EXTENSION);
        for file in [
            env.file("Film (2000).mkv", Some("xx")),
            env.file(&missing, None),
            env.file(&bad, Some("not json")),
        ] {
            let opener = Arc::new(Answer {
                answer: Some(Unavailable::ProviderRemoved),
                ..Answer::default()
            });
            assert_eq!(
                env.check(&file, opener.clone()).await,
                Ok(()),
                "{}",
                file.rel_path
            );
            assert_eq!(*opener.checks.lock().unwrap(), 0, "{}", file.rel_path);
        }
    }
}
