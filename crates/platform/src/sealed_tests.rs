use super::*;
use crate::db::{dbtest, Db};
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
