//! The client store keeps its secrets sealed with the platform's sealing key
//! (moss_platform::sealed), and the start seals old plain rows.

use std::os::unix::fs::PermissionsExt as _;

use moss_platform::db::{dbtest, Db};
use moss_platform::sealed::{install, is_sealed, key_path, reseal_all, SealingKey};
use moss_platform::secrets::Secret;
use moss_platform::timestamp::Timestamp;

use super::model::IndexerSettings;
use super::store::Store;

const KEY: &str = "nzb-api-key-0123456789";

fn indexer_settings(name: &str) -> IndexerSettings {
    IndexerSettings {
        name: name.into(),
        kind: "newznab".into(),
        base_url: "https://indexer.example".into(),
        api_path: "/api".into(),
        categories: vec![2000],
        extra_query: String::new(),
        priority: 25,
        enable_automatic_search: true,
        enable_interactive_search: true,
        minimum_seeders: 1,
        query_limit: None,
        grab_limit: None,
        limit_period: Default::default(),
        search_pages: 3,
        cache_minutes: 0,
        download_client_id: None,
        tags: Vec::new(),
        rss: true,
        multi_languages: Vec::new(),
    }
}

async fn raw_secret(db: &Db, table: &str, id: &str) -> String {
    db.query(&format!("SELECT secret FROM {table} WHERE id = ?"))
        .bind(id)
        .fetch_one(db)
        .await
        .unwrap()
        .get("secret")
        .unwrap()
}

async fn set_raw_secret(db: &Db, table: &str, id: &str, value: &str) {
    db.query(&format!("UPDATE {table} SET secret = ? WHERE id = ?"))
        .bind(value)
        .bind(id)
        .execute(db)
        .await
        .unwrap();
}

/// A download client row as an older moss left it: the password plain.
async fn insert_plain_client(db: &Db, id: &str, secret: &str) {
    let now = Timestamp::now().0;
    db.query(
        "INSERT INTO download_clients (id, name_key, body, secret, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(id)
    .bind("{}")
    .bind(secret)
    .bind(now)
    .bind(now)
    .execute(db)
    .await
    .unwrap();
}

#[tokio::test]
async fn the_store_keeps_secrets_sealed_and_reads_them_back() {
    let db = dbtest::open_test_db().await;
    let store = Store::new(db.db().clone());
    store
        .create_indexer(
            "i1",
            &indexer_settings("One"),
            &Secret::new(KEY),
            Some(true),
            Timestamp::now(),
        )
        .await
        .unwrap();
    let raw = raw_secret(&db, "indexers", "i1").await;
    assert!(is_sealed(&raw), "stored sealed: {raw}");
    assert!(!raw.contains(KEY));
    assert_eq!(
        store.get_indexer("i1").await.unwrap().row.secret.reveal(),
        KEY
    );
    assert_eq!(
        store.list_indexers().await.unwrap()[0].row.secret.reveal(),
        KEY
    );
}

#[tokio::test]
async fn a_store_with_another_key_reads_the_secret_as_unreadable() {
    let db = dbtest::open_test_db().await;
    let store = Store::new(db.db().clone());
    store
        .create_indexer(
            "i1",
            &indexer_settings("One"),
            &Secret::new(KEY),
            Some(true),
            Timestamp::now(),
        )
        .await
        .unwrap();
    // The same rows read with another key.
    db.set_sealing_key(SealingKey::generate());
    let read = store.get_indexer("i1").await.unwrap();
    assert!(read.row.secret_unreadable);
    assert!(!read.row.secret.is_set());
}

#[tokio::test]
async fn one_damaged_secret_does_not_stop_the_start() {
    let db = dbtest::open_test_db().await;
    let dir = tempfile::tempdir().unwrap();
    install(&db, dir.path()).await.unwrap();
    let store = Store::new(db.db().clone());
    for (id, name, key) in [("i1", "One", "key-one"), ("i2", "Two", KEY)] {
        store
            .create_indexer(
                id,
                &indexer_settings(name),
                &Secret::new(key),
                Some(true),
                Timestamp::now(),
            )
            .await
            .unwrap();
    }
    // i2's value copied into i1 (it does not open there), then a start.
    let i2 = raw_secret(&db, "indexers", "i2").await;
    set_raw_secret(&db, "indexers", "i1", &i2).await;
    install(&db, dir.path()).await.unwrap();

    let i1 = store.get_indexer("i1").await.unwrap();
    assert!(i1.row.secret_unreadable && !i1.row.secret.is_set());
    let i2 = store.get_indexer("i2").await.unwrap();
    assert!(!i2.row.secret_unreadable);
    assert_eq!(i2.row.secret.reveal(), KEY);
    assert_eq!(
        store.list_indexers().await.unwrap().len(),
        2,
        "the list reads"
    );

    // A save without a new key keeps the problem; entering it clears it.
    let settings = i1.row.settings.clone();
    let kept = store
        .update_indexer("i1", &settings, None, Some(true), Timestamp::now())
        .await
        .unwrap();
    assert!(kept.row.secret_unreadable);
    let fixed = store
        .update_indexer(
            "i1",
            &settings,
            Some(&Secret::new("key-one")),
            Some(true),
            Timestamp::now(),
        )
        .await
        .unwrap();
    assert!(!fixed.row.secret_unreadable);
    assert_eq!(fixed.row.secret.reveal(), "key-one");
}

#[tokio::test]
async fn the_first_start_creates_the_key_and_seals_old_plain_values() {
    let db = dbtest::open_test_db().await;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(db.db().clone());
    store
        .create_indexer(
            "i1",
            &indexer_settings("One"),
            &Secret::new(""),
            Some(true),
            Timestamp::now(),
        )
        .await
        .unwrap();
    store
        .create_indexer(
            "i2",
            &indexer_settings("Two"),
            &Secret::new(""),
            Some(true),
            Timestamp::now(),
        )
        .await
        .unwrap();
    // As an older moss left them: plain values, and one indexer without a key.
    set_raw_secret(&db, "indexers", "i1", KEY).await;
    insert_plain_client(&db, "c1", "client-password").await;

    install(&db, dir.path()).await.unwrap();

    let path = key_path(dir.path());
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "the key file is mode 0600");
    let i1 = raw_secret(&db, "indexers", "i1").await;
    let c1 = raw_secret(&db, "download_clients", "c1").await;
    assert!(is_sealed(&i1) && is_sealed(&c1), "{i1} {c1}");
    assert_eq!(
        raw_secret(&db, "indexers", "i2").await,
        "",
        "no secret stays empty"
    );
    // They still work.
    assert_eq!(
        store.get_indexer("i1").await.unwrap().row.secret.reveal(),
        KEY
    );
    let key = db.sealing_key().unwrap();
    assert_eq!(
        key.open("download_clients/c1", &c1).unwrap().reveal(),
        "client-password"
    );

    // The next start reads the same key and seals nothing again.
    install(&db, dir.path()).await.unwrap();
    assert_eq!(raw_secret(&db, "indexers", "i1").await, i1, "idempotent");
    assert_eq!(reseal_all(&db).await.unwrap(), 0);
    assert_eq!(
        store.get_indexer("i1").await.unwrap().row.secret.reveal(),
        KEY
    );
}

/// `0008_downloaders` left each built-in Usenet client's one password sealed
/// as it was; the start turns it into the password of the client's first
/// account, once.
#[tokio::test]
async fn resealing_account_passwords_turns_an_old_plain_secret_into_the_map_for_the_first_account_once(
) {
    use super::model::{AccountPasswords, Mode};
    use crate::testing::{account, usenet_client};

    let db = dbtest::open_test_db().await;
    let store = Store::new(db.db().clone());
    let settings = usenet_client(
        "Usenet",
        Mode::Download,
        vec![
            account("first", "news.example", 563, 8),
            account("second", "backup.example", 563, 4),
        ],
    );
    let now = Timestamp::now();
    store
        .create_client("u1", &settings, &Secret::new("hunter2"), now)
        .await
        .unwrap();
    let sab = super::model::ClientSettings {
        kind: "sabnzbd".into(),
        name: "SAB".into(),
        mode: None,
        accounts: Vec::new(),
        verify: None,
        ..settings.clone()
    };
    store
        .create_client("s1", &sab, &Secret::new(KEY), now)
        .await
        .unwrap();

    assert_eq!(store.reseal_account_passwords().await.unwrap(), 1);
    let client = store.get_client("u1").await.unwrap();
    let map = AccountPasswords::parse(&client.secret).expect("a password map");
    assert_eq!(map.ids().collect::<Vec<_>>(), ["first"]);
    assert_eq!(map.get("first"), "hunter2");
    let passwords: Vec<(String, String)> = client
        .settings
        .servers(&client.secret)
        .into_iter()
        .map(|s| (s.id, s.password))
        .collect();
    assert_eq!(
        passwords,
        [
            ("first".to_string(), "hunter2".to_string()),
            ("second".to_string(), String::new())
        ]
    );
    // Another kind of client keeps its secret.
    assert_eq!(store.get_client("s1").await.unwrap().secret.reveal(), KEY);

    // Again: nothing changes, not even the sealed bytes.
    let before = raw_secret(db.db(), "download_clients", "u1").await;
    assert_eq!(store.reseal_account_passwords().await.unwrap(), 0);
    assert_eq!(raw_secret(db.db(), "download_clients", "u1").await, before);
    assert_eq!(store.get_client("u1").await.unwrap().secret, client.secret);
}
