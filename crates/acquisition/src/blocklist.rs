//! The blocklist: releases that failed and must not be grabbed again.

use moss_download::indexer::page_url;
use moss_platform::db::{self, Db, Row};
use moss_platform::timestamp::Timestamp;
use moss_release::{Blocked, Protocol};

use super::grab::protocol_key;

/// One entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockEntry {
    /// The id.
    pub id: String,
    /// The release name.
    pub release_title: String,
    /// The torrent info hash.
    pub info_hash: Option<String>,
    /// `usenet` or `torrent`.
    pub protocol: String,
    /// The indexer that listed it.
    pub indexer_id: Option<String>,
    /// The release's page on its indexer, an http or https URL; `None` when
    /// the indexer gave none, or for an entry from before entries kept it.
    pub info_url: Option<String>,
    /// The grab that failed; `None` for an entry added by hand.
    pub grab_id: Option<String>,
    /// Why it is blocked.
    pub reason: String,
    /// When it was added.
    pub created_at: Timestamp,
}

impl BlockEntry {
    /// The entry as the decision engine takes it.
    pub fn blocked(&self) -> Blocked {
        Blocked {
            title: self.release_title.clone(),
            info_hash: self.info_hash.clone(),
        }
    }
}

/// Keeps the blocklist.
#[derive(Clone)]
pub struct Blocklist {
    db: Db,
}

fn scan(row: &Row) -> Result<BlockEntry, db::Error> {
    Ok(BlockEntry {
        id: row.get("id")?,
        release_title: row.get("release_title")?,
        info_hash: row.get("info_hash")?,
        protocol: row.get("protocol")?,
        indexer_id: row.get("indexer_id")?,
        info_url: row.get("info_url")?,
        grab_id: row.get("grab_id")?,
        reason: row.get("reason")?,
        created_at: Timestamp(row.get("created_at")?),
    })
}

const INSERT: &str = "INSERT INTO blocklist (id, release_title, info_hash, protocol, indexer_id, \
                      info_url, grab_id, reason, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)";

#[allow(clippy::too_many_arguments)]
fn new_entry(
    release_title: &str,
    info_hash: Option<&str>,
    protocol: Protocol,
    indexer_id: Option<&str>,
    info_url: Option<&str>,
    grab_id: Option<&str>,
    reason: &str,
    now: Timestamp,
) -> BlockEntry {
    BlockEntry {
        id: moss_catalog::new_id(),
        release_title: release_title.to_string(),
        info_hash: info_hash.map(str::to_ascii_lowercase),
        protocol: protocol_key(protocol).to_string(),
        indexer_id: indexer_id.map(str::to_string),
        info_url: info_url.and_then(page_url),
        grab_id: grab_id.map(str::to_string),
        reason: reason.to_string(),
        created_at: now,
    }
}

fn bind_entry(query: db::Query, entry: &BlockEntry) -> db::Query {
    query
        .bind(entry.id.as_str())
        .bind(entry.release_title.as_str())
        .bind(entry.info_hash.clone())
        .bind(entry.protocol.as_str())
        .bind(entry.indexer_id.clone())
        .bind(entry.info_url.clone())
        .bind(entry.grab_id.clone())
        .bind(entry.reason.as_str())
        .bind(entry.created_at.0)
}

impl Blocklist {
    /// A blocklist over `db`.
    pub fn new(db: Db) -> Blocklist {
        Blocklist { db }
    }

    /// Adds an entry and returns it. `info_url` is the release's page on
    /// its indexer (a failed grab's own); one that is not http or https is
    /// stored as NULL.
    #[allow(clippy::too_many_arguments)]
    pub async fn add(
        &self,
        release_title: &str,
        info_hash: Option<&str>,
        protocol: Protocol,
        indexer_id: Option<&str>,
        info_url: Option<&str>,
        grab_id: Option<&str>,
        reason: &str,
        now: Timestamp,
    ) -> Result<BlockEntry, db::Error> {
        let entry = new_entry(
            release_title,
            info_hash,
            protocol,
            indexer_id,
            info_url,
            grab_id,
            reason,
            now,
        );
        bind_entry(self.db.query(INSERT), &entry)
            .execute(&self.db)
            .await?;
        Ok(entry)
    }

    /// [`Blocklist::add`] inside `tx`.
    #[allow(clippy::too_many_arguments)]
    pub async fn add_tx(
        tx: &mut db::Tx,
        release_title: &str,
        info_hash: Option<&str>,
        protocol: Protocol,
        indexer_id: Option<&str>,
        info_url: Option<&str>,
        grab_id: Option<&str>,
        reason: &str,
        now: Timestamp,
    ) -> Result<BlockEntry, db::Error> {
        let entry = new_entry(
            release_title,
            info_hash,
            protocol,
            indexer_id,
            info_url,
            grab_id,
            reason,
            now,
        );
        bind_entry(tx.query(INSERT), &entry).execute_tx(tx).await?;
        Ok(entry)
    }

    /// Every entry, newest first.
    pub async fn list(&self) -> Result<Vec<BlockEntry>, db::Error> {
        let rows = self
            .db
            .query(
                "SELECT id, release_title, info_hash, protocol, indexer_id, info_url, grab_id, \
                 reason, created_at FROM blocklist ORDER BY created_at DESC, id",
            )
            .fetch_all(&self.db)
            .await?;
        rows.iter().map(scan).collect()
    }

    /// Every entry as the decision engine takes them.
    pub async fn blocked(&self) -> Result<Vec<Blocked>, db::Error> {
        Ok(self.list().await?.iter().map(BlockEntry::blocked).collect())
    }

    /// Removes an entry; `false` when there was none.
    pub async fn remove(&self, id: &str) -> Result<bool, db::Error> {
        let n = self
            .db
            .query("DELETE FROM blocklist WHERE id = ?")
            .bind(id)
            .execute(&self.db)
            .await?;
        Ok(n > 0)
    }

    /// Removes the entries `ids` names in one statement, and returns the ids
    /// of those that were there. An id with no entry is skipped.
    pub async fn remove_many(&self, ids: &[String]) -> Result<Vec<String>, db::Error> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let sql = format!(
            "DELETE FROM blocklist WHERE id IN ({}) RETURNING id",
            vec!["?"; ids.len()].join(", ")
        );
        let mut query = self.db.query(&sql);
        for id in ids {
            query = query.bind(id.as_str());
        }
        let rows = query.fetch_all(&self.db).await?;
        let mut removed = Vec::with_capacity(rows.len());
        for row in &rows {
            removed.push(row.get::<String>("id")?);
        }
        Ok(removed)
    }
}
