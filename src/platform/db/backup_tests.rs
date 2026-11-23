use super::*;
use crate::platform::config::Config;
use crate::platform::db::open;

async fn file_db(dir: &Path) -> Db {
    open(&Config {
        db_driver: "sqlite".to_string(),
        db_dsn: dir.join("moss.db").to_string_lossy().into_owned(),
        ..Config::default()
    })
    .await
    .expect("open sqlite")
}

#[tokio::test]
async fn snapshot_holds_committed_rows() {
    let data = tempfile::tempdir().unwrap();
    let db = file_db(data.path()).await;
    db.migrate().await.unwrap();
    db.execute("CREATE TABLE marker (v TEXT)").await.unwrap();
    db.execute("INSERT INTO marker (v) VALUES ('kept')")
        .await
        .unwrap();

    let backups = dir(&data.path().to_string_lossy());
    let path = snapshot(&db, &backups, LABEL_DAILY, Timestamp(1_700_000_000_123))
        .await
        .unwrap();
    db.close().await;

    assert_eq!(
        path.file_name().unwrap().to_string_lossy(),
        "moss-20231114T221320.123Z-daily.db"
    );
    assert!(
        !backups
            .join("moss-20231114T221320.123Z-daily.db.partial")
            .exists(),
        "the partial file is renamed"
    );
    let copy = open(&Config {
        db_driver: "sqlite".to_string(),
        db_dsn: path.to_string_lossy().into_owned(),
        ..Config::default()
    })
    .await
    .unwrap();
    let row = copy.fetch_one("SELECT v FROM marker").await.unwrap();
    assert_eq!(row.get_index::<String>(0).unwrap(), "kept");
    // The snapshot is a complete database: migrate has nothing to add.
    assert!(crate::platform::db::plan(&copy)
        .await
        .unwrap()
        .pending
        .is_empty());
    copy.close().await;
}

#[tokio::test]
async fn snapshot_replaces_a_stale_partial() {
    let data = tempfile::tempdir().unwrap();
    let db = file_db(data.path()).await;
    db.migrate().await.unwrap();
    let backups = data.path().join(DIR);
    std::fs::create_dir_all(&backups).unwrap();
    let now = Timestamp(1_700_000_000_000);
    let stale = backups.join(format!("{}{PARTIAL}", file_name(now, LABEL_DAILY)));
    std::fs::write(&stale, b"half").unwrap();

    let path = snapshot(&db, &backups, LABEL_DAILY, now).await.unwrap();
    db.close().await;
    assert!(path.exists());
    assert!(!stale.exists());
}

#[test]
fn prune_keeps_the_newest_of_each_label() {
    let backups = tempfile::tempdir().unwrap();
    let names = [
        "moss-20260101T000000.000Z-daily.db",
        "moss-20260102T000000.000Z-daily.db",
        "moss-20260103T000000.000Z-daily.db",
        "moss-20250101T000000.000Z-pre-migrate.db",
        "moss-20260104T000000.000Z-daily.db.partial",
        "notes.txt",
    ];
    for name in names {
        std::fs::write(backups.path().join(name), b"x").unwrap();
    }

    let mut deleted: Vec<String> = prune(backups.path(), 2)
        .unwrap()
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    deleted.sort();
    assert_eq!(
        deleted,
        [
            "moss-20260101T000000.000Z-daily.db",
            "moss-20260104T000000.000Z-daily.db.partial",
        ]
    );
    let mut left: Vec<String> = std::fs::read_dir(backups.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(
        left,
        [
            "moss-20250101T000000.000Z-pre-migrate.db",
            "moss-20260102T000000.000Z-daily.db",
            "moss-20260103T000000.000Z-daily.db",
            "notes.txt",
        ]
    );
}

#[test]
fn prune_of_a_missing_folder_is_empty() {
    let parent = tempfile::tempdir().unwrap();
    assert!(prune(&parent.path().join("none"), KEEP).unwrap().is_empty());
}

#[test]
fn parse_name_reads_hyphenated_labels() {
    assert_eq!(
        parse_name("moss-20260101T000000.000Z-pre-migrate.db"),
        Some(("20260101T000000.000Z", "pre-migrate"))
    );
    assert_eq!(parse_name("moss.db"), None);
    assert_eq!(parse_name("moss--daily.db"), None);
}
