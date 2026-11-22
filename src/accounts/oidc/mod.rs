//! The OpenID Connect provider: other apps sign users in through moss. This
//! module holds the client registry, the claims a user releases, the signing keys, the JWT signer and verifier, and the
//! discovery document. It exists only when the public URL allows it.

pub mod claims;
pub mod clients;
pub mod discovery;
pub mod flow;
pub mod jwt;
pub mod keys;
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
    keys: KeyStore,
    flow: flow::Flow,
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
        let issuer = public_url.issuer();
        let clients = std::sync::Arc::new(clients::Clients::new(db.clone(), now.clone()));
        let flow = flow::Flow::new(db.clone(), clients, issuer.clone(), now.clone());
        Ok(Provider {
            issuer,
            keys: KeyStore::open(db, data_dir, now).await?,
            flow,
        })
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
