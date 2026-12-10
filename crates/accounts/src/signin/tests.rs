use std::sync::Arc;

use super::*;
use moss_platform::db::dbtest;
use moss_platform::timestamp::Timestamp;

fn url(raw: &str) -> Option<PublicUrl> {
    Some(PublicUrl::parse(raw).expect("public url"))
}

async fn open(
    public_url: Option<PublicUrl>,
    passkeys_on: bool,
) -> (SignIn, tempfile::TempDir, dbtest::TestDb) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dbtest::open_test_db().await;
    let sign_in = SignIn::open(
        db.db().clone(),
        dir.path(),
        public_url,
        if passkeys_on {
            SigninMethods::Both
        } else {
            SigninMethods::Password
        },
        Arc::new(Timestamp::now),
    )
    .await;
    (sign_in, dir, db)
}

#[tokio::test]
async fn no_public_url_turns_everything_off() {
    let (sign_in, _dir, _db) = open(None, true).await;
    assert_eq!(sign_in.features(), Features::default());
    assert!(sign_in.webauthn().is_none());
    assert!(sign_in.oidc().is_none());
    assert!(sign_in.public_url().is_none());
}

#[tokio::test]
async fn a_public_url_set_later_applies_at_once() {
    let (sign_in, _dir, _db) = open(None, true).await;
    sign_in.set_public_url(url("http://localhost:5174"));
    assert_eq!(
        sign_in.features(),
        Features {
            passkeys: true,
            oidc_provider: true
        }
    );
    assert_eq!(
        sign_in.oidc().expect("provider").issuer(),
        "http://localhost:5174"
    );

    sign_in.set_public_url(url("https://media.example.com"));
    assert_eq!(
        sign_in.oidc().expect("provider").issuer(),
        "https://media.example.com"
    );
    assert_eq!(
        sign_in.public_url().map(|u| u.as_str()),
        Some("https://media.example.com".to_string())
    );

    sign_in.set_public_url(None);
    assert_eq!(sign_in.features(), Features::default());
}

#[tokio::test]
async fn password_only_turns_only_passkeys_off() {
    let (sign_in, _dir, _db) = open(url("https://media.example.com"), true).await;
    let provider = sign_in.oidc().expect("provider");

    sign_in.set_methods(SigninMethods::Password);
    assert_eq!(
        sign_in.features(),
        Features {
            passkeys: false,
            oidc_provider: true
        }
    );
    assert!(sign_in.webauthn().is_none());
    // The provider is the same one, so sign-ins in progress survive.
    assert!(Arc::ptr_eq(&provider, &sign_in.oidc().expect("provider")));

    sign_in.set_methods(SigninMethods::Both);
    assert!(sign_in.features().passkeys);
}

#[tokio::test]
async fn passkeys_switched_off_at_start_stay_off_with_a_url() {
    let (sign_in, _dir, _db) = open(url("https://media.example.com"), false).await;
    assert_eq!(
        sign_in.features(),
        Features {
            passkeys: false,
            oidc_provider: true
        }
    );
    // A new URL keeps the switch as it was.
    sign_in.set_public_url(url("https://other.example.com"));
    assert!(!sign_in.features().passkeys);
}

#[tokio::test]
async fn an_ip_address_has_no_passkeys() {
    let (sign_in, _dir, _db) = open(url("https://192.168.1.20"), true).await;
    assert_eq!(
        sign_in.features(),
        Features {
            passkeys: false,
            oidc_provider: true
        }
    );
    sign_in.set_public_url(url("http://192.168.1.20"));
    assert_eq!(sign_in.features(), Features::default());
}

#[tokio::test]
async fn the_signing_keys_stay_the_same_across_url_changes() {
    let (sign_in, _dir, _db) = open(url("https://a.example.com"), true).await;
    let before = sign_in.oidc().expect("provider").keys().signer().0;
    sign_in.set_public_url(url("https://b.example.com"));
    let after = sign_in.oidc().expect("provider").keys().signer().0;
    assert_eq!(before, after);
}

#[tokio::test]
async fn methods_list_what_works_now() {
    let (sign_in, _dir, _db) = open(url("https://media.example.com"), true).await;
    assert_eq!(sign_in.methods(), vec!["passkey", "password"]);
    assert!(sign_in.password_allowed());

    sign_in.set_methods(SigninMethods::Password);
    assert_eq!(sign_in.methods(), vec!["password"]);
    assert!(sign_in.password_allowed());

    sign_in.set_methods(SigninMethods::Passkey);
    assert_eq!(sign_in.methods(), vec!["passkey"]);
    assert!(!sign_in.password_allowed());
}

#[tokio::test]
async fn passkey_only_keeps_passwords_while_passkeys_cannot_work() {
    let (sign_in, _dir, _db) = open(None, true).await;
    sign_in.set_methods(SigninMethods::Passkey);
    assert_eq!(sign_in.methods(), vec!["password"]);
    assert!(sign_in.password_allowed());

    // An IP address cannot have passkeys either.
    sign_in.set_public_url(url("https://192.168.1.20"));
    assert!(sign_in.password_allowed());

    sign_in.set_public_url(url("https://media.example.com"));
    assert_eq!(sign_in.methods(), vec!["passkey"]);
    assert!(!sign_in.password_allowed());
}
