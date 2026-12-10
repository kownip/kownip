//! The changes feeds: what moved at the provider since a date. Port of
//! `internal/catalog/metadata/tmdb/changes.go`.

use std::collections::BTreeMap;

use crate::metadata::{Error, Result};
use moss_platform::timestamp::{Duration, Timestamp, DAY};

use super::{date_only, Client};

/// The longest range TMDB's changes endpoints accept (14 days).
pub const CHANGES_WINDOW: Duration = Duration(14 * DAY.0);

/// Bounds a feed read; far more than a two-week change list of TMDB ever holds
/// for one call.
pub const MAX_CHANGE_PAGES: i32 = 500;

impl Client {
    /// How far back the feed reaches.
    pub fn changes_window(&self) -> Duration {
        CHANGES_WINDOW
    }

    /// `/movie/changes`.
    pub async fn movie_changes(&self, since: Timestamp, until: Timestamp) -> Result<Vec<String>> {
        self.changes("/movie/changes", since, until).await
    }

    /// `/tv/changes`.
    pub async fn series_changes(&self, since: Timestamp, until: Timestamp) -> Result<Vec<String>> {
        self.changes("/tv/changes", since, until).await
    }

    pub(crate) async fn changes(
        &self,
        path: &str,
        since: Timestamp,
        until: Timestamp,
    ) -> Result<Vec<String>> {
        let mut since = since;
        let earliest = until.sub(CHANGES_WINDOW);
        if since.0 < earliest.0 {
            since = earliest;
        }
        let mut ids = Vec::new();
        for page in 1..=MAX_CHANGE_PAGES {
            let mut values = BTreeMap::new();
            values.insert("start_date".to_string(), date_only(since));
            values.insert("end_date".to_string(), date_only(until));
            values.insert("page".to_string(), page.to_string());
            let body = self.get(path, values).await?;
            let parsed: ChangesResponse = serde_json::from_slice(&body)
                .map_err(|e| Error::Message(format!("tmdb: decode {path}: {e}")))?;
            for item in &parsed.results {
                ids.push(item.id.to_string());
            }
            if page >= parsed.total_pages {
                break;
            }
        }
        Ok(ids)
    }
}

#[derive(Debug, Default, serde::Deserialize)]
struct ChangesResponse {
    #[serde(default)]
    results: Vec<ChangedItem>,
    #[serde(default)]
    total_pages: i32,
}

#[derive(Debug, Default, serde::Deserialize)]
struct ChangedItem {
    #[serde(default)]
    id: i64,
}
