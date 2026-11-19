use std::collections::BTreeMap;

use super::*;
use crate::admin::settings::service::{BoxFuture, Stored};

fn store(dir: &tempfile::TempDir) -> FileStore {
    FileStore::open(dir.path().join("settings.toml")).expect("open")
}

fn one(key: &str, value: &str) -> BTreeMap<String, String> {
    BTreeMap::from([(key.to_string(), value.to_string())])
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read file")
}

#[test]
fn a_missing_file_is_an_empty_store() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir);
    assert!(!store.existed());
    assert!(store.all().is_empty());
}

#[test]
fn values_round_trip_through_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let first = store(&dir);
    let set = BTreeMap::from([
        ("KOWNIP_PLAYBACK_LINK_TTL".to_string(), "2h0m0s".to_string()),
        ("KOWNIP_JOBS_WORKERS".to_string(), "3".to_string()),
        ("KOWNIP_SERVER_LOG_LEVEL".to_string(), "debug".to_string()),
    ]);
    first.apply(&set, &[]).unwrap();

    let body = text(first.path());
    assert!(body.contains("[jobs]"), "{body}");
    assert!(
        body.contains("workers = 3"),
        "integer stays a TOML integer: {body}"
    );
    assert!(body.contains("link_ttl = "), "{body}");

    let second = store(&dir);
    assert!(second.existed());
    assert_eq!(second.all(), first.all());
    assert_eq!(second.all()["KOWNIP_JOBS_WORKERS"], "3");
}

#[test]
fn apply_removes_entries() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir);
    store
        .apply(&one("KOWNIP_SERVER_LOG_LEVEL", "debug"), &[])
        .unwrap();
    store
        .apply(&BTreeMap::new(), &["KOWNIP_SERVER_LOG_LEVEL".to_string()])
        .unwrap();
    assert!(store.all().is_empty());
    assert!(self::store(&dir).all().is_empty());
}

#[test]
fn an_unknown_key_is_named_in_the_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    std::fs::write(&path, "[playback]\nno_such_thing = \"x\"\n").unwrap();
    let err = FileStore::open(&path).err().expect("must fail");
    assert!(err.message().contains("playback.no_such_thing"), "{err}");
}

#[test]
fn a_wrong_type_is_named_in_the_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    std::fs::write(&path, "[jobs]\nworkers = \"three\"\n").unwrap();
    let err = FileStore::open(&path).err().expect("must fail");
    assert!(err.message().contains("jobs.workers"), "{err}");
}

#[test]
fn an_out_of_range_value_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    std::fs::write(&path, "[server]\nlog_level = \"loud\"\n").unwrap();
    let err = FileStore::open(&path).err().expect("must fail");
    assert!(err.message().contains("server.log_level"), "{err}");
}

#[test]
fn a_secret_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    std::fs::write(&path, "[metadata]\ntmdb_api_key = \"abc\"\n").unwrap();
    let err = FileStore::open(&path).err().expect("must fail");
    assert!(err.message().contains("secret"), "{err}");
}

#[test]
fn an_environment_only_setting_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    std::fs::write(&path, "[server]\nhttp_addr = \"0.0.0.0:80\"\n").unwrap();
    let err = FileStore::open(&path).err().expect("must fail");
    assert!(err.message().contains("environment"), "{err}");
}

#[test]
fn a_broken_file_is_an_error_not_an_empty_store() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    std::fs::write(&path, "this is = not [ toml").unwrap();
    assert!(FileStore::open(&path).is_err());
}

#[test]
fn a_failed_write_leaves_the_file_and_memory_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir);
    store
        .apply(&one("KOWNIP_SERVER_LOG_LEVEL", "debug"), &[])
        .unwrap();
    let before = text(store.path());

    // A directory where the temp file goes makes the write fail.
    let mut tmp = store.path().as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::create_dir(&tmp).unwrap();

    let err = store.apply(&one("KOWNIP_JOBS_WORKERS", "4"), &[]);
    assert!(err.is_err());
    assert_eq!(text(store.path()), before);
    assert_eq!(store.all().len(), 1);
}

#[test]
fn a_leftover_temp_file_does_not_touch_the_live_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir);
    store
        .apply(&one("KOWNIP_SERVER_LOG_LEVEL", "debug"), &[])
        .unwrap();
    let mut tmp = store.path().as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, "garbage from a crash").unwrap();

    assert_eq!(self::store(&dir).all()["KOWNIP_SERVER_LOG_LEVEL"], "debug");
    store.apply(&one("KOWNIP_JOBS_WORKERS", "2"), &[]).unwrap();
    assert_eq!(self::store(&dir).all().len(), 2);
}

#[cfg(unix)]
#[test]
fn the_file_is_private_to_the_owner() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir);
    store
        .apply(&one("KOWNIP_SERVER_LOG_LEVEL", "debug"), &[])
        .unwrap();
    let mode = std::fs::metadata(store.path())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn replace_puts_the_old_values_back() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(&dir);
    store
        .apply(&one("KOWNIP_SERVER_LOG_LEVEL", "debug"), &[])
        .unwrap();
    let old = store.all();
    store.apply(&one("KOWNIP_JOBS_WORKERS", "9"), &[]).unwrap();
    store.replace(old.clone()).unwrap();
    assert_eq!(store.all(), old);
    assert_eq!(self::store(&dir).all(), old);
}

/// A database stand-in that can be told to fail.
#[derive(Default)]
struct FakeDb {
    rows: std::sync::Mutex<BTreeMap<String, String>>,
    fail: std::sync::atomic::AtomicBool,
}

impl Stored for FakeDb {
    fn all(&self) -> BoxFuture<'_, Result<BTreeMap<String, String>, Error>> {
        Box::pin(async move { Ok(self.rows.lock().unwrap().clone()) })
    }

    fn apply(
        &self,
        set: BTreeMap<String, String>,
        remove: Vec<String>,
    ) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(Error::new("database down"));
            }
            let mut rows = self.rows.lock().unwrap();
            rows.extend(set);
            for key in remove {
                rows.remove(&key);
            }
            Ok(())
        })
    }
}

fn split(dir: &tempfile::TempDir) -> (Split, std::sync::Arc<FakeDb>) {
    let db = std::sync::Arc::new(FakeDb::default());
    let file = std::sync::Arc::new(store(dir));
    (Split::new(file, db.clone()), db)
}

#[tokio::test]
async fn secrets_go_to_the_database_and_the_rest_to_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let (split, db) = split(&dir);
    let set = BTreeMap::from([
        ("KOWNIP_JOBS_WORKERS".to_string(), "3".to_string()),
        (
            "KOWNIP_METADATA_TMDB_API_KEY".to_string(),
            "abc".to_string(),
        ),
    ]);
    split.apply(set, vec![]).await.unwrap();

    let rows = db.rows.lock().unwrap().clone();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows["KOWNIP_METADATA_TMDB_API_KEY"], "abc");
    let file = store(&dir).all();
    assert_eq!(file.len(), 1);
    assert_eq!(file["KOWNIP_JOBS_WORKERS"], "3");

    let all = split.all().await.unwrap();
    assert_eq!(all.len(), 2);
}

#[tokio::test]
async fn a_database_row_for_a_plain_setting_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let (split, db) = split(&dir);
    db.rows
        .lock()
        .unwrap()
        .insert("KOWNIP_JOBS_WORKERS".to_string(), "8".to_string());
    assert!(split.all().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_database_failure_puts_the_file_back() {
    let dir = tempfile::tempdir().unwrap();
    let (split, db) = split(&dir);
    split
        .apply(one("KOWNIP_JOBS_WORKERS", "3"), vec![])
        .await
        .unwrap();
    let before = text(&dir.path().join("settings.toml"));

    db.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let set = BTreeMap::from([
        ("KOWNIP_JOBS_WORKERS".to_string(), "9".to_string()),
        (
            "KOWNIP_METADATA_TMDB_API_KEY".to_string(),
            "abc".to_string(),
        ),
    ]);
    let err = split.apply(set, vec![]).await.expect_err("must fail");
    assert!(err.message().contains("database down"), "{err}");
    assert_eq!(text(&dir.path().join("settings.toml")), before);
    assert_eq!(split.all().await.unwrap()["KOWNIP_JOBS_WORKERS"], "3");
}

#[tokio::test]
async fn an_unknown_key_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (split, _db) = split(&dir);
    let set = BTreeMap::from([
        ("KOWNIP_JOBS_WORKERS".to_string(), "3".to_string()),
        ("KOWNIP_BOGUS".to_string(), "x".to_string()),
    ]);
    assert!(split.apply(set, vec![]).await.is_err());
    assert!(split.all().await.unwrap().is_empty());
}

async fn rows(db: &crate::admin::settings::store::Store, pairs: &[(&str, &str)]) {
    let set: BTreeMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    db.apply(&set, &[]).await.unwrap();
}

#[tokio::test]
async fn the_first_start_moves_plain_rows_into_the_file_and_keeps_secrets() {
    use crate::admin::settings::store::Store;
    let dir = tempfile::tempdir().unwrap();
    let test_db = crate::platform::db::dbtest::open_test_db().await;
    let db = Store::new(test_db.db().clone());
    rows(
        &db,
        &[
            ("MOSS_PLAYBACK_LINK_TTL", "2h0m0s"),
            ("KOWNIP_JOBS_WORKERS", "3"),
            ("KOWNIP_METADATA_TMDB_API_KEY", "abc"),
            ("MOSS_GONE", "x"),
            ("KOWNIP_SERVER_LOG_LEVEL", "loud"),
        ],
    )
    .await;

    let file = store(&dir);
    let done = import_database_rows(&file, &db).await.unwrap();
    assert_eq!(
        done.moved,
        vec![
            "KOWNIP_JOBS_WORKERS".to_string(),
            "KOWNIP_PLAYBACK_LINK_TTL".to_string()
        ]
    );
    assert_eq!(done.dropped.len(), 2, "{:?}", done.dropped);

    let written = self::store(&dir).all();
    assert_eq!(written["KOWNIP_PLAYBACK_LINK_TTL"], "2h0m0s");
    assert_eq!(written["KOWNIP_JOBS_WORKERS"], "3");
    assert_eq!(written.len(), 2);

    let left = db.all().await.unwrap();
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left["KOWNIP_METADATA_TMDB_API_KEY"], "abc");

    // A second start finds the file and changes nothing.
    let again = self::store(&dir);
    assert!(again.existed());
    let done = import_database_rows(&again, &db).await.unwrap();
    assert_eq!(done, Imported::default());
    assert_eq!(self::store(&dir).all(), written);
}

#[tokio::test]
async fn rows_left_behind_are_ignored_when_the_file_exists() {
    use crate::admin::settings::store::Store;
    let dir = tempfile::tempdir().unwrap();
    let test_db = crate::platform::db::dbtest::open_test_db().await;
    let db = Store::new(test_db.db().clone());
    store(&dir)
        .apply(&one("KOWNIP_JOBS_WORKERS", "5"), &[])
        .unwrap();
    rows(&db, &[("KOWNIP_JOBS_WORKERS", "9")]).await;

    let file = store(&dir);
    import_database_rows(&file, &db).await.unwrap();
    assert_eq!(file.all()["KOWNIP_JOBS_WORKERS"], "5");
    assert_eq!(db.all().await.unwrap().len(), 1);
}

#[tokio::test]
async fn an_empty_table_writes_no_file() {
    use crate::admin::settings::store::Store;
    let dir = tempfile::tempdir().unwrap();
    let test_db = crate::platform::db::dbtest::open_test_db().await;
    let db = Store::new(test_db.db().clone());
    let file = store(&dir);
    import_database_rows(&file, &db).await.unwrap();
    assert!(!file.path().exists());
}
