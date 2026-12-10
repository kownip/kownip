//! Which user a checked outside account signs in as, and the accounts that
//! wait for approval.
//!
//! 1. A link with the account's (issuer, `sub`) names the user. Email changes
//!    at the provider do not matter.
//! 2. No link: the provider's rule for unknown accounts, only. `refuse`
//!    refuses; `pending` makes a locked account that waits for an admin (at
//!    most [`MAX_PENDING`] per provider; past that, a refusal); `create` makes
//!    an account and signs it in.
//!
//! No email is ever used to find, match or link a user: kownip has no email
//! service to prove who owns an address. A made user is never an admin, has
//! no password, and gets the provider's roles; a verified provider email
//! fills its email only when no other user has that address.

use super::callback::{Account, Checked, Refusal};
use super::flow::Intent;
use super::store::{Link, Provider, Store, UnknownUsers};
use super::{Error, Result, Service};
use crate::accounts::users::{self, User};
use moss_platform::db;
use moss_platform::random;
use moss_platform::timestamp::Timestamp;

/// The most accounts one provider may have waiting for approval.
pub const MAX_PENDING: i64 = 50;

/// What a callback ends in.
#[derive(Debug, Clone)]
pub enum Done {
    /// Sign the user in and send the browser to `next`.
    SignedIn {
        /// The user.
        user: User,
        /// The kow route to go to.
        next: String,
        /// The link it signed in through, recorded on the session.
        link_id: String,
    },
    /// The outside account is now linked to the user.
    Linked {
        /// The provider it came through.
        provider_id: String,
    },
}

/// An account that waits for approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    /// The user.
    pub user_id: String,
    /// Its username.
    pub username: String,
    /// Its display name.
    pub display_name: String,
    /// Its email, if the provider sent a verified one no one else has.
    pub email: Option<String>,
    /// The provider that made it.
    pub provider_id: String,
    /// That provider's label.
    pub provider_label: String,
    /// When it was made.
    pub requested_at: Timestamp,
}

/// A username from what the provider sent: `preferred_username`, else the
/// email's local part, else `user`; lower case, only `[a-z0-9._-]`, cut to
/// 32 characters, `user` when fewer than 3 are left.
pub fn username_base(account: &Account) -> String {
    let source = account
        .preferred_username
        .clone()
        .or_else(|| {
            account
                .email
                .as_deref()
                .and_then(|e| e.split('@').next())
                .map(str::to_string)
        })
        .unwrap_or_default();
    let mut base: String = source
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
        .take(32)
        .collect();
    if base.len() < 3 {
        base = "user".to_string();
    }
    base
}

/// `base` with `-n` added, cut so the whole stays within 32 characters.
fn numbered(base: &str, n: u32) -> String {
    if n == 1 {
        return base.to_string();
    }
    let suffix = format!("-{n}");
    let keep = 32 - suffix.len();
    format!("{}{suffix}", &base[..base.len().min(keep)])
}

/// The `n`th username to try for `base`: `base`, `base-2` ... `base-20`,
/// then `base-<random>` (twenty people with one name end the counting).
fn candidate(base: &str, n: u32) -> String {
    if n <= 20 {
        return numbered(base, n);
    }
    let tail = random::hex(4);
    let keep = 32 - tail.len() - 1;
    format!("{}-{tail}", &base[..base.len().min(keep)])
}

async fn exists(tx: &mut db::Tx, sql: &str, value: &str) -> Result<bool> {
    let row = tx
        .fetch_optional(tx.query(sql).bind(value.to_string()))
        .await
        .map_err(super::store::Error::from)?;
    Ok(row.is_some())
}

fn display_name(account: &Account, username: &str) -> String {
    let name: String = account
        .name
        .as_deref()
        .unwrap_or_default()
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(100)
        .collect();
    if users::validate_display_name(&name).is_ok() {
        name
    } else {
        username.to_string()
    }
}

impl Service {
    /// Ends a checked callback: signs in, links, makes an account, or
    /// refuses. A store failure is an error (the server answers it as a
    /// provider error after logging it).
    pub async fn finish(&self, checked: Checked) -> Result<std::result::Result<Done, Refusal>> {
        let Checked {
            provider,
            account,
            intent,
        } = checked;
        match intent {
            Intent::SignIn { next } => self.sign_in(&provider, &account, next).await,
            Intent::Link {
                user_id,
                session_id,
            } => self.link(&provider, &account, &user_id, &session_id).await,
        }
    }

    async fn sign_in(
        &self,
        provider: &Provider,
        account: &Account,
        next: String,
    ) -> Result<std::result::Result<Done, Refusal>> {
        if let Some(link) = self
            .store
            .link_by_account(&account.issuer, &account.subject)
            .await?
        {
            return self.sign_in_linked(&link, account, next).await;
        }
        match provider.unknown_users {
            UnknownUsers::Refuse => Ok(Err(Refusal::UnknownAccount)),
            UnknownUsers::Pending => match self.make_user(provider, account, true).await {
                Ok(_) => Ok(Err(Refusal::PendingApproval)),
                // Two first sign-ins of one account at once: the other made it.
                Err(Error::LinkTaken) => Ok(Err(Refusal::PendingApproval)),
                Err(Error::ApprovalQueueFull) => {
                    tracing::warn!(provider = %provider.id, "sign-in: the approval queue is full");
                    Ok(Err(Refusal::UnknownAccount))
                }
                Err(e) => Err(e),
            },
            UnknownUsers::Create => match self.make_user(provider, account, false).await {
                Ok((user, link_id)) => Ok(Ok(Done::SignedIn {
                    user,
                    next,
                    link_id,
                })),
                Err(Error::LinkTaken) => {
                    let link = self
                        .store
                        .link_by_account(&account.issuer, &account.subject)
                        .await?
                        .ok_or(Error::LinkTaken)?;
                    self.sign_in_linked(&link, account, next).await
                }
                Err(e) => Err(e),
            },
        }
    }

    async fn sign_in_linked(
        &self,
        link: &Link,
        account: &Account,
        next: String,
    ) -> Result<std::result::Result<Done, Refusal>> {
        let user = match self.users.by_id(&link.user_id).await {
            Ok(user) => user,
            Err(users::Error::NotFound) => return Ok(Err(Refusal::UnknownAccount)),
            Err(e) => return Err(Error::Users(e)),
        };
        if user.disabled {
            let pending = self.approval_requested_at(&user.id).await?.is_some();
            return Ok(Err(if pending {
                Refusal::PendingApproval
            } else {
                Refusal::AccountDisabled
            }));
        }
        self.store
            .touch_link(
                &link.id,
                account.email.as_deref(),
                account.preferred_username.as_deref(),
                (self.now)(),
            )
            .await?;
        Ok(Ok(Done::SignedIn {
            user,
            next,
            link_id: link.id.clone(),
        }))
    }

    async fn approval_requested_at(&self, user_id: &str) -> Result<Option<Timestamp>> {
        let row = self
            .store
            .db()
            .query("SELECT approval_requested_at FROM users WHERE id = ?")
            .bind(user_id.to_string())
            .fetch_optional(self.store.db())
            .await
            .map_err(super::store::Error::from)?;
        Ok(match row {
            Some(row) => row
                .get::<Option<i64>>("approval_requested_at")
                .map_err(super::store::Error::from)?
                .map(Timestamp),
            None => None,
        })
    }

    /// Makes a user for `account` with the provider's roles and the link, in
    /// one transaction; locked and waiting for approval when `pending`.
    /// Answers the user and the link id.
    async fn make_user(
        &self,
        provider: &Provider,
        account: &Account,
        pending: bool,
    ) -> Result<(User, String)> {
        let now = (self.now)();
        let db = self.store.db();
        let mut tx = db.begin().await.map_err(super::store::Error::from)?;
        if pending {
            // Hold the provider's row so two first sign-ins cannot both see
            // room for one more waiting account.
            if tx.is_postgres() {
                tx.fetch_optional(
                    tx.query("SELECT id FROM signin_providers WHERE id = ? FOR UPDATE")
                        .bind(provider.id.clone()),
                )
                .await
                .map_err(super::store::Error::from)?;
            }
            let waiting: i64 = tx
                .fetch_one(
                    tx.query(
                        "SELECT COUNT(DISTINCT u.id) AS n FROM users u \
                         JOIN signin_links l ON l.user_id = u.id \
                         WHERE l.provider_id = ? AND u.approval_requested_at IS NOT NULL",
                    )
                    .bind(provider.id.clone()),
                )
                .await
                .and_then(|row| row.get("n"))
                .map_err(super::store::Error::from)?;
            if waiting >= MAX_PENDING {
                return Err(Error::ApprovalQueueFull);
            }
        }
        let mut email = match account.email.as_deref() {
            Some(email) if account.email_verified => users::normalize_email(email).ok(),
            _ => None,
        };
        let base = username_base(account);
        let mut n = 1;
        let user = loop {
            if let Some(address) = email.clone() {
                if exists(&mut tx, "SELECT 1 FROM users WHERE email = ?", &address).await? {
                    email = None;
                }
            }
            let username = candidate(&base, n);
            if exists(&mut tx, "SELECT 1 FROM users WHERE username = ?", &username).await? {
                n += 1;
                continue;
            }
            let user = User {
                id: random::hex(16),
                display_name: display_name(account, &username),
                username,
                is_admin: false,
                disabled: pending,
                created_at: now,
                updated_at: now,
                email: email.clone(),
                email_verified: false,
            };
            if users::Store::insert_without_password_on(&mut tx, &user, pending.then_some(now))
                .await
                .map_err(Error::Users)?
            {
                break user;
            }
            // Another sign-in took the name or the email after the check;
            // look again (the email check drops a taken email).
            if email.is_none() {
                n += 1;
            }
        };
        for role in &provider.role_ids {
            tx.execute(
                tx.query("INSERT INTO user_roles (user_id, role_id) VALUES (?, ?)")
                    .bind(user.id.clone())
                    .bind(role.clone()),
            )
            .await
            .map_err(super::store::Error::from)?;
        }
        let link = Link {
            id: random::hex(16),
            user_id: user.id.clone(),
            provider_id: provider.id.clone(),
            provider_label: provider.label.clone(),
            issuer: account.issuer.clone(),
            subject: account.subject.clone(),
            email: account.email.clone(),
            username: account.preferred_username.clone(),
            created_at: now,
            last_used_at: (!pending).then_some(now),
        };
        Store::insert_link_on(&mut tx, &link).await?;
        tx.announce(moss_platform::changes::Change::access());
        tx.commit().await.map_err(super::store::Error::from)?;
        tracing::info!(
            provider = %provider.id,
            user = %user.id,
            pending,
            "sign-in: a provider made an account"
        );
        Ok((user, link.id))
    }

    /// Links `account` to `user_id` for a link flow, if the session that
    /// started it is still open and is that user's.
    async fn link(
        &self,
        provider: &Provider,
        account: &Account,
        user_id: &str,
        session_id: &str,
    ) -> Result<std::result::Result<Done, Refusal>> {
        let open = self
            .users
            .session_owner(session_id)
            .await
            .map_err(Error::Users)?
            .is_some_and(|owner| owner == user_id);
        if !open {
            return Ok(Err(Refusal::LinkSessionEnded));
        }
        if let Some(existing) = self
            .store
            .link_by_account(&account.issuer, &account.subject)
            .await?
        {
            return Ok(if existing.user_id == user_id {
                Ok(Done::Linked {
                    provider_id: provider.id.clone(),
                })
            } else {
                Err(Refusal::LinkTaken)
            });
        }
        let now = (self.now)();
        let link = Link {
            id: random::hex(16),
            user_id: user_id.to_string(),
            provider_id: provider.id.clone(),
            provider_label: provider.label.clone(),
            issuer: account.issuer.clone(),
            subject: account.subject.clone(),
            email: account.email.clone(),
            username: account.preferred_username.clone(),
            created_at: now,
            last_used_at: None,
        };
        match self.store.insert_link(&link).await {
            Ok(()) => Ok(Ok(Done::Linked {
                provider_id: provider.id.clone(),
            })),
            Err(super::store::Error::LinkTaken) => Ok(Err(Refusal::LinkTaken)),
            Err(e) => Err(e.into()),
        }
    }

    // --- the approval queue --------------------------------------------

    /// The accounts waiting for approval, oldest first.
    pub async fn pending(&self) -> Result<Vec<Pending>> {
        let rows = self
            .store
            .db()
            .query(
                "SELECT u.id, u.username, u.display_name, u.email, u.approval_requested_at, \
                 COALESCE(l.provider_id, '') AS provider_id, COALESCE(p.label, '') AS provider_label \
                 FROM users u \
                 LEFT JOIN signin_links l ON l.user_id = u.id \
                 LEFT JOIN signin_providers p ON p.id = l.provider_id \
                 WHERE u.approval_requested_at IS NOT NULL \
                 ORDER BY u.approval_requested_at, u.id",
            )
            .fetch_all(self.store.db())
            .await
            .map_err(super::store::Error::from)?;
        let mut out: Vec<Pending> = Vec::new();
        for row in rows {
            let scan = || -> std::result::Result<Pending, db::Error> {
                Ok(Pending {
                    user_id: row.get("id")?,
                    username: row.get("username")?,
                    display_name: row.get("display_name")?,
                    email: row.get("email")?,
                    provider_id: row.get("provider_id")?,
                    provider_label: row.get("provider_label")?,
                    requested_at: Timestamp(row.get("approval_requested_at")?),
                })
            };
            let pending = scan().map_err(super::store::Error::from)?;
            // A user linked twice shows once.
            if !out.iter().any(|p| p.user_id == pending.user_id) {
                out.push(pending);
            }
        }
        Ok(out)
    }

    /// Lets the waiting account `user_id` sign in.
    pub async fn approve(&self, user_id: &str) -> Result<()> {
        if self.approval_requested_at(user_id).await?.is_none() {
            return Err(Error::NotFound);
        }
        // Turning a user on clears the request (users::Store::set_disabled).
        self.users
            .set_disabled(user_id, false)
            .await
            .map_err(|e| match e {
                users::Error::NotFound => Error::NotFound,
                e => Error::Users(e),
            })
    }

    /// Deletes the waiting account `user_id`, which never signed in, with
    /// everything that names it.
    pub async fn refuse_pending(&self, user_id: &str) -> Result<()> {
        let mut tx = self
            .store
            .db()
            .begin()
            .await
            .map_err(super::store::Error::from)?;
        if !super::store::delete_pending_user_on(&mut tx, user_id).await? {
            return Err(Error::NotFound);
        }
        tx.commit().await.map_err(super::store::Error::from)?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "resolve_tests.rs"]
mod tests;
