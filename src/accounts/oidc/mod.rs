//! The OpenID Connect provider: other apps sign users in through moss. This
//! module holds the client registry, the claims a user releases, the signing keys, the JWT signer and verifier, and the
//! discovery document. It exists only when the public URL allows it.

pub mod apps;
pub mod claims;
pub mod clients;
pub mod discovery;
pub mod flow;
pub mod jwt;
pub mod keys;
pub mod logout;
pub mod refresh;
pub mod tokens;

use std::path::Path;

use serde_json::{json, Value};

use super::users;
use crate::platform::config::publicurl::PublicUrl;
use crate::platform::db::Db;
pub use keys::{KeyError, KeyStore, PublicJwk};

/// The provider's state: its issuer, signing keys and sign-in flow.
pub struct Provider {
    issuer: String,
    keys: std::sync::Arc<KeyStore>,
    flow: flow::Flow,
    refresh: refresh::Refresh,
    logouts: logout::Logouts,
    apps: apps::Apps,
}

impl Provider {
    /// Opens the provider for `public_url`, loading or creating its signing
    /// key under `<data_dir>/oidc/`.
    pub async fn open(
        db: Db,
        data_dir: &Path,
        public_url: &PublicUrl,
        now: users::Clock,
    ) -> Result<Provider, KeyError> {
        let keys = KeyStore::open(db.clone(), data_dir, now.clone()).await?;
        Ok(Provider::new(
            db,
            std::sync::Arc::new(keys),
            public_url,
            now,
        ))
    }

    /// The provider for `public_url` over signing keys that are already open.
    /// The sign-in settings use it to make a new provider when the public URL
    /// changes; the keys stay the same.
    pub fn new(
        db: Db,
        keys: std::sync::Arc<KeyStore>,
        public_url: &PublicUrl,
        now: users::Clock,
    ) -> Provider {
        let issuer = public_url.issuer();
        let clients = std::sync::Arc::new(clients::Clients::new(db.clone(), now.clone()));
        let flow = flow::Flow::new(db.clone(), clients, issuer.clone(), now.clone());
        let refresh = refresh::Refresh::new(db.clone(), now.clone());
        let apps = apps::Apps::new(db, now.clone());
        let logouts = logout::Logouts::new(now);
        Provider {
            issuer,
            keys,
            flow,
            refresh,
            logouts,
            apps,
        }
    }

    /// The issuer URL.
    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    /// The signing keys.
    pub fn keys(&self) -> &KeyStore {
        &self.keys
    }

    /// The authorization code flow.
    pub fn flow(&self) -> &flow::Flow {
        &self.flow
    }

    /// The refresh token store.
    pub fn refresh(&self) -> &refresh::Refresh {
        &self.refresh
    }

    /// Pending logout confirmations.
    pub fn logouts(&self) -> &logout::Logouts {
        &self.logouts
    }

    /// The apps a user has signed in to.
    pub fn apps(&self) -> &apps::Apps {
        &self.apps
    }

    /// Deletes expired interactions, old codes and old refresh tokens.
    /// Returns how many rows went.
    pub async fn cleanup(&self) -> Result<u64, crate::platform::db::Error> {
        let now = self.flow.now().0;
        Ok(self.flow.cleanup().await? + self.refresh.cleanup(now).await?)
    }

    /// The discovery document.
    pub fn discovery(&self) -> Value {
        discovery::document(&self.issuer)
    }

    /// The JWKS: every published public key.
    pub fn jwks(&self) -> Value {
        json!({ "keys": self.keys.published() })
    }
}

#[cfg(test)]
mod tests;
