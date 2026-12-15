//! Pending RP-Initiated Logout confirmations. An app sends the user to
//! `/oidc/end-session` without proof of who it means, so the user is asked
//! before the session ends. The pending request waits here, in memory: it is
//! short lived, and a restart only asks the app to try again.

use std::collections::HashMap;
use std::sync::Mutex;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;

use crate::users;

/// How long a pending logout waits for the user, in milliseconds.
pub const TTL_MS: i64 = 10 * 60 * 1000;
/// The most pending logouts held at once.
pub const MAX_PENDING: usize = 10_000;
/// The most pending logouts of one user. One more replaces that user's
/// oldest, so one user cannot fill the table and block everyone's sign-out.
pub const MAX_PENDING_PER_USER: usize = 8;

/// A logout waiting for the user's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    /// The user whose session would end.
    pub user_id: String,
    /// The app that asked, when it is known.
    pub client_id: Option<String>,
    /// Where the browser goes afterwards.
    pub destination: String,
}

/// There are too many pending logouts.
#[derive(Debug, thiserror::Error)]
pub enum LogoutError {
    /// The table is full.
    #[error("too many pending logouts")]
    Full,
}

/// The pending logouts.
pub struct Logouts {
    now: users::Clock,
    entries: Mutex<HashMap<String, (i64, Pending)>>,
}

impl Logouts {
    /// An empty table that reads time from `now`.
    pub fn new(now: users::Clock) -> Logouts {
        Logouts {
            now,
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn table(&self) -> std::sync::MutexGuard<'_, HashMap<String, (i64, Pending)>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Stores `pending` and returns its id. Fails when the table is full.
    pub fn create(&self, pending: Pending) -> Result<String, LogoutError> {
        let id = URL_SAFE_NO_PAD.encode(moss_platform::random::bytes::<32>());
        let now = (self.now)().0;
        let mut table = self.table();
        let mut own: Vec<(i64, String)> = table
            .iter()
            .filter(|(_, (expires, p))| *expires > now && p.user_id == pending.user_id)
            .map(|(id, (expires, _))| (*expires, id.clone()))
            .collect();
        if own.len() >= MAX_PENDING_PER_USER {
            own.sort();
            let excess = own.len() + 1 - MAX_PENDING_PER_USER;
            for (_, id) in own.into_iter().take(excess) {
                table.remove(&id);
            }
        }
        if table.len() >= MAX_PENDING {
            table.retain(|_, (expires, _)| *expires > now);
        }
        if table.len() >= MAX_PENDING {
            return Err(LogoutError::Full);
        }
        table.insert(id.clone(), (now + TTL_MS, pending));
        Ok(id)
    }

    /// The pending logout `id` of `user_id`. Another user's, an expired one
    /// and an unknown one all give `None`.
    pub fn get(&self, id: &str, user_id: &str) -> Option<Pending> {
        let now = (self.now)().0;
        let table = self.table();
        let (expires, pending) = table.get(id)?;
        (*expires > now && pending.user_id == user_id).then(|| pending.clone())
    }

    /// Like [`Logouts::get`], and removes the entry: it works once.
    pub fn take(&self, id: &str, user_id: &str) -> Option<Pending> {
        let now = (self.now)().0;
        let mut table = self.table();
        let (expires, pending) = table.get(id)?;
        if *expires <= now || pending.user_id != user_id {
            return None;
        }
        table.remove(id).map(|(_, pending)| pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moss_platform::timestamp::Timestamp;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;

    fn pending(user: &str) -> Pending {
        Pending {
            user_id: user.to_string(),
            client_id: None,
            destination: "/".to_string(),
        }
    }

    /// One user holds at most [`MAX_PENDING_PER_USER`] logouts: one more
    /// replaces that user's oldest and takes nothing from another user.
    #[test]
    fn one_user_cannot_fill_the_table() {
        let clock = Arc::new(AtomicI64::new(1_000));
        let now = Arc::clone(&clock);
        let logouts = Logouts::new(Arc::new(move || {
            Timestamp(now.fetch_add(1, Ordering::SeqCst))
        }));
        let other = logouts.create(pending("bob")).unwrap();
        let ids: Vec<String> = (0..MAX_PENDING_PER_USER + 3)
            .map(|_| logouts.create(pending("alice")).unwrap())
            .collect();
        let kept = ids
            .iter()
            .filter(|id| logouts.get(id, "alice").is_some())
            .count();
        assert_eq!(kept, MAX_PENDING_PER_USER);
        assert!(logouts.get(&ids[0], "alice").is_none(), "the oldest went");
        assert!(logouts.get(ids.last().unwrap(), "alice").is_some());
        assert!(logouts.get(&other, "bob").is_some());
    }
}
