//! What a room needs from the rest of moss: access checks and the catalog.

use std::sync::Arc;

use async_trait::async_trait;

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

    /// The next episode after `item_id` in series order.
    async fn next_item(&self, item_id: &str) -> Option<ItemFile>;

    /// Whether the item's library allows Lounge Room sharing.
    async fn shareable(&self, item_id: &str) -> bool;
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

        async fn next_item(&self, item_id: &str) -> Option<ItemFile> {
            self.next.lock().expect("lock").get(item_id).cloned()
        }

        async fn shareable(&self, item_id: &str) -> bool {
            !self.unshareable.lock().expect("lock").contains(item_id)
        }
    }
}
