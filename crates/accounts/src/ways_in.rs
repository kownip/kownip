//! The ways a user can sign in (a password, passkeys, linked outside
//! accounts), and the one rule that keeps them: **no change may leave the
//! server without an enabled administrator who can sign in, nor take the last
//! way in from the person who makes it.**
//!
//! Two kinds of change can break the rule: one of the sign-in settings (the
//! methods, the public URL) and one of what a user holds (a password, a
//! passkey, a link, the admin flag). Each is harmless alone and locks people
//! out together, so both are judged by the same code, on the state after the
//! change, and one at a time:
//!
//! * [`Ways`] holds the lock and what the settings leave open ([`Open`]).
//!   [`Ways::hold`] gives the [`Held`] that every check asks for, and the
//!   caller keeps it until the change is written and in effect.
//! * [`Held::ways_in`] counts the ways that work, not the ones that are
//!   stored: a password while passwords are off, a passkey made for another
//!   host name and a link to a turned-off provider sign nobody in.
//!
//! A one-time sign-in code and a device sign-in do not count: both need
//! someone who is signed in already. A link counts while its provider is on
//! and the public URL is set. After a move to another address the provider
//! must be told the new one, which is done at the provider, not behind this
//! sign-in.
//!
//! `docs/tla/SignInWays.tla` checks the rule in every order of steps. The lock
//! covers this process. [`lock_user`] also keeps two removals for one user
//! apart in the database: SQLite's `BEGIN IMMEDIATE` runs them one after the
//! other; Postgres needs the row lock (READ COMMITTED would let both pass).

use std::sync::{Arc, RwLock};

use moss_platform::config::publicurl::PublicUrl;
use moss_platform::config::SigninMethods;
use moss_platform::db::{self, Db, Tx};

/// The ways in that the sign-in settings leave open, for every user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    /// Whether a password signs in.
    pub password: bool,
    /// The host name passkeys work for; `None` while passkeys are off.
    pub passkey_host: Option<String>,
    /// Whether outside accounts can sign in: their providers send people back
    /// to the public URL.
    pub links: bool,
}

impl Default for Open {
    /// A server with no public URL: passwords only.
    fn default() -> Open {
        Open {
            password: true,
            passkey_host: None,
            links: false,
        }
    }
}

impl Open {
    /// What `methods` and `public_url` ask for. Passkey-only leaves passwords
    /// closed here even while passkeys cannot work. [`Open::with_fallback`]
    /// is what the server does then, but no change may rest on it: the next
    /// public URL would end it.
    pub fn of(public_url: Option<&PublicUrl>, methods: SigninMethods) -> Open {
        Open {
            password: methods != SigninMethods::Passkey,
            passkey_host: super::passkeys::relying_party(public_url, methods).map(|rp| rp.host),
            links: public_url.is_some(),
        }
    }

    /// These ways with passwords open while passkeys cannot work, so a server
    /// is never left with no way in.
    pub fn with_fallback(self) -> Open {
        Open {
            password: self.password || self.passkey_host.is_none(),
            ..self
        }
    }
}

/// The ways of one user that work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WaysIn {
    /// Whether the user can sign in with a password.
    pub password: bool,
    /// How many passkeys work for the host name in use.
    pub passkeys: i64,
    /// How many linked outside accounts work.
    pub links: i64,
}

impl WaysIn {
    /// Every way in, a password counted as one.
    pub fn total(self) -> i64 {
        i64::from(self.password) + self.passkeys + self.links
    }
}

/// Who removes a way in, for what the rule asks of the removal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remover<'a> {
    /// The user it belongs to, who must keep one.
    Owner,
    /// The administrator with this id. They can give another user a sign-in
    /// code or a password afterwards, so only the administrators' own ways in
    /// are checked.
    Admin(&'a str),
}

/// What to do before a refused change of the sign-in settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fix {
    /// The caller has no password, and no other way in would work.
    SetPassword,
    /// The caller has no passkey that works for the host name in use.
    AddPasskey,
    /// The caller has a passkey from before kownip stored the host name of a
    /// passkey. One sign-in with it shows that it works.
    UsePasskey,
    /// Passwords are off, and the caller's passkeys would stop working.
    TurnOnPasswords,
    /// Passkeys cannot work without a public URL with a host name.
    SetPublicUrl,
    /// The caller keeps a way in but is no longer an administrator, and no
    /// other administrator could sign in.
    GiveAdminAWayIn,
}

impl Fix {
    /// The name in `details.fix`.
    pub fn as_str(self) -> &'static str {
        match self {
            Fix::SetPassword => "set_password",
            Fix::AddPasskey => "add_passkey",
            Fix::UsePasskey => "use_passkey",
            Fix::TurnOnPasswords => "turn_on_passwords",
            Fix::SetPublicUrl => "set_public_url",
            Fix::GiveAdminAWayIn => "give_admin_a_way_in",
        }
    }
}

/// The ways in that are open now, and the lock that every change which can
/// take one away holds. One per server, made by the users service.
#[derive(Default)]
pub struct Ways {
    lock: Arc<tokio::sync::Mutex<()>>,
    open: RwLock<Open>,
}

impl Ways {
    /// What the sign-in settings leave open now.
    pub fn open(&self) -> Open {
        self.open.read().expect("open ways in").clone()
    }

    /// Records what new sign-in settings leave open.
    pub(crate) fn set_open(&self, open: Open) {
        *self.open.write().expect("open ways in") = open;
    }

    /// Waits until no other change that can take a way in runs, and keeps
    /// others waiting while the answer lives. Take it before a transaction
    /// begins, never inside one.
    pub async fn hold(&self) -> Held<'_> {
        Held {
            ways: self,
            _guard: Arc::clone(&self.lock).lock_owned().await,
        }
    }
}

/// The right to take a way in: no other change that can take one runs.
pub struct Held<'a> {
    ways: &'a Ways,
    _guard: tokio::sync::OwnedMutexGuard<()>,
}

impl Held<'_> {
    /// What the settings leave open; fixed while this is held.
    pub fn open(&self) -> Open {
        self.ways.open()
    }

    /// The ways in of `user_id` that work, read in `tx` (after [`lock_user`]).
    pub async fn ways_in(&self, tx: &mut Tx, user_id: &str) -> Result<WaysIn, db::Error> {
        ways_in(tx, &self.open(), user_id).await
    }

    /// Whether an enabled administrator other than `except` can sign in.
    pub async fn an_admin_can_sign_in(
        &self,
        tx: &mut Tx,
        except: Option<&str>,
    ) -> Result<bool, db::Error> {
        an_admin_can_sign_in(tx, &self.open(), except).await
    }

    /// Whether the rule holds in `tx`, after a removal there by `remover`
    /// from each of `users`.
    pub async fn removal_allowed(
        &self,
        tx: &mut Tx,
        users: &[String],
        remover: Remover<'_>,
    ) -> Result<bool, db::Error> {
        let must_keep_one = match remover {
            Remover::Owner => users,
            Remover::Admin(caller) => users
                .iter()
                .position(|id| id == caller)
                .map_or(&[][..], |at| &users[at..=at]),
        };
        for id in must_keep_one {
            if self.ways_in(tx, id).await?.total() == 0 {
                return Ok(false);
            }
        }
        if remover == Remover::Owner {
            return Ok(true);
        }
        let admins = enabled_admins(tx).await?;
        if !users.iter().any(|id| admins.contains(id)) {
            return Ok(true);
        }
        self.an_admin_can_sign_in(tx, None).await
    }

    /// Whether the sign-in settings may become `after`, changed by the
    /// administrator `caller`: the first thing to do when not. `methods` tells
    /// whether the change names the sign-in methods, not only the public URL.
    pub async fn check_settings(
        &self,
        db: &Db,
        after: &Open,
        caller: &str,
        methods: bool,
    ) -> Result<Option<Fix>, db::Error> {
        if *after == self.open() {
            return Ok(None);
        }
        let mut tx = db.begin().await?;
        let fix = if ways_in(&mut tx, after, caller).await?.total() == 0 {
            Some(match (after.password, methods, &after.passkey_host) {
                (true, _, _) => Fix::SetPassword,
                (false, false, _) => Fix::TurnOnPasswords,
                (false, true, None) => Fix::SetPublicUrl,
                (false, true, Some(_)) if has_unproven_passkey(&mut tx, caller).await? => {
                    Fix::UsePasskey
                }
                (false, true, Some(_)) => Fix::AddPasskey,
            })
        } else if an_admin_can_sign_in(&mut tx, after, None).await? {
            None
        } else {
            Some(Fix::GiveAdminAWayIn)
        };
        tx.rollback().await?;
        Ok(fix)
    }
}

/// Holds the row of `user_id` until `tx` ends. `NO KEY UPDATE` still lets
/// rows that reference the user (a new session, progress) be written.
pub async fn lock_user(tx: &mut Tx, user_id: &str) -> Result<(), db::Error> {
    if tx.is_postgres() {
        tx.fetch_optional(
            tx.query("SELECT id FROM users WHERE id = ? FOR NO KEY UPDATE")
                .bind(user_id.to_string()),
        )
        .await?;
    }
    Ok(())
}

async fn ways_in(tx: &mut Tx, open: &Open, user_id: &str) -> Result<WaysIn, db::Error> {
    let row = tx
        .fetch_one(
            tx.query(
                "SELECT \
                 (SELECT COUNT(*) FROM credentials WHERE user_id = ?) AS password, \
                 (SELECT COUNT(*) FROM passkeys WHERE user_id = ? AND rp_id = ?) AS passkeys, \
                 (SELECT COUNT(*) FROM signin_links l JOIN signin_providers p ON p.id = l.provider_id \
                  WHERE l.user_id = ? AND p.enabled = ?) AS links",
            )
            .bind(user_id.to_string())
            .bind(user_id.to_string())
            // No passkey has an empty host name.
            .bind(open.passkey_host.clone().unwrap_or_default())
            .bind(user_id.to_string())
            .bind(true),
        )
        .await?;
    Ok(WaysIn {
        password: open.password && row.get::<i64>("password")? > 0,
        passkeys: row.get("passkeys")?,
        links: if open.links { row.get("links")? } else { 0 },
    })
}

async fn enabled_admins(tx: &mut Tx) -> Result<Vec<String>, db::Error> {
    let rows = tx
        .fetch_all(
            tx.query("SELECT id FROM users WHERE is_admin = ? AND disabled = ?")
                .bind(true)
                .bind(false),
        )
        .await?;
    rows.iter().map(|row| row.get("id")).collect()
}

async fn an_admin_can_sign_in(
    tx: &mut Tx,
    open: &Open,
    except: Option<&str>,
) -> Result<bool, db::Error> {
    for id in enabled_admins(tx).await? {
        if except != Some(id.as_str()) && ways_in(tx, open, &id).await?.total() > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether `user_id` has a passkey whose host name is unknown: it was made
/// before the name was stored and has not signed in since.
async fn has_unproven_passkey(tx: &mut Tx, user_id: &str) -> Result<bool, db::Error> {
    let found = tx
        .fetch_optional(
            tx.query("SELECT 1 FROM passkeys WHERE user_id = ? AND rp_id IS NULL")
                .bind(user_id.to_string()),
        )
        .await?;
    Ok(found.is_some())
}

#[cfg(test)]
#[path = "ways_in_tests.rs"]
mod tests;
