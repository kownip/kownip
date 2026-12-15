//! Linking an outside account to the signed-in user, and unlinking.
//!
//! A person links an account themselves while signed in (D2), with a sign-in
//! in the last 10 minutes (D3, checked by the route with the shared
//! `identity::require_recent_sign_in`). The flow is a sign-in flow whose
//! intent holds the user and the session; the callback links only while that
//! session is still open (`resolve`). One user may link any number of outside
//! accounts (D4); one outside account serves one user.

use std::net::IpAddr;

use super::flow::{Intent, Started};
use super::store::Link;
use super::{Error, Result, Service};
use crate::{users, ways_in};

impl Service {
    /// Starts linking an account at provider `provider_id` to `user_id`, for
    /// its session `session_id`, from the page that sent `origin`.
    pub async fn start_link(
        &self,
        user_id: &str,
        session_id: &str,
        provider_id: &str,
        origin: Option<&str>,
        client: Option<IpAddr>,
    ) -> Result<Started> {
        let provider = self.usable(provider_id).await?;
        self.check_origin(origin)?;
        let address = self.take_start(client)?;
        let intent = Intent::Link {
            user_id: user_id.to_string(),
            session_id: session_id.to_string(),
        };
        self.start(&provider, intent, address).await
    }

    /// The outside accounts linked to `user_id`, oldest first.
    pub async fn links_of(&self, user_id: &str) -> Result<Vec<Link>> {
        Ok(self.store.links_of(user_id).await?)
    }

    /// Removes link `link_id` of `user_id`. With `keep_a_way_in` (the user
    /// unlinking their own) it is refused with [`Error::LastSignInMethod`]
    /// when the user would be left with no way to sign in. Without it (an
    /// admin, who may then hand out a sign-in code) the sessions that signed
    /// in through the link end too: an admin unlinks an account they no
    /// longer trust.
    pub async fn unlink(&self, user_id: &str, link_id: &str, keep_a_way_in: bool) -> Result<()> {
        let db = self.store.db();
        let mut tx = db.begin().await.map_err(super::store::Error::from)?;
        if keep_a_way_in {
            ways_in::lock_user(&mut tx, user_id)
                .await
                .map_err(super::store::Error::from)?;
        }
        let n = tx
            .execute(
                tx.query("DELETE FROM signin_links WHERE id = ? AND user_id = ?")
                    .bind(link_id.to_string())
                    .bind(user_id.to_string()),
            )
            .await
            .map_err(super::store::Error::from)?;
        if n == 0 {
            return Err(Error::NotFound);
        }
        // Counted after the delete, in the same transaction: what is left.
        if keep_a_way_in
            && ways_in::ways_in(&mut tx, user_id)
                .await
                .map_err(super::store::Error::from)?
                .total()
                == 0
        {
            return Err(Error::LastSignInMethod);
        }
        let ended = if keep_a_way_in {
            users::forget_link_on(&mut tx, link_id)
                .await
                .map_err(super::store::Error::from)?;
            Vec::new()
        } else {
            users::revoke_link_sessions_on(&mut tx, &[link_id.to_string()], (self.now)())
                .await
                .map_err(super::store::Error::from)?
        };
        tx.commit().await.map_err(super::store::Error::from)?;
        if keep_a_way_in {
            return Ok(());
        }
        // An admin unlinks an account they no longer trust: what it signed
        // in to ends too, also the apps.
        self.users
            .link_ended(ended, &[user_id.to_string()])
            .await
            .map_err(Error::Users)
    }
}

#[cfg(test)]
#[path = "links_tests.rs"]
mod tests;
