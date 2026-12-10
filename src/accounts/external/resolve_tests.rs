use serde_json::json;

use super::*;
use crate::accounts::external::testkit::{kit, Kit};

async fn sign_in(
    k: &Kit,
    sub: &str,
    claims: serde_json::Value,
) -> std::result::Result<Done, Refusal> {
    let checked = k.checked(sub, claims).await.expect("a checked answer");
    k.service.finish(checked).await.expect("no store failure")
}

fn signed_in(done: std::result::Result<Done, Refusal>) -> User {
    match done {
        Ok(Done::SignedIn { user, next, .. }) => {
            assert_eq!(next, "/library");
            user
        }
        other => panic!("not signed in: {other:?}"),
    }
}

async fn roles_of(k: &Kit, user: &str) -> Vec<String> {
    k.db.query("SELECT role_id FROM user_roles WHERE user_id = ?")
        .bind(user.to_string())
        .fetch_all(k.db.db())
        .await
        .unwrap()
        .iter()
        .map(|r| r.get::<String>("role_id").unwrap())
        .collect()
}

async fn has_password(k: &Kit, user: &str) -> bool {
    k.db.query("SELECT 1 FROM credentials WHERE user_id = ?")
        .bind(user.to_string())
        .fetch_optional(k.db.db())
        .await
        .unwrap()
        .is_some()
}

#[test]
fn usernames_from_what_the_provider_sent() {
    let account = |u: Option<&str>, e: Option<&str>| Account {
        issuer: "i".into(),
        subject: "s".into(),
        email: e.map(Into::into),
        email_verified: false,
        name: None,
        preferred_username: u.map(Into::into),
    };
    assert_eq!(
        username_base(&account(Some("Alice Smith!"), None)),
        "alicesmith"
    );
    assert_eq!(
        username_base(&account(None, Some("bob.j@example.com"))),
        "bob.j"
    );
    assert_eq!(username_base(&account(Some("ab"), None)), "user");
    assert_eq!(username_base(&account(None, None)), "user");
    assert_eq!(
        username_base(&account(Some(&"x".repeat(50)), None)).len(),
        32
    );
    assert_eq!(numbered(&"x".repeat(32), 12).len(), 32);
    assert_eq!(numbered("alice", 2), "alice-2");
}

#[tokio::test]
async fn an_unknown_account_is_refused_by_default() {
    let k = kit(UnknownUsers::Refuse).await;
    // A user with the same email is not matched.
    k.users
        .create_with_email(
            "alice",
            "Alice",
            "correct horse battery",
            false,
            Some("alice@example.com"),
        )
        .await
        .unwrap();
    let got = sign_in(
        &k,
        "alice-sub",
        json!({"email": "alice@example.com", "email_verified": true}),
    )
    .await;
    assert_eq!(got.unwrap_err(), Refusal::UnknownAccount);
    assert!(k
        .service
        .store()
        .link_by_account(&k.mock.issuer, "alice-sub")
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn create_makes_a_user_with_the_providers_roles_and_no_password() {
    let k = kit(UnknownUsers::Create).await;
    k.users
        .create_with_email(
            "alice",
            "Alice",
            "correct horse battery",
            false,
            Some("taken@example.com"),
        )
        .await
        .unwrap();
    let user = signed_in(
        sign_in(
            &k,
            "sub-1",
            json!({"preferred_username": "alice", "name": "Alice B", "email": "taken@example.com", "email_verified": true}),
        )
        .await,
    );
    assert_eq!(user.username, "alice-2");
    assert_eq!(user.display_name, "Alice B");
    assert!(!user.is_admin && !user.disabled);
    // The address belongs to someone else: left empty, never matched.
    assert_eq!(user.email, None);
    assert_eq!(roles_of(&k, &user.id).await, ["r1"]);
    assert!(!has_password(&k, &user.id).await);
    // The second sign-in finds the link, whatever the email says now.
    let again = signed_in(sign_in(&k, "sub-1", json!({"email": "new@example.com"})).await);
    assert_eq!(again.id, user.id);
    let link = k
        .service
        .store()
        .link_by_account(&k.mock.issuer, "sub-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.email.as_deref(), Some("new@example.com"));
    assert!(link.last_used_at.is_some());
}

#[tokio::test]
async fn a_verified_free_email_is_kept_an_unverified_one_is_not() {
    let k = kit(UnknownUsers::Create).await;
    let verified = signed_in(
        sign_in(
            &k,
            "s1",
            json!({"email": "One@Example.com", "email_verified": true}),
        )
        .await,
    );
    assert_eq!(verified.email.as_deref(), Some("one@example.com"));
    assert!(!verified.email_verified);
    let unverified = signed_in(sign_in(&k, "s2", json!({"email": "two@example.com"})).await);
    assert_eq!(unverified.email, None);
}

#[tokio::test]
async fn pending_waits_for_approval() {
    let k = kit(UnknownUsers::Pending).await;
    let got = sign_in(&k, "sub-1", json!({"preferred_username": "carol"})).await;
    assert_eq!(got.unwrap_err(), Refusal::PendingApproval);
    let waiting = k.service.pending().await.unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].username, "carol");
    assert_eq!(waiting[0].provider_id, k.provider_id);
    let user = k.users.by_id(&waiting[0].user_id).await.unwrap();
    assert!(user.disabled);
    // Again: still waiting, no second account.
    assert_eq!(
        sign_in(&k, "sub-1", json!({})).await.unwrap_err(),
        Refusal::PendingApproval
    );
    assert_eq!(k.service.pending().await.unwrap().len(), 1);

    k.service.approve(&user.id).await.unwrap();
    assert!(k.service.pending().await.unwrap().is_empty());
    let signed = signed_in(sign_in(&k, "sub-1", json!({})).await);
    assert_eq!(signed.id, user.id);
    assert!(matches!(
        k.service.approve(&user.id).await,
        Err(Error::NotFound)
    ));
    // A refusal after the approval finds no waiting account and deletes
    // nothing.
    assert!(matches!(
        k.service.refuse_pending(&user.id).await,
        Err(Error::NotFound)
    ));
    assert!(k.users.by_id(&user.id).await.is_ok());
}

#[tokio::test]
async fn a_disabled_linked_account_is_refused() {
    let k = kit(UnknownUsers::Create).await;
    let user = signed_in(sign_in(&k, "sub-1", json!({})).await);
    k.users.set_disabled(&user.id, true).await.unwrap();
    assert_eq!(
        sign_in(&k, "sub-1", json!({})).await.unwrap_err(),
        Refusal::AccountDisabled
    );
    // Disabling is not a request for approval.
    assert!(k.service.pending().await.unwrap().is_empty());
}

#[tokio::test]
async fn the_queue_holds_at_most_fifty_per_provider() {
    let k = kit(UnknownUsers::Pending).await;
    let now = Timestamp::now();
    for n in 0..MAX_PENDING {
        let id = format!("u{n}");
        k.db.query(
            "INSERT INTO users (id, username, display_name, is_admin, disabled, created_at, updated_at, approval_requested_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id.clone())
        .bind(format!("waiting{n}"))
        .bind(format!("Waiting {n}"))
        .bind(false)
        .bind(true)
        .bind(now.0)
        .bind(now.0)
        .bind(now.0)
        .execute(k.db.db())
        .await
        .unwrap();
        k.db.query(
            "INSERT INTO signin_links (id, user_id, provider_id, issuer, subject, created_at) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(format!("l{n}"))
        .bind(id)
        .bind(k.provider_id.clone())
        .bind(k.mock.issuer.clone())
        .bind(format!("waiting-sub-{n}"))
        .bind(now.0)
        .execute(k.db.db())
        .await
        .unwrap();
    }
    assert_eq!(
        sign_in(&k, "one-more", json!({})).await.unwrap_err(),
        Refusal::UnknownAccount
    );
    assert_eq!(
        k.service.pending().await.unwrap().len(),
        MAX_PENDING as usize
    );
}

#[tokio::test]
async fn refusing_a_waiting_account_deletes_it() {
    let k = kit(UnknownUsers::Pending).await;
    sign_in(&k, "sub-1", json!({})).await.unwrap_err();
    let user_id = k.service.pending().await.unwrap()[0].user_id.clone();
    k.service.refuse_pending(&user_id).await.unwrap();
    assert!(matches!(
        k.users.by_id(&user_id).await,
        Err(users::Error::NotFound)
    ));
    assert!(roles_of(&k, &user_id).await.is_empty());
    assert!(k
        .service
        .store()
        .link_by_account(&k.mock.issuer, "sub-1")
        .await
        .unwrap()
        .is_none());
    assert!(matches!(
        k.service.refuse_pending(&user_id).await,
        Err(Error::NotFound)
    ));
    // An ordinary user is not in the queue and cannot be deleted this way.
    let plain = k
        .users
        .create("dave", "Dave", "correct horse battery", false)
        .await
        .unwrap();
    assert!(matches!(
        k.service.refuse_pending(&plain.id).await,
        Err(Error::NotFound)
    ));
}

/// A name taken between the check and the insert is not an error: the
/// insert writes nothing and leaves the transaction usable, so the next name
/// is tried.
#[tokio::test]
async fn an_insert_of_a_taken_name_writes_nothing() {
    let k = kit(UnknownUsers::Create).await;
    k.users
        .create("alice", "Alice", "correct horse battery", false)
        .await
        .unwrap();
    let now = Timestamp::now();
    let user = |id: &str, name: &str| User {
        id: id.into(),
        username: name.into(),
        display_name: name.into(),
        is_admin: false,
        disabled: false,
        created_at: now,
        updated_at: now,
        email: None,
        email_verified: false,
    };
    let mut tx = k.db.begin().await.unwrap();
    assert!(
        !users::Store::insert_without_password_on(&mut tx, &user("x1", "alice"), None)
            .await
            .unwrap()
    );
    assert!(
        users::Store::insert_without_password_on(&mut tx, &user("x2", "alice-2"), None)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    assert_eq!(k.users.by_id("x2").await.unwrap().username, "alice-2");
}

#[tokio::test]
async fn deleting_the_provider_removes_its_waiting_accounts() {
    let k = kit(UnknownUsers::Pending).await;
    sign_in(&k, "sub-1", json!({})).await.unwrap_err();
    let waiting = k.service.pending().await.unwrap()[0].user_id.clone();
    assert!(matches!(
        k.service.delete(&k.provider_id, false).await,
        Err(Error::HasDependents(1))
    ));
    k.service.delete(&k.provider_id, true).await.unwrap();
    assert!(matches!(
        k.users.by_id(&waiting).await,
        Err(users::Error::NotFound)
    ));
    assert!(k.service.pending().await.unwrap().is_empty());
}
