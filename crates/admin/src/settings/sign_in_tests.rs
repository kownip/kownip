//! No change of the sign-in settings locks the administrators out: the rule of
//! `moss_accounts::ways_in` through the settings service, with real users, the
//! real settings table and the live sign-in state.

use std::collections::BTreeMap;
use std::sync::Arc;

use http::StatusCode;
use serde_json::value::RawValue;
use serde_json::{json, Value};
use tokio::sync::Notify;

use super::service::{Applier, Options, Service, SignInRule, Stored};
use super::store::Store;
use super::Error;
use moss_accounts::signin::SignIn;
use moss_accounts::ways_in::Remover;
use moss_accounts::{passkeys, users};
use moss_config::{Config, Registry};
use moss_platform::api::Failure;
use moss_platform::config::publicurl::PublicUrl;
use moss_platform::config::{BoxFuture, Resolved, SigninMethods};
use moss_platform::db::dbtest;
use moss_platform::secrets::Secret;
use moss_platform::timestamp::Timestamp;

const METHODS: &str = "KOWNIP_ACCOUNTS_SIGNIN_METHODS";
const PUBLIC_URL: &str = "KOWNIP_SERVER_PUBLIC_URL";

/// Applies the two sign-in settings, as the server does.
struct Live(Arc<SignIn>);

impl Applier for Live {
    fn apply(&self, resolved: &[Resolved], changed: &[&str]) {
        for item in resolved.iter().filter(|r| changed.contains(&r.key())) {
            match item.key() {
                PUBLIC_URL => self
                    .0
                    .set_public_url(PublicUrl::parse(item.value.text()).ok()),
                METHODS => self
                    .0
                    .set_methods(SigninMethods::parse(item.value.text()).unwrap()),
                _ => {}
            }
        }
    }

    fn set_secret(&self, _key: &str, _secret: &Secret) {}
}

/// The settings table, whose writes wait at a gate when there is one.
struct Gated {
    store: Store,
    /// Told when a write starts, and what lets it go on.
    gate: Option<(Arc<Notify>, Arc<Notify>)>,
}

impl Stored for Gated {
    fn all(&self) -> BoxFuture<'_, Result<BTreeMap<String, String>, Error>> {
        Box::pin(self.store.all())
    }

    fn apply(
        &self,
        set: BTreeMap<String, String>,
        remove: Vec<String>,
    ) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            if let Some((started, go_on)) = &self.gate {
                started.notify_one();
                go_on.notified().await;
            }
            self.store.apply(&set, &remove).await
        })
    }
}

struct Env {
    db: dbtest::TestDb,
    settings: Arc<Service>,
    signin: Arc<SignIn>,
    passkeys: Arc<passkeys::Service>,
    /// The one administrator, with a password and the passkey `key`.
    admin: String,
}

async fn env(gate: Option<(Arc<Notify>, Arc<Notify>)>) -> Env {
    let db = dbtest::open_test_db().await;
    let users = Arc::new(users::Service::new(users::Store::new(db.db().clone())));
    let signin = Arc::new(SignIn::fixed(&users, None, None));
    let passkeys = Arc::new(passkeys::Service::new(
        db.db().clone(),
        Arc::clone(&users),
        Arc::clone(&signin),
        Arc::new(Timestamp::now),
    ));
    let admin = users
        .create("root", "", "correct horse battery", true)
        .await
        .unwrap()
        .id;
    db.query(
        "INSERT INTO passkeys (id, user_id, name, credential_id, passkey, created_at, rp_id) \
         VALUES ('key', ?, 'Laptop', 'cred', '{}', 1, 'media.example.com')",
    )
    .bind(admin.clone())
    .execute(&db)
    .await
    .unwrap();
    let service = |gate| {
        Service::new(
            Arc::new(Registry::new(Config::default())),
            Arc::new(Gated {
                store: Store::new(db.db().clone()),
                gate,
            }),
            Some(Arc::new(Live(Arc::clone(&signin)))),
            Options {
                sign_in: Some(SignInRule {
                    ways: users.ways(),
                    db: db.db().clone(),
                }),
                ..Options::default()
            },
        )
        .with_env_lookup(|_| None)
    };
    // The address the passkey belongs to, set before the gate is there.
    service(None)
        .patch(
            &admin,
            body(json!({PUBLIC_URL: "https://media.example.com"})),
        )
        .await
        .unwrap();
    let settings = Arc::new(service(gate));
    Env {
        settings,
        signin,
        passkeys,
        admin,
        db,
    }
}

fn body(patch: Value) -> BTreeMap<String, Box<RawValue>> {
    serde_json::from_value(patch).unwrap()
}

impl Env {
    async fn patch(&self, patch: Value) -> Result<(), Failure> {
        self.settings
            .patch(&self.admin, body(patch))
            .await
            .map(|_| ())
    }

    /// The patch is refused with `details` and nothing changes.
    async fn refused(&self, patch: Value, details: Value) {
        let before = (self.stored().await, self.signin.methods());
        let Err(Failure::Api(error)) = self.patch(patch.clone()).await else {
            panic!("{patch} was not refused");
        };
        assert_eq!(error.status, StatusCode::CONFLICT, "{patch}");
        assert_eq!(error.code.as_str(), "sign_in_lockout", "{patch}");
        let got: Value = serde_json::from_str(error.details.unwrap().get()).unwrap();
        assert_eq!(got, details, "{patch}");
        assert_eq!((self.stored().await, self.signin.methods()), before);
    }

    async fn stored(&self) -> BTreeMap<String, String> {
        Store::new(self.db.db().clone()).all().await.unwrap()
    }
}

#[tokio::test]
async fn passkeys_cannot_go_off_for_an_admin_without_a_password() {
    let env = env(None).await;
    env.passkeys.remove_password(&env.admin).await.unwrap();
    env.refused(
        json!({METHODS: "password"}),
        json!({"key": METHODS, "fix": "set_password"}),
    )
    .await;
    // Without a public URL passkeys do not work either, also by a reset.
    for value in [json!(null), json!(""), json!("https://192.168.1.20")] {
        env.refused(
            json!({PUBLIC_URL: value}),
            json!({"key": PUBLIC_URL, "fix": "set_password"}),
        )
        .await;
    }
}

#[tokio::test]
async fn a_new_public_url_cannot_strand_the_passkeys() {
    let env = env(None).await;
    env.patch(json!({METHODS: "passkey"})).await.unwrap();
    for value in [json!("https://other.example.com"), json!(null)] {
        env.refused(
            json!({PUBLIC_URL: value}),
            json!({"key": PUBLIC_URL, "fix": "turn_on_passwords"}),
        )
        .await;
    }
    // The same host, and a new host with passwords on in the same change.
    env.patch(json!({PUBLIC_URL: "https://media.example.com:8443"}))
        .await
        .unwrap();
    env.patch(json!({PUBLIC_URL: "https://other.example.com", METHODS: null}))
        .await
        .unwrap();
    assert_eq!(env.signin.methods(), ["passkey", "password"]);
    // Now the passkey belongs to the old host.
    env.refused(
        json!({METHODS: "passkey"}),
        json!({"key": METHODS, "fix": "add_passkey"}),
    )
    .await;
}

/// The passkey is deleted while passwords are being turned off: after the check
/// and before the new setting is in effect. The delete waits, and is then judged
/// by the new setting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_passkey_deleted_during_the_change_stays() {
    let (started, go_on) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let env = env(Some((Arc::clone(&started), Arc::clone(&go_on)))).await;
    let change = tokio::spawn({
        let (settings, admin) = (Arc::clone(&env.settings), env.admin.clone());
        async move {
            settings
                .patch(&admin, body(json!({METHODS: "passkey"})))
                .await
                .map(|_| ())
        }
    });
    started.notified().await;
    let mut delete = tokio::spawn({
        let (passkeys, admin) = (Arc::clone(&env.passkeys), env.admin.clone());
        async move { passkeys.delete(&admin, "key", Remover::Owner).await }
    });
    let early = tokio::time::timeout(std::time::Duration::from_millis(200), &mut delete).await;
    assert!(early.is_err(), "the delete did not wait: {early:?}");
    go_on.notify_one();
    assert!(change.await.unwrap().is_ok());
    assert!(matches!(
        delete.await.unwrap(),
        Err(passkeys::Error::LastSignInMethod)
    ));
    assert_eq!(env.signin.methods(), ["passkey"]);
    assert_eq!(env.passkeys.list(&env.admin).await.unwrap().len(), 1);
}
