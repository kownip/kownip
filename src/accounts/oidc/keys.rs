//! OIDC signing keys. The private key lives in a file under
//! `<data dir>/oidc/` (PKCS#8 DER, mode 0600); the database holds only the
//! public JWK, so a database read cannot sign a token. A rotated-out key stays
//! published for [`RETAIN_MS`] so tokens it signed can still be verified.

use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use aws_lc_rs::encoding::AsDer as _;
use aws_lc_rs::rsa::{KeyPair, KeySize, PublicKeyComponents};
use aws_lc_rs::signature::KeyPair as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;

use super::jwt::ALG;
use crate::accounts::users;
use crate::platform::db::{self, Db};

/// How long a retired key stays published, in milliseconds: 25 hours, one
/// hour more than the longest token lifetime.
pub const RETAIN_MS: i64 = 25 * 60 * 60 * 1000;

/// A key error. None of the variants carries private key bytes.
#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    /// A key file or directory could not be read or written.
    #[error("oidc keys: {0}")]
    Io(#[from] std::io::Error),
    /// Key generation or parsing failed.
    #[error("oidc keys: crypto: {0}")]
    Crypto(String),
    /// The database failed.
    #[error(transparent)]
    Db(#[from] db::Error),
    /// A stored JWK is not valid JSON.
    #[error("oidc keys: jwk: {0}")]
    Json(#[from] serde_json::Error),
}

/// The public half of a signing key, as a JWK (RFC 7517).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PublicJwk {
    /// The key type, `RSA`.
    pub kty: String,
    /// The key use, `sig`.
    #[serde(rename = "use")]
    pub use_: String,
    /// The algorithm, `RS256`.
    pub alg: String,
    /// The key ID.
    pub kid: String,
    /// The modulus, base64url without padding.
    pub n: String,
    /// The exponent, base64url without padding.
    pub e: String,
}

impl PublicJwk {
    /// The JWK of `key` under `kid`.
    fn of(kid: &str, key: &KeyPair) -> PublicJwk {
        let parts = PublicKeyComponents::<Vec<u8>>::from(key.public_key());
        PublicJwk {
            kty: "RSA".to_string(),
            use_: "sig".to_string(),
            alg: ALG.to_string(),
            kid: kid.to_string(),
            n: URL_SAFE_NO_PAD.encode(strip_zeros(&parts.n)),
            e: URL_SAFE_NO_PAD.encode(strip_zeros(&parts.e)),
        }
    }
}

fn strip_zeros(bytes: &[u8]) -> &[u8] {
    let start = bytes.iter().position(|b| *b != 0).unwrap_or(bytes.len());
    &bytes[start..]
}

/// The keys in use: the one that signs and every one that is published.
struct KeySet {
    active_kid: String,
    active: Arc<KeyPair>,
    published: Vec<PublicJwk>,
}

/// The signing keys: files on disk, public halves in the database.
pub struct KeyStore {
    db: Db,
    dir: PathBuf,
    now: users::Clock,
    state: RwLock<KeySet>,
    rotate_mu: tokio::sync::Mutex<()>,
}

/// A key just created and stored.
struct Fresh {
    kid: String,
    key: KeyPair,
}

impl KeyStore {
    /// Opens the store under `<data_dir>/oidc/`, creating the directory and a
    /// first key when needed. An active key whose file is missing or
    /// unreadable is retired and replaced.
    pub async fn open(db: Db, data_dir: &Path, now: users::Clock) -> Result<KeyStore, KeyError> {
        let dir = data_dir.join("oidc");
        if !dir.exists() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)?;
        }
        let row = db
            .query(
                "SELECT kid FROM oidc_signing_keys WHERE retired_at IS NULL \
                 ORDER BY created_at DESC",
            )
            .fetch_optional(&db)
            .await?;
        let mut loaded: Option<(String, KeyPair)> = None;
        if let Some(row) = row {
            let kid: String = row.get("kid")?;
            match load_key(&dir, &kid) {
                Ok(key) => loaded = Some((kid, key)),
                Err(error) => {
                    tracing::warn!(kid = %kid, %error, "oidc: signing key file unusable; replacing it");
                    db.query("UPDATE oidc_signing_keys SET retired_at = ? WHERE kid = ?")
                        .bind((now)().0)
                        .bind(kid)
                        .execute(&db)
                        .await?;
                }
            }
        }
        let (kid, key) = match loaded {
            Some(found) => found,
            None => {
                let fresh = generate(&db, &dir, &now).await?;
                (fresh.kid, fresh.key)
            }
        };
        prune(&db, &dir, &now).await?;
        let published = load_published(&db).await?;
        Ok(KeyStore {
            db,
            dir,
            now,
            state: RwLock::new(KeySet {
                active_kid: kid,
                active: Arc::new(key),
                published,
            }),
            rotate_mu: tokio::sync::Mutex::new(()),
        })
    }

    /// The active key ID and key, for signing.
    pub fn signer(&self) -> (String, Arc<KeyPair>) {
        let state = self.state.read().expect("oidc key state");
        (state.active_kid.clone(), Arc::clone(&state.active))
    }

    /// The public keys to publish and verify with, newest first.
    pub fn published(&self) -> Vec<PublicJwk> {
        self.state.read().expect("oidc key state").published.clone()
    }

    /// Makes a new key the active one and retires the previous one. Returns
    /// the new key ID.
    pub async fn rotate(&self) -> Result<String, KeyError> {
        let _guard = self.rotate_mu.lock().await;
        let fresh = generate(&self.db, &self.dir, &self.now).await?;
        self.db
            .query(
                "UPDATE oidc_signing_keys SET retired_at = ? \
                 WHERE retired_at IS NULL AND kid <> ?",
            )
            .bind((self.now)().0)
            .bind(fresh.kid.clone())
            .execute(&self.db)
            .await?;
        prune(&self.db, &self.dir, &self.now).await?;
        let mut published = load_published(&self.db).await?;
        // Equal creation times (a coarse clock) must not put the old key first.
        if let Some(at) = published.iter().position(|k| k.kid == fresh.kid) {
            let new = published.remove(at);
            published.insert(0, new);
        }
        *self.state.write().expect("oidc key state") = KeySet {
            active_kid: fresh.kid.clone(),
            active: Arc::new(fresh.key),
            published,
        };
        Ok(fresh.kid)
    }
}

fn key_path(dir: &Path, kid: &str) -> PathBuf {
    dir.join(format!("signing-{kid}.der"))
}

fn load_key(dir: &Path, kid: &str) -> Result<KeyPair, KeyError> {
    let der = std::fs::read(key_path(dir, kid))?;
    KeyPair::from_pkcs8(&der).map_err(|e| KeyError::Crypto(format!("parse key: {e}")))
}

/// Creates a key, writes its file, then inserts its row. A failed insert
/// removes the file again.
async fn generate(db: &Db, dir: &Path, now: &users::Clock) -> Result<Fresh, KeyError> {
    let key = tokio::task::spawn_blocking(|| KeyPair::generate(KeySize::Rsa2048))
        .await
        .map_err(|e| KeyError::Crypto(format!("generate key: {e}")))?
        .map_err(|e| KeyError::Crypto(format!("generate key: {e}")))?;
    let kid = users::new_id(8).map_err(|e| KeyError::Crypto(e.to_string()))?;
    let jwk = PublicJwk::of(&kid, &key);
    let path = key_path(dir, &kid);
    {
        let der = key
            .as_der()
            .map_err(|e| KeyError::Crypto(format!("encode key: {e}")))?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        let written = file.write_all(der.as_ref()).and_then(|()| file.sync_all());
        if let Err(error) = written {
            let _ = std::fs::remove_file(&path);
            return Err(error.into());
        }
    }
    let inserted = insert_row(db, &kid, &jwk, now).await;
    if let Err(error) = inserted {
        let _ = std::fs::remove_file(&path);
        return Err(error);
    }
    Ok(Fresh { kid, key })
}

async fn insert_row(
    db: &Db,
    kid: &str,
    jwk: &PublicJwk,
    now: &users::Clock,
) -> Result<(), KeyError> {
    let json = serde_json::to_string(jwk)?;
    db.query(
        "INSERT INTO oidc_signing_keys (kid, alg, public_jwk, created_at) VALUES (?, ?, ?, ?)",
    )
    .bind(kid.to_string())
    .bind(ALG.to_string())
    .bind(json)
    .bind((now)().0)
    .execute(db)
    .await?;
    Ok(())
}

/// Deletes retired keys, rows and files, that no token can still depend on.
async fn prune(db: &Db, dir: &Path, now: &users::Clock) -> Result<(), KeyError> {
    let cutoff = (now)().0 - RETAIN_MS;
    let rows = db
        .query("SELECT kid FROM oidc_signing_keys WHERE retired_at IS NOT NULL AND retired_at < ?")
        .bind(cutoff)
        .fetch_all(db)
        .await?;
    for row in rows {
        let kid: String = row.get("kid")?;
        match std::fs::remove_file(key_path(dir, &kid)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        db.query("DELETE FROM oidc_signing_keys WHERE kid = ?")
            .bind(kid)
            .execute(db)
            .await?;
    }
    Ok(())
}

async fn load_published(db: &Db) -> Result<Vec<PublicJwk>, KeyError> {
    let rows = db
        .query("SELECT public_jwk FROM oidc_signing_keys ORDER BY created_at DESC")
        .fetch_all(db)
        .await?;
    rows.iter()
        .map(|row| {
            let json: String = row.get("public_jwk")?;
            Ok(serde_json::from_str(&json)?)
        })
        .collect()
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod keys_tests;
