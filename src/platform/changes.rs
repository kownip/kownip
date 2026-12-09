//! What changed in the database, announced after the commit.
//!
//! A write records a [`Change`] (a kind, an id and who may hear of it) on its
//! transaction ([`crate::platform::db::Tx::announce`]); the commit publishes
//! every change of the transaction as one batch on the [`Bus`]. A rolled back
//! or dropped transaction publishes nothing, so a listener only ever hears of
//! committed rows. A single statement outside a transaction publishes with
//! [`crate::platform::db::Db::announce`] after it succeeded.
//!
//! A change carries ids only, never the row: a listener reads what it needs.
//! The client event stream (`GET /api/v1/events`) is one listener; it decides
//! per recipient what each one may hear ([`Audience::reaches`]).

use std::sync::Arc;

use serde::Serialize;
use tokio::sync::broadcast;

/// How many batches a listener may fall behind before it loses them. A
/// listener that falls further behind gets
/// [`broadcast::error::RecvError::Lagged`] and must assume that anything
/// changed (the event stream sends `reset`). The ring is shared by every
/// listener, so memory stays bounded however slow one of them is.
pub const BACKLOG: usize = 256;

/// What changed. The name is the `kind` of a `change` event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A job: made, a state or progress change, deleted. Its tasks count
    /// as the job.
    Job,
    /// A grab (a download on its way, in the queue or in the history): made,
    /// a state change, a new target or request, a missed client poll.
    Grab,
    /// A request: made, a state, scope or search change.
    Request,
}

impl Kind {
    /// The wire name.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Job => "job",
            Kind::Grab => "grab",
            Kind::Request => "request",
        }
    }
}

/// Who may hear of a change.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Audience {
    /// Administrators only.
    Admins,
    /// Administrators and the user who owns the row.
    Owner(String),
}

impl Audience {
    /// Whether a user (`user_id`, administrator or not) may hear of it.
    pub fn reaches(&self, user_id: &str, is_admin: bool) -> bool {
        is_admin
            || match self {
                Audience::Admins => false,
                Audience::Owner(owner) => owner == user_id,
            }
    }
}

/// One changed row.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Change {
    /// What it is.
    pub kind: Kind,
    /// Its id.
    pub id: String,
    /// Who may hear of it.
    pub audience: Audience,
}

impl Change {
    /// A job; administrators only.
    pub fn job(id: impl Into<String>) -> Change {
        Change {
            kind: Kind::Job,
            id: id.into(),
            audience: Audience::Admins,
        }
    }

    /// A grab; administrators only.
    pub fn grab(id: impl Into<String>) -> Change {
        Change {
            kind: Kind::Grab,
            id: id.into(),
            audience: Audience::Admins,
        }
    }

    /// A request of `user_id`; administrators and that user.
    pub fn request(id: impl Into<String>, user_id: impl Into<String>) -> Change {
        Change {
            kind: Kind::Request,
            id: id.into(),
            audience: Audience::Owner(user_id.into()),
        }
    }
}

/// The changes of one commit, each once, in the order first recorded.
pub type Batch = Arc<[Change]>;

/// Where commits publish their changes. Clones share one channel.
#[derive(Clone)]
pub struct Bus {
    tx: broadcast::Sender<Batch>,
}

impl Default for Bus {
    fn default() -> Bus {
        Bus::new()
    }
}

impl Bus {
    /// A bus with room for [`BACKLOG`] batches per listener.
    pub fn new() -> Bus {
        Bus::with_backlog(BACKLOG)
    }

    /// A bus with room for `backlog` batches per listener; tests use a small
    /// one to overflow a listener.
    pub fn with_backlog(backlog: usize) -> Bus {
        Bus {
            tx: broadcast::channel(backlog.max(1)).0,
        }
    }

    /// Hears every batch published from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<Batch> {
        self.tx.subscribe()
    }

    /// Publishes `changes` as one batch, each change once. Nothing to
    /// publish, or no listener, is not an error.
    pub fn publish(&self, changes: Vec<Change>) {
        let batch = dedup(changes);
        if batch.is_empty() {
            return;
        }
        let _ = self.tx.send(batch.into());
    }
}

impl std::fmt::Debug for Bus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bus")
            .field("listeners", &self.tx.receiver_count())
            .finish()
    }
}

/// `changes` with every repeat dropped, first places kept.
fn dedup(changes: Vec<Change>) -> Vec<Change> {
    let mut seen = std::collections::HashSet::with_capacity(changes.len());
    changes
        .into_iter()
        .filter(|c| seen.insert(c.clone()))
        .collect()
}

#[cfg(test)]
mod tests;
