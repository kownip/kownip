//! Stores and serves per-user watch progress: the resume position of an item,
//! whether it has been watched, and the continue-watching list. Port of
//! `internal/playback/progress`.

pub mod http;
pub mod items;
pub mod resume;
pub mod row;
pub mod series;
pub mod store;
pub mod thresholds;

use crate::platform::db;
use crate::timestamp::Timestamp;

pub use resume::ResumeLookup;
pub use store::Store;
pub use thresholds::{Thresholds, DEFAULT_RESUME_MAX_PERCENT};

#[cfg(test)]
pub(crate) mod testenv;

/// Only movies are served through HTTP today; episodes use the same table.
pub const KIND_MOVIE: &str = "movie";
/// The episode owner kind.
pub const KIND_EPISODE: &str = "episode";

/// Why a progress operation failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No progress is stored for an item.
    #[error("progress not found")]
    NotFound,
    /// The database failed.
    #[error(transparent)]
    Db(#[from] db::Error),
}

/// The result of a progress operation.
pub type Result<T> = std::result::Result<T, Error>;

/// One stored progress row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    /// The user the progress belongs to.
    pub user_id: String,
    /// "movie" or "episode".
    pub owner_kind: String,
    /// The item id.
    pub owner_id: String,
    /// The file the position was reached in, if known.
    pub video_file_id: String,
    /// The resume position.
    pub position_ms: i64,
    /// The item's duration.
    pub duration_ms: i64,
    /// Whether the item counts as watched.
    pub watched: bool,
    /// When the row was last written.
    pub updated_at: Timestamp,
}
