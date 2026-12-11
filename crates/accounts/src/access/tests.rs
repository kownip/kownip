//! The library grant behaviour the handlers rely on.

use super::*;
use moss_platform::db::dbtest;
use moss_platform::timestamp::Timestamp;

async fn setup() -> (Service, std::sync::Arc<users::Service>, dbtest::TestDb) {
    let db = dbtest::open_test_db().await;
    let users = std::sync::Arc::new(users::Service::new(users::Store::new(db.db().clone())));
    let service = Service::new(Store::new(db.db().clone()), std::sync::Arc::clone(&users));
    (service, users, db)
}

async fn library(db: &Db, id: &str) {
    let now = Timestamp::now().0;
    db.query(
        "INSERT INTO libraries (id, name, kind, storage_type, root_path, created_at, updated_at) \
         VALUES (?, ?, 'movies', 'local', ?, ?, ?)",
    )
    .bind(id.to_string())
    .bind(format!("Library {id}"))
    .bind(format!("/{id}"))
    .bind(now)
    .bind(now)
    .execute(db)
    .await
    .expect("insert library");
}

/// The access change comes first and in the same batch, so a listener knows
/// the new grants when it decides who hears of the library.
#[tokio::test]
async fn new_grants_announce_the_access_then_the_library() {
    let (service, _users, db) = setup().await;
    library(db.db(), "films").await;
    let mut rx = db.db().changes().subscribe();
    service
        .set_library_access("films", &[])
        .await
        .expect("grants");
    assert_eq!(
        rx.try_recv().expect("a batch").to_vec(),
        [Change::access(), Change::library("films")]
    );
}

#[tokio::test]
async fn library_grants_decide_visibility() {
    let (service, users, db) = setup().await;
    let alice = users
        .create("alice", "", "correct horse battery", false)
        .await
        .expect("alice");
    let admin = users
        .create("root", "", "correct horse battery", true)
        .await
        .expect("root");
    library(&db, "lib-a").await;
    library(&db, "lib-b").await;

    // An administrator sees every library; a member starts with none.
    let all = service.libraries(&admin.id).await.expect("admin");
    assert_eq!(all, vec!["lib-a".to_string(), "lib-b".to_string()]);
    assert!(service
        .libraries(&alice.id)
        .await
        .expect("member")
        .is_empty());
    assert!(!service.allowed(&alice.id, "lib-a").await.expect("allowed"));

    // Granting via library access.
    service
        .set_library_access("lib-a", std::slice::from_ref(&alice.id))
        .await
        .expect("grant");
    assert_eq!(
        service.libraries(&alice.id).await.expect("member"),
        vec!["lib-a".to_string()]
    );
    assert!(service.allowed(&alice.id, "lib-a").await.expect("allowed"));
    assert_eq!(
        service.library_access("lib-a").await.expect("access"),
        vec![alice.id.clone()]
    );

    // Replacing grants via user libraries announces both added and removed libraries.
    let mut rx = db.db().changes().subscribe();
    service
        .set_user_libraries(&alice.id, &[String::from("lib-b"), String::from("lib-b")])
        .await
        .expect("user libraries");
    assert_eq!(
        service.user_libraries(&alice.id).await.expect("user libs"),
        vec!["lib-b".to_string()]
    );
    assert_eq!(
        service.libraries(&alice.id).await.expect("member"),
        vec!["lib-b".to_string()]
    );
    assert!(!service.allowed(&alice.id, "lib-a").await.expect("revoked"));
    assert!(service.allowed(&alice.id, "lib-b").await.expect("granted"));
    assert_eq!(
        rx.try_recv().expect("a batch").to_vec(),
        [
            Change::access_for(&alice.id),
            Change::library("lib-a"),
            Change::library("lib-b")
        ]
    );

    // Unknown ids change nothing.
    assert!(matches!(
        service.set_library_access("missing", &[]).await,
        Err(Error::NotFound {
            resource: "library",
            ..
        })
    ));
    assert!(matches!(
        service
            .set_library_access("lib-a", &["missing".to_string()])
            .await,
        Err(Error::NotFound {
            resource: "user",
            ..
        })
    ));
    assert!(matches!(
        service.set_user_libraries("missing", &[]).await,
        Err(Error::NotFound {
            resource: "user",
            ..
        })
    ));
    assert!(matches!(
        service
            .set_user_libraries(&alice.id, &["missing".to_string()])
            .await,
        Err(Error::NotFound {
            resource: "library",
            ..
        })
    ));

    // A disabled user sees none.
    users.set_disabled(&alice.id, true).await.expect("disable");
    assert!(service
        .libraries(&alice.id)
        .await
        .expect("disabled")
        .is_empty());
    // A missing user sees none, not an error.
    assert!(service
        .libraries("missing")
        .await
        .expect("missing")
        .is_empty());
}
