//! [`CatalogDeps`] against a real test catalog.

use super::*;
use moss_accounts::users;
use moss_catalog::{Library, Movie, Store, KIND_MOVIES};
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
