//! [`CatalogDeps`] against a real test catalog.

use super::*;
use moss_accounts::users;
use moss_catalog::{
    Episode, Library, LibraryPatch, Movie, Season, Series, Store, KIND_MOVIES, KIND_SHOWS,
    OWNER_EPISODE, OWNER_MOVIE,
};
use moss_platform::db::dbtest;
use moss_platform::timestamp::Timestamp;

/// Probes every file to a 5 s duration.
struct FakeProber(Arc<Store>);

#[async_trait]
impl Prober for FakeProber {
    async fn probe_now(&self, file_id: &str) -> moss_catalog::Result<VideoFile> {
        let mut file = self.0.get_video_file(file_id).await?;
        file.duration_ms = 5_000;
        file.media_info = "{}".to_string();
        file.probed_at = Timestamp(2_000);
        Ok(file)
    }
    async fn probe_in_background(&self, _: &str, _: moss_platform::timestamp::Duration) {}
}

struct Fx {
    deps: CatalogDeps,
    store: Arc<Store>,
    access: Arc<access::Service>,
    users: Arc<users::Service>,
    _db: dbtest::TestDb,
}

async fn fixture() -> Fx {
    let db = dbtest::open_test_db().await;
    let store = Arc::new(Store::new(db.db().clone()));
    let users = Arc::new(users::Service::new(users::Store::new(db.db().clone())));
    let access = Arc::new(access::Service::new(
        access::Store::new(db.db().clone()),
        Arc::clone(&users),
    ));
    let deps = CatalogDeps::new(
        Arc::clone(&store),
        Arc::clone(&access),
        Arc::new(FakeProber(Arc::clone(&store))),
    );
    Fx {
        deps,
        store,
        access,
        users,
        _db: db,
    }
}

async fn library(store: &Store, name: &str, kind: &str) -> Library {
    let mut library = Library {
        name: name.to_string(),
        kind: kind.to_string(),
        root_path: format!("/media/{name}"),
        ..Library::default()
    };
    store.create_library(&mut library).await.expect("library");
    library
}

async fn file(
    store: &Store,
    library: &Library,
    owner_kind: &str,
    owner_id: &str,
    rel: &str,
    duration_ms: i64,
) -> VideoFile {
    let mut file = VideoFile {
        owner_kind: owner_kind.to_string(),
        owner_id: owner_id.to_string(),
        library_id: library.id.clone(),
        rel_path: rel.to_string(),
        size: 100,
        mtime: Timestamp(1_000),
        version: "v1".to_string(),
        duration_ms,
        media_info: if duration_ms > 0 { "{}" } else { "" }.to_string(),
        probed_at: if duration_ms > 0 {
            Timestamp(2_000)
        } else {
            Timestamp(0)
        },
        ..VideoFile::default()
    };
    store
        .save_video_file(&mut file, &mut [])
        .await
        .expect("file");
    file
}

async fn movie(store: &Store, library: &Library, title: &str) -> Movie {
    let mut movie = Movie {
        library_id: library.id.clone(),
        title: title.to_string(),
        sort_title: title.to_string(),
        ..Movie::default()
    };
    store.create_movie(&mut movie).await.expect("movie");
    movie
}

#[tokio::test]
async fn own_access_follows_grants() {
    let fx = fixture().await;
    let lib = library(&fx.store, "Films", KIND_MOVIES).await;
    let film = movie(&fx.store, &lib, "Heat").await;
    let granted = fx
        .users
        .create("gina", "", "correct horse", false)
        .await
        .expect("u");
    let plain = fx
        .users
        .create("paul", "", "correct horse", false)
        .await
        .expect("u");
    let admin = fx
        .users
        .create("root", "", "correct horse", true)
        .await
        .expect("u");
    fx.access
        .set_library_access(&lib.id, &[], std::slice::from_ref(&granted.id))
        .await
        .expect("grant");
    assert!(fx.deps.own_access(&granted.id, &film.id).await);
    assert!(!fx.deps.own_access(&plain.id, &film.id).await);
    assert!(fx.deps.own_access(&admin.id, &film.id).await);
    assert!(!fx.deps.own_access(&granted.id, "missing").await);
}

#[tokio::test]
async fn item_file_picks_the_file_and_duration() {
    let fx = fixture().await;
    let lib = library(&fx.store, "Films", KIND_MOVIES).await;
    let film = movie(&fx.store, &lib, "Heat").await;
    let a = file(&fx.store, &lib, OWNER_MOVIE, &film.id, "a.mkv", 90_000).await;
    let b = file(&fx.store, &lib, OWNER_MOVIE, &film.id, "b.mkv", 60_000).await;
    let got = fx.deps.item_file(&film.id, None).await.expect("file");
    assert_eq!(got.file_id, a.id);
    assert_eq!(got.duration_ms, 90_000);
    let got = fx
        .deps
        .item_file(&film.id, Some(&b.id))
        .await
        .expect("file");
    assert_eq!(got.file_id, b.id);
    assert_eq!(got.duration_ms, 60_000);
    assert!(fx.deps.item_file(&film.id, Some("nope")).await.is_none());
    assert!(fx.deps.item_file("missing", None).await.is_none());
}

#[tokio::test]
async fn item_file_probes_an_unprobed_file() {
    let fx = fixture().await;
    let lib = library(&fx.store, "Films", KIND_MOVIES).await;
    let film = movie(&fx.store, &lib, "Heat").await;
    let f = file(&fx.store, &lib, OWNER_MOVIE, &film.id, "a.mkv", 0).await;
    let got = fx.deps.item_file(&film.id, None).await.expect("file");
    assert_eq!(got.file_id, f.id);
    assert_eq!(got.duration_ms, 5_000);
}

#[tokio::test]
async fn next_item_is_the_next_episode() {
    let fx = fixture().await;
    let lib = library(&fx.store, "Shows", KIND_SHOWS).await;
    let mut series = Series {
        library_id: lib.id.clone(),
        title: "Show".to_string(),
        sort_title: "Show".to_string(),
        ..Series::default()
    };
    fx.store.create_series(&mut series).await.expect("series");
    let mut season = Season {
        series_id: series.id.clone(),
        number: 1,
        ..Season::default()
    };
    fx.store.create_season(&mut season).await.expect("season");
    let mut eps = Vec::new();
    for n in 1..=2 {
        let mut ep = Episode {
            season_id: season.id.clone(),
            series_id: series.id.clone(),
            number: n,
            title: format!("E{n}"),
            ..Episode::default()
        };
        fx.store.save_episode(&mut ep).await.expect("episode");
        eps.push(ep);
    }
    let f2 = file(&fx.store, &lib, OWNER_EPISODE, &eps[1].id, "e2.mkv", 42_000).await;
    file(&fx.store, &lib, OWNER_EPISODE, &eps[0].id, "e1.mkv", 41_000).await;
    let next = fx.deps.next_item(&eps[0].id).await.expect("next");
    assert_eq!(next.item_id, eps[1].id);
    assert_eq!(next.file_id, f2.id);
    assert_eq!(next.duration_ms, 42_000);
    assert!(fx.deps.next_item(&eps[1].id).await.is_none());
    let film_lib = library(&fx.store, "Films", KIND_MOVIES).await;
    let film = movie(&fx.store, &film_lib, "Heat").await;
    assert!(fx.deps.next_item(&film.id).await.is_none());
}

#[tokio::test]
async fn shareable_follows_the_column() {
    let fx = fixture().await;
    let lib = library(&fx.store, "Films", KIND_MOVIES).await;
    let film = movie(&fx.store, &lib, "Heat").await;
    assert!(fx.deps.shareable(&film.id).await);
    fx.store
        .update_library(
            &lib.id,
            &LibraryPatch {
                lounge_sharing: Some(false),
                ..LibraryPatch::default()
            },
        )
        .await
        .expect("patch");
    assert!(!fx.deps.shareable(&film.id).await);
    assert!(!fx.deps.shareable("missing").await);
}
