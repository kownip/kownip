//! The dashboard's recently watched section: the newest saved positions of
//! every user, each with the user's name and the item it belongs to. The app
//! composition reads them from the progress store and the catalog.

use serde::Serialize;

use moss_platform::timestamp::Timestamp;

use super::http::BoxFuture;
use crate::streams::{Item, User};

/// Reads the newest watches, newest first.
pub trait Source: Send + Sync {
    /// Up to `limit` watches. An entry whose item or user is gone is left out.
    fn recent(&self, limit: usize) -> BoxFuture<'_, Result<Vec<Watch>, String>>;
}

/// One user's last playback of one item.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Watch {
    /// Who watched.
    pub user: User,
    /// What they watched, as the streams section names it.
    pub item: Item,
    /// Where they stopped.
    pub position_ms: i64,
    /// The item's duration; omitted when unknown.
    #[serde(skip_serializing_if = "is_zero")]
    pub duration_ms: i64,
    /// Whether the item counts as watched.
    pub watched: bool,
    /// When the position was last saved.
    pub updated_at: Timestamp,
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}
