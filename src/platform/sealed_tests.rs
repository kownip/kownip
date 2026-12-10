use super::*;
use crate::acquisition::clients::model::IndexerSettings;
use crate::acquisition::clients::store::Store;
use crate::platform::db::{dbtest, Db};
use crate::timestamp::Timestamp;

const KEY: &str = "nzb-api-key-0123456789";

#[test]
fn a_secret_seals_and_opens_again() {
    let key = SealingKey::generate();
    let sealed = key.seal("indexers/i1", &Secret::new(KEY));
    assert!(sealed.starts_with(PREFIX), "{sealed}");
    assert!(
        !sealed.contains(KEY),
        "the plain value is not in the sealed text"
    );
    assert_ne!(
        sealed,
        key.seal("indexers/i1", &Secret::new(KEY)),
        "a fresh nonce each time"
    );
    assert_eq!(key.open("indexers/i1", &sealed).unwrap().reveal(), KEY);
}

#[test]
fn an_empty_secret_stays_empty() {
    let key = SealingKey::generate();
    assert_eq!(key.seal("indexers/i1", &Secret::new("")), "");
    assert!(!key.open("indexers/i1", "").unwrap().is_set());
}

#[test]
fn a_plain_value_reads_as_it_is() {
    let key = SealingKey::generate();
    assert_eq!(key.open("indexers/i1", KEY).unwrap().reveal(), KEY);
}

#[test]
fn the_wrong_key_another_row_or_a_damaged_value_is_a_clear_error() {
    let key = SealingKey::generate();
    let sealed = key.seal("indexers/i1", &Secret::new(KEY));
    let wrong = SealError::WrongKey {
        row: "indexers/i1".into(),
    };
    assert_eq!(
        SealingKey::generate()
            .open("indexers/i1", &sealed)
            .unwrap_err(),
        wrong
    );
    assert_eq!(
        key.open("indexers/i2", &sealed).unwrap_err(),
        SealError::WrongKey {
            row: "indexers/i2".into()
        },
        "a value copied into another row does not open"
    );
    let mut damaged = sealed.clone();
    let last = damaged.pop().unwrap();
    damaged.push(if last == 'A' { 'B' } else { 'A' });
    assert_eq!(key.open("indexers/i1", &damaged).unwrap_err(), wrong);
    assert_eq!(
        key.open("indexers/i1", &format!("{PREFIX}!!")).unwrap_err(),
        wrong
    );
    let text = wrong.to_string();
    assert!(
        text.contains("indexers/i1") && text.contains("key file"),
        "{text}"
    );
}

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
async fn the_start_stops_only_when_no_sealed_secret_opens() {
    let db = dbtest::open_test_db().await;
    let dir = tempfile::tempdir().unwrap();
    insert_plain_client(&db, "c1", "client-password").await;
    install(&db, dir.path()).await.unwrap();
    // The only sealed value is damaged: nothing opens.
    set_raw_secret(&db, "download_clients", "c1", "sealed:v1:AAAA").await;
    let err = install(&db, dir.path()).await.unwrap_err();
    assert!(err.contains("no stored secret opens"), "{err}");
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

#[tokio::test]
async fn a_key_file_of_another_database_stops_the_start() {
    let db = dbtest::open_test_db().await;
    let dir = tempfile::tempdir().unwrap();
    insert_plain_client(&db, "c1", "client-password").await;
    install(&db, dir.path()).await.unwrap();

    std::fs::remove_file(key_path(dir.path())).unwrap();
    create_key(&key_path(dir.path())).unwrap();
    let err = install(&db, dir.path()).await.unwrap_err();
    assert!(
        err.contains("download_clients/c1") && err.contains("does not open"),
        "{err}"
    );
}

#[tokio::test]
async fn a_missing_key_file_with_sealed_values_stops_the_start() {
    let db = dbtest::open_test_db().await;
    let dir = tempfile::tempdir().unwrap();
    insert_plain_client(&db, "c1", "client-password").await;
    install(&db, dir.path()).await.unwrap();

    std::fs::remove_file(key_path(dir.path())).unwrap();
    let err = install(&db, dir.path()).await.unwrap_err();
    assert!(err.contains("is missing"), "{err}");
    assert!(
        !key_path(dir.path()).exists(),
        "no new key is made over sealed values"
    );
}

#[test]
fn a_bad_key_file_is_a_clear_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = key_path(dir.path());
    for bad in ["not a key\n", "abcd\n", "", "\n"] {
        std::fs::write(&path, bad).unwrap();
        assert!(
            matches!(read_key(&path), Err(SealError::KeyDamaged { .. })),
            "{bad:?}"
        );
    }
    std::fs::remove_file(&path).unwrap();
    assert!(read_key(&path).unwrap().is_none());
    let made = create_key(&path).unwrap();
    let read = read_key(&path).unwrap().unwrap();
    let sealed = made.seal("indexers/x", &Secret::new(KEY));
    assert_eq!(read.open("indexers/x", &sealed).unwrap().reveal(), KEY);
    assert!(create_key(&path).is_err(), "never over an existing key");
    assert_eq!(
        read_key(&path)
            .unwrap()
            .unwrap()
            .open("indexers/x", &sealed)
            .unwrap()
            .reveal(),
        KEY,
        "the existing key is kept"
    );
}

#[test]
fn creating_the_key_is_all_or_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = key_path(dir.path());
    // A temporary file a crash left behind does not get in the way.
    std::fs::write(dir.path().join(".secret.key.0011223344556677.tmp"), "").unwrap();
    create_key(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.len(), 65, "64 hex digits and a newline");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let names: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".tmp") && n != ".secret.key.0011223344556677.tmp")
        .collect();
    assert!(names.is_empty(), "no temporary file is left: {names:?}");
    // An existing (here: empty, as an older moss could leave after a
    // crash) key file is never replaced.
    std::fs::write(&path, "").unwrap();
    assert!(create_key(&path).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
}

#[tokio::test]
async fn a_damaged_key_file_gives_advice_the_user_can_follow() {
    let db = dbtest::open_test_db().await;
    let dir = tempfile::tempdir().unwrap();
    let path = key_path(dir.path());

    // Nothing sealed yet: deleting the file is safe, and the advice says so.
    std::fs::write(&path, "").unwrap();
    let err = install(&db, dir.path()).await.unwrap_err();
    assert!(err.contains("is damaged (empty)"), "{err}");
    assert!(
        err.contains("delete the file and start moss again"),
        "{err}"
    );
    std::fs::remove_file(&path).unwrap();

    // With sealed secrets the lost key is needed: restore it.
    insert_plain_client(&db, "c1", "client-password").await;
    install(&db, dir.path()).await.unwrap();
    std::fs::write(&path, "zz\n").unwrap();
    let err = install(&db, dir.path()).await.unwrap_err();
    assert!(err.contains("is damaged (not hex)"), "{err}");
    assert!(err.contains("restore the key file from a backup"), "{err}");
}
