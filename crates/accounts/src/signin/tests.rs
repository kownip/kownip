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
    let users = users::Service::new(users::Store::new(db.db().clone()));
    let sign_in = SignIn::open(
        db.db().clone(),
        &users,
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
