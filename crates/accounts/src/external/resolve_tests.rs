use serde_json::json;

use super::*;
use crate::external::testkit::{kit, Kit};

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
