//! The Go tests of `internal/accounts/access`, plus the store behaviour the
//! handlers rely on.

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
        .set_library_access("films", &[], &[])
        .await
        .expect("grants");
    assert_eq!(
        rx.try_recv().expect("a batch").to_vec(),
        [Change::access(), Change::library("films")]
    );
}

#[tokio::test]
async fn role_crud_and_membership() {
    let (service, users, _db) = setup().await;
    let alice = users
        .create("alice", "", "correct horse battery", false)
        .await
        .expect("alice");
    let role = service.create_role("editors").await.expect("create role");
    assert_eq!(role.name, "editors");
    assert_eq!(role.id.len(), 32);
    assert!(matches!(
        service.create_role("editors").await,
        Err(Error::NameTaken)
    ));
    assert!(matches!(
        service.create_role("Bad Name").await,
        Err(Error::InvalidName(_))
    ));
    assert_eq!(service.list_roles().await.expect("list").len(), 1);
    let renamed = service
        .rename_role(&role.id, "writers")
        .await
        .expect("rename");
    assert_eq!(renamed.name, "writers");
    assert!(matches!(
        service.rename_role("missing", "other").await,
        Err(Error::NotFound { .. })
    ));

    service
        .set_user_roles(&alice.id, &[role.id.clone(), role.id.clone()])
        .await
        .expect("set roles");
    assert_eq!(
        service.user_roles(&alice.id).await.expect("roles"),
        vec![role.id.clone()]
    );
    assert!(matches!(
        service.set_user_roles("missing", &[]).await,
        Err(Error::NotFound { .. })
    ));
    // The error names the missing role, not the user.
    assert!(matches!(
        service
            .set_user_roles(&alice.id, &["missing".to_string()])
            .await,
        Err(Error::NotFound { resource: "role", ref id }) if id == "missing"
    ));

    let grants = service.all_grants().await.expect("grants");
    assert_eq!(
        grants.user_roles.get(&alice.id),
        Some(&vec![role.id.clone()])
    );
    assert_eq!(
        grants.role_members.get(&role.id),
        Some(&vec![alice.id.clone()])
    );

    service.delete_role(&role.id).await.expect("delete");
    assert!(matches!(
        service.delete_role(&role.id).await,
        Err(Error::NotFound { .. })
    ));
    assert!(service
        .user_roles(&alice.id)
        .await
        .expect("roles")
        .is_empty());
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

    // A direct grant.
    service
        .set_library_access("lib-a", &[], std::slice::from_ref(&alice.id))
        .await
        .expect("grant");
    assert_eq!(
        service.libraries(&alice.id).await.expect("member"),
        vec!["lib-a".to_string()]
    );
    assert!(service.allowed(&alice.id, "lib-a").await.expect("allowed"));
    let (granted_roles, granted_users) = service.library_access("lib-a").await.expect("access");
    assert!(granted_roles.is_empty());
    assert_eq!(granted_users, vec![alice.id.clone()]);

    // A role grant counts too.
    let role = service.create_role("viewers").await.expect("role");
    service
        .set_user_roles(&alice.id, std::slice::from_ref(&role.id))
        .await
        .expect("roles");
    service
        .set_library_access("lib-b", std::slice::from_ref(&role.id), &[])
        .await
        .expect("role grant");
    assert_eq!(
        service.libraries(&alice.id).await.expect("member"),
        vec!["lib-a".to_string(), "lib-b".to_string()]
    );

    // Unknown ids change nothing.
    assert!(matches!(
        service.set_library_access("missing", &[], &[]).await,
        Err(Error::NotFound { .. })
    ));
    assert!(matches!(
        service
            .set_library_access("lib-a", &[], &["missing".to_string()])
            .await,
        Err(Error::NotFound { .. })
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

/// The stamp a title cache revalidates against moves when access changes.
#[tokio::test]
async fn set_library_access_moves_the_library_stamp() {
    let (service, _users, db) = setup().await;
    library(&db, "lib-a").await;
    let stamp = async || -> i64 {
        let row = db
            .query("SELECT updated_at FROM libraries WHERE id = 'lib-a'")
            .fetch_one(&db)
            .await
            .expect("stamp");
        row.get::<i64>("updated_at").expect("updated_at")
    };
    let before = stamp().await;
    service
        .set_library_access("lib-a", &[], &[])
        .await
        .expect("grant");
    let after = stamp().await;
    assert!(after > before, "stamp after = {after}, before = {before}");
    // The stamp never repeats even when the clock does not move.
    service
        .set_library_access("lib-a", &[], &[])
        .await
        .expect("grant");
    assert!(stamp().await > after);
}

#[tokio::test]
async fn grants_view_omits_missing_keys() {
    let (service, users, db) = setup().await;
    let alice = users
        .create("alice", "", "correct horse battery", false)
        .await
        .expect("alice");
    library(&db, "lib-a").await;
    service
        .set_library_access("lib-a", &[], std::slice::from_ref(&alice.id))
        .await
        .expect("grant");
    let grants = service.all_grants().await.expect("grants");
    assert!(grants.user_roles.is_empty());
    assert_eq!(
        grants.user_libraries.get(&alice.id),
        Some(&vec!["lib-a".to_string()])
    );
    assert!(grants.role_libraries.is_empty());
    assert!(grants.role_members.is_empty());
}
