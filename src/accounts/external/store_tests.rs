use super::*;
use crate::platform::db::dbtest::open_test_db;

fn provider(id: &str, label: &str, issuer: &str) -> Provider {
    Provider {
        id: id.to_string(),
        label: label.to_string(),
        enabled: false,
        issuer: issuer.to_string(),
        client_id: "moss".to_string(),
        secret: Secret::new("s3cret"),
        secret_unreadable: false,
        scopes: "openid profile email".to_string(),
        unknown_users: UnknownUsers::Refuse,
        allow_http: false,
        ca_cert: None,
        position: 1,
        role_ids: vec!["r1".to_string()],
        created_at: Timestamp(1000),
        updated_at: Timestamp(1000),
    }
}

fn link(id: &str, user: &str, provider: &str, issuer: &str, subject: &str) -> Link {
    Link {
        id: id.to_string(),
        user_id: user.to_string(),
        provider_id: provider.to_string(),
        provider_label: String::new(),
        issuer: issuer.to_string(),
        subject: subject.to_string(),
        email: None,
        username: None,
        created_at: Timestamp(2000),
        last_used_at: None,
    }
}

#[tokio::test]
async fn a_provider_round_trips_with_its_secret_sealed() {
    let db = open_test_db().await;
    let store = Store::new(db.db().clone());
    let p = provider("p1", "Pocket ID", "https://id.example.com");
    store.insert(&p).await.unwrap();
    assert_eq!(store.get("p1").await.unwrap(), p);
    assert_eq!(store.list().await.unwrap(), vec![p]);
    let row = db
        .query("SELECT secret FROM signin_providers WHERE id = 'p1'")
        .fetch_one(&db)
        .await
        .unwrap();
    let stored: String = row.get("secret").unwrap();
    assert!(sealed::is_sealed(&stored), "{stored}");
    assert!(!stored.contains("s3cret"));
}

#[tokio::test]
async fn a_left_out_secret_is_kept_and_an_empty_one_clears_it() {
    let db = open_test_db().await;
    let store = Store::new(db.db().clone());
    let mut p = provider("p1", "Pocket ID", "https://id.example.com");
    store.insert(&p).await.unwrap();
    p.label = "Home".to_string();
    p.secret = Secret::default();
    store.update(&p, &SecretChange::Keep).await.unwrap();
    let got = store.get("p1").await.unwrap();
    assert_eq!(got.label, "Home");
    assert_eq!(got.secret.reveal(), "s3cret");
    store
        .update(&p, &SecretChange::Set(Secret::default()))
        .await
        .unwrap();
    assert!(!store.get("p1").await.unwrap().secret.is_set());
}

#[tokio::test]
async fn labels_and_issuers_are_unique() {
    let db = open_test_db().await;
    let store = Store::new(db.db().clone());
    store
        .insert(&provider("p1", "Pocket ID", "https://id.example.com"))
        .await
        .unwrap();
    let same_label = provider("p2", "POCKET id ", "https://other.example.com");
    assert!(matches!(
        store.insert(&same_label).await,
        Err(Error::LabelTaken)
    ));
    let same_issuer = provider("p2", "Other", "https://id.example.com");
    assert!(matches!(
        store.insert(&same_issuer).await,
        Err(Error::IssuerTaken)
    ));
    store
        .insert(&provider("p2", "Other", "https://other.example.com"))
        .await
        .unwrap();
    let mut moved = provider("p2", "Other", "https://id.example.com");
    moved.position = 2;
    assert!(matches!(
        store.update(&moved, &SecretChange::Keep).await,
        Err(Error::IssuerTaken)
    ));
}

#[tokio::test]
async fn the_issuer_stays_while_accounts_are_linked() {
    let db = open_test_db().await;
    let store = Store::new(db.db().clone());
    let mut p = provider("p1", "Pocket ID", "https://id.example.com");
    store.insert(&p).await.unwrap();
    store
        .insert_link(&link("l1", "u1", "p1", "https://id.example.com", "sub-1"))
        .await
        .unwrap();
    p.issuer = "https://new.example.com".to_string();
    assert!(matches!(
        store.update(&p, &SecretChange::Keep).await,
        Err(Error::IssuerHasLinks)
    ));
    // The client id may change: the subject belongs to the issuer.
    let mut p = store.get("p1").await.unwrap();
    p.client_id = "other".to_string();
    store.update(&p, &SecretChange::Keep).await.unwrap();
    assert_eq!(store.link_counts().await.unwrap()["p1"], 1);
}

#[tokio::test]
async fn one_outside_account_serves_one_user() {
    let db = open_test_db().await;
    let store = Store::new(db.db().clone());
    store
        .insert(&provider("p1", "Pocket ID", "https://id.example.com"))
        .await
        .unwrap();
    store
        .insert_link(&link("l1", "u1", "p1", "https://id.example.com", "sub-1"))
        .await
        .unwrap();
    // A second account of the same provider for the same user is fine.
    store
        .insert_link(&link("l2", "u1", "p1", "https://id.example.com", "sub-2"))
        .await
        .unwrap();
    assert!(matches!(
        store
            .insert_link(&link("l3", "u2", "p1", "https://id.example.com", "sub-1"))
            .await,
        Err(Error::LinkTaken)
    ));
    // The subject compares exactly.
    store
        .insert_link(&link("l4", "u2", "p1", "https://id.example.com", "SUB-1"))
        .await
        .unwrap();
    let found = store
        .link_by_account("https://id.example.com", "sub-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!((found.id.as_str(), found.user_id.as_str()), ("l1", "u1"));
    assert_eq!(found.provider_label, "Pocket ID");
    let mine: Vec<String> = store
        .links_of("u1")
        .await
        .unwrap()
        .into_iter()
        .map(|l| l.id)
        .collect();
    assert_eq!(mine, ["l1", "l2"]);
}

#[tokio::test]
async fn delete_refuses_dependents_unless_told_and_removes_links_and_roles() {
    let db = open_test_db().await;
    let store = Store::new(db.db().clone());
    store
        .insert(&provider("p1", "Pocket ID", "https://id.example.com"))
        .await
        .unwrap();
    store
        .insert(&Provider {
            enabled: true,
            ..provider("p2", "Other", "https://other.example.com")
        })
        .await
        .unwrap();
    let issuer = "https://id.example.com";
    // u1 has only this link; u2 also has a password; u3 also a link of p2.
    store
        .insert_link(&link("l1", "u1", "p1", issuer, "a"))
        .await
        .unwrap();
    store
        .insert_link(&link("l2", "u2", "p1", issuer, "b"))
        .await
        .unwrap();
    store
        .insert_link(&link("l3", "u3", "p1", issuer, "c"))
        .await
        .unwrap();
    store
        .insert_link(&link("l4", "u3", "p2", "https://other.example.com", "c"))
        .await
        .unwrap();
    db.query("INSERT INTO credentials (user_id, password_hash, updated_at) VALUES ('u2', 'x', 1)")
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(store.dependents("p1").await.unwrap(), 1);
    // A link of a turned-off provider is no other way in.
    db.query("UPDATE signin_providers SET enabled = ? WHERE id = 'p2'")
        .bind(false)
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(store.dependents("p1").await.unwrap(), 2);
    db.query("UPDATE signin_providers SET enabled = ? WHERE id = 'p2'")
        .bind(true)
        .execute(&db)
        .await
        .unwrap();
    // Sessions signed in through l1 (p1) and l4 (p2), and one revoked earlier.
    for (session, link, revoked) in [
        ("s1", "l1", None),
        ("s2", "l4", None),
        ("s3", "l1", Some(5)),
    ] {
        db.query(
            "INSERT INTO auth_sessions (id, user_id, token_hash, created_at, last_seen_at, \
             expires_at, revoked_at, signed_in_at, signin_link_id) VALUES (?, 'u1', ?, 1, 1, 9, ?, 1, ?)",
        )
        .bind(session)
        .bind(format!("hash-{session}"))
        .bind(revoked)
        .bind(link)
        .execute(&db)
        .await
        .unwrap();
    }
    assert!(matches!(
        store.delete("p1", false, Timestamp(7)).await,
        Err(Error::HasDependents(1))
    ));
    let ended = store.delete("p1", true, Timestamp(7)).await.unwrap();
    assert_eq!(ended, ["s1"], "only the open session of a deleted link");
    for (session, want) in [("s1", Some(7)), ("s2", None), ("s3", Some(5))] {
        let row = db
            .query("SELECT revoked_at FROM auth_sessions WHERE id = ?")
            .bind(session)
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(
            row.get::<Option<i64>>("revoked_at").unwrap(),
            want,
            "{session}"
        );
    }
    assert!(matches!(store.get("p1").await, Err(Error::NotFound)));
    for (table, column) in [
        ("signin_links", "provider_id"),
        ("signin_provider_roles", "provider_id"),
    ] {
        let row = db
            .query(&format!(
                "SELECT COUNT(*) AS n FROM {table} WHERE {column} = 'p1'"
            ))
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(row.get::<i64>("n").unwrap(), 0, "{table}");
    }
    assert_eq!(store.links_of("u3").await.unwrap().len(), 1);
    assert!(matches!(
        store.delete("p1", true, Timestamp(8)).await,
        Err(Error::NotFound)
    ));
}

/// A delete holds the rows of the provider's linked users, so it waits for
/// a removal of another way in that holds one (ways_in::lock_user), and
/// counts dependents after it. Postgres only: SQLite runs writers in turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_waits_for_a_held_user_row() {
    let db = open_test_db().await;
    if !db.is_postgres() {
        return;
    }
    let store = Store::new(db.db().clone());
    store
        .insert(&provider("p1", "Pocket ID", "https://id.example.com"))
        .await
        .unwrap();
    db.query(
        "INSERT INTO users (id, username, display_name, is_admin, disabled, created_at, updated_at) \
         VALUES ('u1', 'alice', 'Alice', ?, ?, 1, 1)",
    )
    .bind(false)
    .bind(false)
    .execute(&db)
    .await
    .unwrap();
    db.query("INSERT INTO credentials (user_id, password_hash, updated_at) VALUES ('u1', 'x', 1)")
        .execute(&db)
        .await
        .unwrap();
    store
        .insert_link(&link("l1", "u1", "p1", "https://id.example.com", "a"))
        .await
        .unwrap();
    // A password removal in flight: it holds the row and drops the password.
    let mut removal = db.begin().await.unwrap();
    crate::accounts::ways_in::lock_user(&mut removal, "u1")
        .await
        .unwrap();
    removal
        .execute(removal.query("DELETE FROM credentials WHERE user_id = 'u1'"))
        .await
        .unwrap();
    let delete = tokio::spawn({
        let store = Store::new(db.db().clone());
        async move { store.delete("p1", false, Timestamp(7)).await }
    });
    // Wait until the delete is blocked on the row lock.
    loop {
        let waiting: i64 = db
            .query(
                "SELECT COUNT(*) AS n FROM pg_stat_activity WHERE wait_event_type = 'Lock' \
                 AND query LIKE '%signin_links WHERE provider_id%FOR NO KEY UPDATE%'",
            )
            .fetch_one(&db)
            .await
            .unwrap()
            .get("n")
            .unwrap();
        if waiting > 0 {
            break;
        }
        assert!(!delete.is_finished(), "the delete must wait for the row");
        tokio::task::yield_now().await;
    }
    removal.commit().await.unwrap();
    // Now u1 depends on the provider alone.
    assert!(matches!(
        delete.await.unwrap(),
        Err(Error::HasDependents(1))
    ));
}
