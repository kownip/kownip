//! What a room needs from the rest of moss: access checks and the catalog.

use std::sync::Arc;

use async_trait::async_trait;

use super::room::SuggestReason;
use moss_platform::timestamp::Timestamp;

/// A playable file of an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemFile {
    /// The item.
    pub item_id: String,
    /// The file to play.
    pub file_id: String,
    /// The file's length in ms.
    pub duration_ms: i64,
}

/// A title a room plays when its queue is empty, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// The title's file.
    pub file: ItemFile,
    /// Why it is suggested.
    pub reason: SuggestReason,
}

/// What [`Deps::suggest`] is asked.
#[derive(Debug, Clone, Copy)]
pub struct SuggestAsk<'a> {
    /// The title the room plays now.
    pub current: &'a str,
    /// The host's account id: the suggestion is for them.
    pub host: &'a str,
    /// Titles that must not be suggested, such as the queued ones.
    pub exclude: &'a [String],
    /// The titles the room played, the latest first.
    pub history: &'a [String],
    /// The most titles to return.
    pub limit: usize,
}

/// The wall clock, as epoch milliseconds. Tests give it a clock of their own.
pub type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// The services a room asks for.
#[async_trait]
pub trait Deps: Send + Sync {
    /// Whether `user_id` may stream `item_id` through their own grants.
    async fn own_access(&self, user_id: &str, item_id: &str) -> bool;

    /// The file to play for an item (`file_id` picks one, else the default)
    /// with its duration; `None` when there is none.
    async fn item_file(&self, item_id: &str, file_id: Option<&str>) -> Option<ItemFile>;

    /// Whether the item's library allows Watch Together sharing.
    async fn shareable(&self, item_id: &str) -> bool;

    /// What plays after `ask.current`: up to `ask.limit` titles, the first is
    /// the next to play. The steps below run in order, each adds titles until
    /// the list is full; every step skips the current title, titles in
    /// `ask.exclude` or already in the list, titles the host finished and
    /// titles the host cannot stream:
    /// 1. the next episode, or for a movie the next movie of its collection;
    /// 2. the first title of the host's Continue Watching;
    /// 3. the next episode of a show in `ask.history`;
    /// 4. the latest title added to the library of the current title;
    /// 5. a title that shares a genre with the current title;
    /// 6. the latest title added to any library the host can see;
    /// 7. a title picked at random.
    async fn suggest(&self, ask: &SuggestAsk<'_>) -> Vec<Suggestion>;
}

/// A scriptable [`Deps`] for tests.
#[cfg(any(test, feature = "testing"))]
pub mod fake {
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;

    use super::*;

    /// Everyone has access and every item has a ten-minute file unless told
    /// otherwise.
    #[derive(Default)]
    pub struct FakeDeps {
        denied: Mutex<HashSet<(String, String)>>,
        files: Mutex<HashMap<String, ItemFile>>,
        next: Mutex<HashMap<String, ItemFile>>,
        unshareable: Mutex<HashSet<String>>,
        suggestions: Mutex<HashMap<String, Vec<Suggestion>>>,
    }

    impl FakeDeps {
        /// Takes `user`'s access to `item` away.
        pub fn deny(&self, user: &str, item: &str) {
            self.denied
                .lock()
                .expect("lock")
                .insert((user.into(), item.into()));
        }

        /// Turns sharing of `item` off.
        pub fn forbid_sharing(&self, item: &str) {
            self.unshareable.lock().expect("lock").insert(item.into());
        }

        /// Sets the episode that follows `item`.
        pub fn set_next(&self, item: &str, next: ItemFile) {
            self.next.lock().expect("lock").insert(item.into(), next);
        }

        /// Sets what is suggested after `item`, instead of its next episode.
        pub fn set_suggestions(&self, item: &str, list: Vec<(ItemFile, SuggestReason)>) {
            let list = list
                .into_iter()
                .map(|(file, reason)| Suggestion { file, reason })
                .collect();
            self.suggestions
                .lock()
                .expect("lock")
                .insert(item.into(), list);
        }

        /// Sets the file of `item`.
        pub fn set_file(&self, item: &str, file: ItemFile) {
            self.files.lock().expect("lock").insert(item.into(), file);
        }
    }

    #[async_trait]
    impl Deps for FakeDeps {
        async fn own_access(&self, user_id: &str, item_id: &str) -> bool {
            !self
                .denied
                .lock()
                .expect("lock")
                .contains(&(user_id.to_string(), item_id.to_string()))
        }

        async fn item_file(&self, item_id: &str, file_id: Option<&str>) -> Option<ItemFile> {
            if let Some(f) = self.files.lock().expect("lock").get(item_id) {
                return Some(f.clone());
            }
            if item_id.starts_with("missing") {
                return None;
            }
            Some(ItemFile {
                item_id: item_id.into(),
                file_id: file_id.unwrap_or("file").into(),
                duration_ms: 600_000,
            })
        }

        async fn shareable(&self, item_id: &str) -> bool {
            !self.unshareable.lock().expect("lock").contains(item_id)
        }

        async fn suggest(&self, ask: &SuggestAsk<'_>) -> Vec<Suggestion> {
            let found = match self.suggestions.lock().expect("lock").get(ask.current) {
                Some(list) => list.clone(),
                None => self
                    .next
                    .lock()
                    .expect("lock")
                    .get(ask.current)
                    .map(|file| Suggestion {
                        file: file.clone(),
                        reason: SuggestReason::NextEpisode,
                    })
                    .into_iter()
                    .collect(),
            };
            found
                .into_iter()
                .filter(|s| s.file.item_id != ask.current && !ask.exclude.contains(&s.file.item_id))
                .take(ask.limit)
                .collect()
        }
    }
}
