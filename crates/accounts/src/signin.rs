//! The live sign-in settings: the public URL and the sign-in methods, and the
//! parts they turn on. A change applies at once, without a restart: the
//! WebAuthn relying party and the OpenID Connect provider are made again
//! from the new values. Signing keys stay open across changes.

use std::path::Path;
use std::sync::{Arc, RwLock};

use super::oidc::{KeyStore, Provider};
use super::passkeys::{self, RelyingParty};
use super::users;
use super::ways_in::{Open, Ways};
use moss_platform::config::publicurl::{Features, PublicUrl};
use moss_platform::config::{SigninArtwork, SigninMethods};
use moss_platform::db::Db;
use tokio_util::sync::CancellationToken;

/// The sign-in settings now and what they turn on.
struct State {
    public_url: Option<PublicUrl>,
    methods: SigninMethods,
    passkeys: Option<RelyingParty>,
    oidc: Option<Arc<Provider>>,
}

/// Holds the live sign-in settings. Readers take a snapshot on each request.
pub struct SignIn {
    db: Option<Db>,
    keys: Option<Arc<KeyStore>>,
    now: users::Clock,
    /// Told what each change leaves open, for the rule that keeps a way in.
    ways: Arc<Ways>,
    state: RwLock<Arc<State>>,
    artwork: RwLock<SigninArtwork>,
}

impl SignIn {
    /// Opens the OpenID Connect signing keys under `<data_dir>/oidc/` and
    /// applies `public_url` and `methods`. When the keys cannot be
    /// opened, the provider stays off and passkeys still work. `users` learns
    /// which ways in are open ([`Ways`]).
    pub async fn open(
        db: Db,
        users: &users::Service,
        data_dir: &Path,
        public_url: Option<PublicUrl>,
        methods: SigninMethods,
        now: users::Clock,
    ) -> SignIn {
        let keys = match KeyStore::open(db.clone(), data_dir, now.clone()).await {
            Ok(keys) => Some(Arc::new(keys)),
            Err(error) => {
                tracing::error!(%error, "oidc: signing keys unusable; provider is off");
                None
            }
        };
        let sign_in = SignIn {
            db: Some(db),
            keys,
            now,
            ways: users.ways(),
            artwork: RwLock::new(SigninArtwork::default()),
            state: RwLock::new(Arc::new(State {
                public_url: None,
                methods,
                passkeys: None,
                oidc: None,
            })),
        };
        sign_in.set(public_url, methods);
        sign_in
    }

    /// Fixed settings for tests: `public_url` with both methods on, and `oidc` as
    /// the provider. A later change cannot make a provider (there are no keys).
    pub fn fixed(
        users: &users::Service,
        public_url: Option<PublicUrl>,
        oidc: Option<Arc<Provider>>,
    ) -> SignIn {
        let methods = SigninMethods::Both;
        let ways = users.ways();
        ways.set_open(Open::of(public_url.as_ref(), methods).with_fallback());
        SignIn {
            db: None,
            keys: None,
            now: Arc::new(moss_platform::timestamp::Timestamp::now),
            ways,
            artwork: RwLock::new(SigninArtwork::default()),
            state: RwLock::new(Arc::new(State {
                passkeys: passkeys::relying_party(public_url.as_ref(), methods),
                public_url,
                methods,
                oidc,
            })),
        }
    }

    fn state(&self) -> Arc<State> {
        Arc::clone(&self.state.read().expect("sign-in state"))
    }

    /// The public URL in effect; None when unset.
    pub fn public_url(&self) -> Option<PublicUrl> {
        self.state().public_url.clone()
    }

    /// The sign-in features in effect: passkeys need a methods setting that
    /// allows them and a public URL that allows them; the provider needs the
    /// URL only.
    pub fn features(&self) -> Features {
        let state = self.state();
        Features {
            passkeys: state.passkeys.is_some(),
            oidc_provider: state.oidc.is_some(),
        }
    }

    /// The ways to sign in that work now, in display order. `passkey` needs
    /// passkeys to work; `password` is on unless the setting is passkey only
    /// and passkeys work, so a server is never left with no way in.
    pub fn methods(&self) -> Vec<&'static str> {
        let mut out = Vec::with_capacity(2);
        if self.features().passkeys {
            out.push("passkey");
        }
        if self.password_allowed() {
            out.push("password");
        }
        out
    }

    /// Whether `POST /auth/login` takes a password now.
    pub fn password_allowed(&self) -> bool {
        self.ways.open().password
    }

    /// What the sign-in page shows beside the form, as set. Backdrops still
    /// need enough of them in the libraries.
    pub fn artwork(&self) -> SigninArtwork {
        *self.artwork.read().expect("sign-in artwork")
    }

    /// Applies a new sign-in artwork setting.
    pub fn set_artwork(&self, artwork: SigninArtwork) {
        *self.artwork.write().expect("sign-in artwork") = artwork;
    }

    /// The WebAuthn relying party; None when passkeys are off.
    pub fn relying_party(&self) -> Option<RelyingParty> {
        self.state().passkeys.clone()
    }

    /// The OpenID Connect provider; None when it is off.
    pub fn oidc(&self) -> Option<Arc<Provider>> {
        self.state().oidc.clone()
    }

    /// Applies a new public URL. None (or an empty setting) turns passkeys
    /// and the provider off.
    pub fn set_public_url(&self, public_url: Option<PublicUrl>) {
        let methods = self.state().methods;
        self.set(public_url, methods);
    }

    /// Applies new sign-in methods. Passkeys still need a public URL that
    /// allows them.
    pub fn set_methods(&self, methods: SigninMethods) {
        let public_url = self.state().public_url.clone();
        self.set(public_url, methods);
    }

    fn set(&self, public_url: Option<PublicUrl>, methods: SigninMethods) {
        let features = Features::of(public_url.as_ref());
        let current = self.state();
        let passkeys = passkeys::relying_party(public_url.as_ref(), methods);
        let open = Open::of(public_url.as_ref(), methods).with_fallback();
        // Keep the provider when the URL did not change, so sign-ins and
        // logouts in progress survive a change of methods.
        let oidc = if public_url == current.public_url && current.oidc.is_some() {
            current.oidc.clone()
        } else {
            match (&public_url, &self.db, &self.keys) {
                (Some(u), Some(db), Some(keys)) if features.oidc_provider => Some(Arc::new(
                    Provider::new(db.clone(), Arc::clone(keys), u, self.now.clone()),
                )),
                _ => None,
            }
        };
        *self.state.write().expect("sign-in state") = Arc::new(State {
            public_url,
            methods,
            passkeys,
            oidc,
        });
        self.ways.set_open(open);
    }

    /// Runs the provider's cleanup once shortly after start-up and then every
    /// hour, until `shutdown` is cancelled. Does nothing while the provider
    /// is off. Logs only counts.
    pub async fn run_cleanup(self: Arc<Self>, shutdown: CancellationToken) {
        let mut tick = tokio::time::interval_at(
            tokio::time::Instant::now() + std::time::Duration::from_secs(30),
            std::time::Duration::from_secs(60 * 60),
        );
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => return,
                _ = tick.tick() => {}
            }
            let Some(provider) = self.oidc() else {
                continue;
            };
            match provider.cleanup().await {
                Ok(n) => tracing::debug!(rows = n, "oidc: cleanup"),
                Err(error) => tracing::warn!(%error, "oidc: cleanup failed"),
            }
        }
    }
}

#[cfg(test)]
mod tests;
