//! The rule on the state after a change, with real services over a real
//! database. The settings side runs through the settings service in
//! `moss-admin` (`settings/sign_in_tests.rs`).

use super::*;
use crate::signin::SignIn;
use crate::{external, passkeys, users};
use moss_platform::db::dbtest;
use moss_platform::timestamp::Timestamp;

const HOST: &str = "media.example.com";

fn url(raw: &str) -> Option<PublicUrl> {
    Some(PublicUrl::parse(raw).unwrap())
}

struct Env {
    db: dbtest::TestDb,
    users: Arc<users::Service>,
    signin: Arc<SignIn>,
    passkeys: passkeys::Service,
}

async fn env() -> Env {
    let db = dbtest::open_test_db().await;
    let users = Arc::new(users::Service::new(users::Store::new(db.db().clone())));
    let signin = Arc::new(SignIn::fixed(
        &users,
        url("https://media.example.com"),
        None,
    ));
    let passkeys = passkeys::Service::new(
        db.db().clone(),
        Arc::clone(&users),
        Arc::clone(&signin),
        Arc::new(Timestamp::now),
    );
    Env {
        db,
        users,
        signin,
        passkeys,
    }
}

impl Env {
    /// An enabled administrator named `name` with the ways in given: a
    /// password, and one passkey per host name (`""` for an unknown one).
    async fn admin(&self, name: &str, password: bool, hosts: &[&str]) -> String {
        let user = self
            .users
            .create(name, "", "correct horse battery", true)
            .await
            .unwrap();
        if !password {
            self.run("DELETE FROM credentials WHERE user_id = ?", &user.id)
                .await;
        }
        for (n, host) in hosts.iter().enumerate() {
            self.db
                .query(
                    "INSERT INTO passkeys (id, user_id, name, credential_id, passkey, created_at, rp_id) \
                     VALUES (?, ?, 'Key', ?, '{}', 1, ?)",
                )
                .bind(format!("{name}-{n}"))
                .bind(user.id.clone())
                .bind(format!("cred-{name}-{n}"))
                .bind((!host.is_empty()).then(|| host.to_string()))
                .execute(&self.db)
                .await
                .unwrap();
        }
        user.id
    }

    async fn run(&self, sql: &str, id: &str) {
        self.db
            .query(sql)
            .bind(id.to_string())
            .execute(&self.db)
            .await
            .unwrap();
    }

    async fn check(
        &self,
        caller: &str,
        public_url: Option<PublicUrl>,
        methods: SigninMethods,
    ) -> Option<Fix> {
        let ways = self.users.ways();
        let held = ways.hold().await;
        held.check_settings(
            &self.db,
            &Open::of(public_url.as_ref(), methods),
            caller,
            methods != SigninMethods::Both,
        )
        .await
        .unwrap()
    }
}

#[test]
fn the_settings_decide_which_ways_are_open() {
    let https = url("https://media.example.com:8443/kownip");
    let open = Open::of(https.as_ref(), SigninMethods::Passkey);
    assert_eq!(
        open,
        Open {
            password: false,
            passkey_host: Some(HOST.into()),
            links: true
        }
    );
    assert!(!open.with_fallback().password);
    let open = Open::of(https.as_ref(), SigninMethods::Password);
    assert_eq!((open.password, open.passkey_host), (true, None));
    // Passkeys cannot work at an IP address: passwords stay on in effect, but
    // no change may count on that.
    let open = Open::of(url("https://192.168.1.20").as_ref(), SigninMethods::Passkey);
    assert_eq!((open.password, open.passkey_host.clone()), (false, None));
    assert!(open.with_fallback().password);
    assert_eq!(Open::of(None, SigninMethods::Both), Open::default());
}

#[tokio::test]
async fn a_settings_change_needs_the_caller_to_have_a_way_in_after_it() {
    let here = || url("https://media.example.com");
    let moved = || url("https://other.example.com");
    use SigninMethods::{Both, Passkey, Password};
    let env = env().await;
    let both = env.admin("both", true, &[HOST]).await;
    let passkey = env.admin("passkey", false, &[HOST]).await;
    let password = env.admin("password", true, &[]).await;
    let unknown = env.admin("unknown", true, &[""]).await;
    let cases = [
        (&both, here(), Passkey, None),
        (&both, here(), Password, None),
        (&both, moved(), Both, None),
        (&both, moved(), Passkey, Some(Fix::AddPasskey)),
        (&both, None, Passkey, Some(Fix::SetPublicUrl)),
        (&passkey, here(), Passkey, None),
        (&passkey, here(), Password, Some(Fix::SetPassword)),
        (&passkey, moved(), Both, Some(Fix::SetPassword)),
        (&passkey, None, Both, Some(Fix::SetPassword)),
        // The same host on another port keeps every passkey.
        (&passkey, url("https://media.example.com:8443"), Both, None),
        (&password, here(), Passkey, Some(Fix::AddPasskey)),
        (&password, moved(), Password, None),
        (&unknown, here(), Passkey, Some(Fix::UsePasskey)),
    ];
    for (n, (caller, public_url, methods, want)) in cases.into_iter().enumerate() {
        assert_eq!(
            env.check(caller, public_url, methods).await,
            want,
            "case {n}"
        );
    }
}

/// With passwords off, a move to another host strands the passkeys: turning
/// passwords on is what helps, not adding a passkey.
#[tokio::test]
async fn a_new_host_while_passwords_are_off_is_refused() {
    let env = env().await;
    let admin = env.admin("alice", true, &[HOST]).await;
    env.signin.set_methods(SigninMethods::Passkey);
    let ways = env.users.ways();
    let after = Open::of(
        url("https://other.example.com").as_ref(),
        SigninMethods::Passkey,
    );
    let fix = ways
        .hold()
        .await
        .check_settings(&env.db, &after, &admin, false)
        .await
        .unwrap();
    assert_eq!(fix, Some(Fix::TurnOnPasswords));
}

/// A caller who lost the admin flag while their change waited cannot leave the
/// other administrators without a way in.
#[tokio::test]
async fn a_caller_who_is_no_admin_any_more_must_leave_one_who_can_sign_in() {
    let env = env().await;
    let gone = env.admin("gone", true, &[]).await;
    env.admin("left", false, &[HOST]).await;
    env.users.set_admin(&gone, false).await.unwrap();
    let here = url("https://media.example.com");
    assert_eq!(
        env.check(&gone, here, SigninMethods::Password).await,
        Some(Fix::GiveAdminAWayIn)
    );
}

#[tokio::test]
async fn a_password_is_no_way_in_while_passwords_are_off() {
    let env = env().await;
    let admin = env.admin("alice", true, &[HOST, "old.example.com"]).await;
    let delete = |id: &'static str| env.passkeys.delete(&admin, id, Remover::Owner);
    env.signin.set_methods(SigninMethods::Passkey);
    assert!(matches!(
        delete("alice-0").await,
        Err(passkeys::Error::LastSignInMethod)
    ));
    // The passkey of another host signs nobody in: it may go.
    delete("alice-1").await.unwrap();
    env.signin.set_methods(SigninMethods::Both);
    delete("alice-0").await.unwrap();
}

#[tokio::test]
async fn a_passkey_of_another_host_does_not_replace_the_password() {
    let env = env().await;
    let admin = env.admin("alice", true, &["old.example.com"]).await;
    assert!(matches!(
        env.passkeys.remove_password(&admin).await,
        Err(passkeys::Error::LastSignInMethod)
    ));
}

/// Demoting or disabling an administrator counts the others by whether they can
/// sign in, not by whether they exist.
#[tokio::test]
async fn the_last_admin_is_the_last_one_who_can_sign_in() {
    let env = env().await;
    let alice = env.admin("alice", true, &[]).await;
    let bob = env.admin("bob", false, &["old.example.com"]).await;
    for refused in [
        env.users.set_admin(&alice, false).await,
        env.users.set_disabled(&alice, true).await,
    ] {
        assert!(
            matches!(refused, Err(users::Error::LastAdmin)),
            "{refused:?}"
        );
    }
    env.users.set_disabled(&bob, true).await.unwrap();
    env.users.set_disabled(&bob, false).await.unwrap();
    env.users
        .set_password(&bob, "another long phrase")
        .await
        .unwrap();
    env.users.set_admin(&alice, false).await.unwrap();
}

#[tokio::test]
async fn an_admin_may_take_another_users_last_way_in_but_not_the_admins() {
    let env = env().await;
    let alice = env.admin("alice", false, &[HOST]).await;
    let bob = env.admin("bob", false, &[HOST]).await;
    let by_alice = Remover::Admin(&alice);
    env.passkeys.delete(&bob, "bob-0", by_alice).await.unwrap();
    // Her own passkey through the admin route is still her last way in.
    assert!(matches!(
        env.passkeys.delete(&alice, "alice-0", by_alice).await,
        Err(passkeys::Error::LastSignInMethod)
    ));
    let carol = env.admin("carol", false, &[HOST]).await;
    env.users.set_admin(&carol, false).await.unwrap();
    env.passkeys
        .delete(&carol, "carol-0", by_alice)
        .await
        .unwrap();
}

/// A linked account counts while its provider is on; turning the provider off
/// or deleting it, even with its dependents, keeps an administrator's way in.
#[tokio::test]
async fn a_provider_the_last_admin_signs_in_with_stays_on() {
    use external::store::{SecretChange, Store};
    let env = env().await;
    let admin = env.admin("alice", false, &[]).await;
    env.run(
        "INSERT INTO signin_providers (id, label, label_key, enabled, issuer, client_id, secret, \
         scopes, unknown_users, allow_http, position, created_at, updated_at) \
         VALUES ('p1', 'ID', ?, TRUE, 'https://id.example.com', 'c', '', 'openid', 'refuse', FALSE, 1, 1, 1)",
        "id",
    )
    .await;
    env.run(
        "INSERT INTO signin_links (id, user_id, provider_id, issuer, subject, created_at) \
         VALUES ('l1', ?, 'p1', 'https://id.example.com', 'sub', 1)",
        &admin,
    )
    .await;
    let store = Store::new(env.db.db().clone());
    let mut off = store.get("p1").await.unwrap();
    off.enabled = false;
    let ways = env.users.ways();
    let held = ways.hold().await;
    let refused = |r: Result<(), external::store::Error>| {
        assert!(
            matches!(r, Err(external::store::Error::LastSignInMethod)),
            "{r:?}"
        )
    };
    refused(store.update(&off, &SecretChange::Keep, &held, &admin).await);
    refused(
        store
            .delete("p1", true, Timestamp(2), &held, &admin)
            .await
            .map(|_| ()),
    );
    drop(held);
    assert!(store.get("p1").await.unwrap().enabled);

    env.users
        .set_password(&admin, "another long phrase")
        .await
        .unwrap();
    let held = ways.hold().await;
    store
        .update(&off, &SecretChange::Keep, &held, &admin)
        .await
        .unwrap();
}
