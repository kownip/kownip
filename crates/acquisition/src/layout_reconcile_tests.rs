//! The post list reconcile: what it keeps, removes and takes over.

use std::time::Duration;

use super::*;
use moss_download::engine_usenet::StoredLayout;
use moss_download::usenet_testkit::{plain_layout, post};
use moss_platform::db::dbtest;

const ARTICLE: usize = 16 << 10;

struct Env {
    db: dbtest::TestDb,
    usenet: UsenetRuntimes,
    layout: StoredLayout,
    library: String,
    _folder: tempfile::TempDir,
}

async fn env() -> Env {
    let folder = tempfile::tempdir().unwrap();
    let usenet = UsenetRuntimes::new(folder.path().to_path_buf());
    let data: Vec<u8> = (0..(4 * ARTICLE) as u32).map(|i| (i % 251) as u8).collect();
    let articles = post("rc", "a.mkv", &data, ARTICLE);
    let layout = StoredLayout::from_json(&plain_layout(&articles, data.len(), ARTICLE)).unwrap();
    let db = dbtest::open_test_db().await;
    db.db()
        .query(
            "INSERT INTO libraries (id, name, kind, root_path, created_at) \
             VALUES ('lib', 'Films', 'movies', '/media/films', 0)",
        )
        .execute(db.db())
        .await
        .unwrap();
    Env {
        db,
        usenet,
        layout,
        library: "lib".into(),
        _folder: folder,
    }
}

impl Env {
    /// Keeps the layout as the blob of `file_id` for database `database`.
    fn blob(&self, database: &str, file_id: &str, rel: &str) {
        let header = LayoutHeader {
            database: database.into(),
            file_id: file_id.into(),
            library_id: "gone".into(),
            library_root: "/media/films".into(),
            rel_path: rel.into(),
            name: "a.mkv".into(),
            size: self.layout.size(),
            job: Some("job".into()),
            layout_key: self.layout.key().into(),
            target: None,
        };
        self.usenet.store_layout(&header, &self.layout).unwrap();
    }

    fn has(&self, file_id: &str) -> bool {
        self.usenet.layout_store().path(file_id).unwrap().exists()
    }

    async fn ours(&self) -> String {
        crate::database_id::get(self.db.db()).await.unwrap()
    }

    /// A catalog file `file_id` at `rel` with a `stream_sources` row of the layout.
    async fn file(&self, file_id: &str, rel: &str) {
        let db = self.db.db();
        db.query(
            "INSERT INTO movies (id, library_id, title, sort_title, added_at, updated_at) \
             VALUES (?, 'lib', 'Film', 'film', 0, 0)",
        )
        .bind(format!("m-{file_id}"))
        .execute(db)
        .await
        .unwrap();
        db.query(
            "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, \
             mtime_ms, version, added_at) VALUES (?, 'movie', ?, 'lib', ?, 1, 0, 'v1', 0)",
        )
        .bind(file_id)
        .bind(format!("m-{file_id}"))
        .bind(rel)
        .execute(db)
        .await
        .unwrap();
        crate::testing::usenet_stream(db, &self.usenet, file_id, &self.layout, "a.mkv", None, None)
            .await;
    }
}

#[tokio::test]
async fn a_blob_no_file_uses_goes_after_the_grace_and_used_ones_stay() {
    let e = env().await;
    let ours = e.ours().await;
    e.file("file-used", "Used/a.mkv").await;
    e.blob(&ours, "file-orphan", "Orphan/a.mkv");
    e.blob(&ours, "file-pending", "Pending/a.mkv");
    moss_catalog::file_quality::put_stream_mark(
        e.db.db(),
        &e.library,
        "Pending/a.mkv",
        "Film",
        None,
        None,
        moss_catalog::file_quality::StreamMark {
            stream: "{}",
            file_id: "file-pending",
        },
    )
    .await
    .unwrap();

    // Young: nothing goes yet (an import writes the blob before its mark).
    let report = run_with(e.db.db(), &e.usenet, Duration::from_secs(3600))
        .await
        .unwrap();
    assert_eq!((report.kept, report.removed), (3, 0), "{report:?}");
    assert!(e.has("file-orphan"));

    let report = run_with(e.db.db(), &e.usenet, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!((report.kept, report.removed), (2, 1), "{report:?}");
    assert!(!e.has("file-orphan"));
    assert!(e.has("file-used"));
    assert!(e.has("file-pending"));
}

#[tokio::test]
async fn a_blob_of_another_database_is_taken_over_and_its_file_marked() {
    let e = env().await;
    e.blob("old-db", "file-back", "Back/a.mkv");
    // Its path is taken: taken over, not marked.
    e.file("file-other", "Taken/a.mkv").await;
    e.blob("", "file-taken", "Taken/a.mkv");

    let report = run_with(e.db.db(), &e.usenet, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(report.adopted, 2, "{report:?}");
    assert_eq!(report.libraries.iter().collect::<Vec<_>>(), ["lib"]);
    let ours = e.ours().await;
    let header = e.usenet.layout_store().read_header("file-back").unwrap();
    assert_eq!(header.database, ours);
    assert_eq!(header.library_id, "lib");
    let marks = moss_catalog::Store::new(e.db.db().clone())
        .stream_marks("lib")
        .await
        .unwrap();
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0].rel_path, "Back/a.mkv");
    assert_eq!(marks[0].file_id, "file-back");
    let stream: OnDemand = serde_json::from_str(&marks[0].stream).unwrap();
    assert_eq!(
        stream,
        OnDemand::Usenet {
            file_id: "file-back".into(),
            layout_key: e.layout.key().into(),
            size: e.layout.size(),
            name: "a.mkv".into(),
            job: Some("job".into()),
            client: None,
        }
    );

    // The next pass keeps the marked one and removes the one no file took.
    let report = run_with(e.db.db(), &e.usenet, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!((report.adopted, report.removed), (0, 1), "{report:?}");
    assert!(e.has("file-back"));
    assert!(!e.has("file-taken"));
}

#[tokio::test]
async fn a_blob_whose_library_is_not_here_waits() {
    let e = env().await;
    let header = LayoutHeader {
        database: "old-db".into(),
        file_id: "file-away".into(),
        library_id: "gone".into(),
        library_root: "/media/elsewhere".into(),
        rel_path: "Away/a.mkv".into(),
        name: "a.mkv".into(),
        size: e.layout.size(),
        job: None,
        layout_key: e.layout.key().into(),
        target: None,
    };
    e.usenet.store_layout(&header, &e.layout).unwrap();
    for _ in 0..2 {
        let report = run_with(e.db.db(), &e.usenet, Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(
            (report.waiting, report.adopted, report.removed),
            (1, 0, 0),
            "{report:?}"
        );
    }
    assert!(e.has("file-away"));
    assert_eq!(
        e.usenet
            .layout_store()
            .read_header("file-away")
            .unwrap()
            .database,
        "old-db"
    );

    // The library is added again (a new id, the same folder): taken over.
    e.db.db()
        .query(
            "INSERT INTO libraries (id, name, kind, root_path, created_at) \
             VALUES ('lib2', 'Back', 'movies', '/media/elsewhere', 0)",
        )
        .execute(e.db.db())
        .await
        .unwrap();
    let report = run_with(e.db.db(), &e.usenet, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(report.adopted, 1, "{report:?}");
    assert_eq!(report.libraries.iter().collect::<Vec<_>>(), ["lib2"]);
}
