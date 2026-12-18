//! An administrator's delete cancels the `available` requests for what it
//! deleted, in the delete's own transaction (backlog U19): a film, a show, a
//! whole season, part of a season, a library. Requests in other states stay
//! as they are, and the film can be requested again.

use std::sync::Arc;

use moss_catalog::libraries::{delete_catalog_files, FileToDelete};
use moss_catalog::testing as fixtures;
use moss_catalog::title_remove::{remove_title, RemoveOptions, TitleKind};
use moss_catalog::{
    Episode, Library, Movie, Series, Store, VideoFile, KIND_MOVIES, KIND_SHOWS, OWNER_EPISODE,
    OWNER_MOVIE,
};
use moss_platform::db::{self, dbtest};
use moss_platform::timestamp::Timestamp;

use super::requests::{state, Actor, NewRequest, RequestRecord, RequestStore, Requests};

/// The administrator who deletes, and the day the store's clock says.
const ADMIN: &str = "Alice";
const DAY: &str = "2026-12-17";

/// A show's episodes with their files, by `"s.e"`.
type Episodes = std::collections::BTreeMap<String, (Episode, VideoFile)>;

struct Env {
    db: dbtest::TestDb,
    catalog: Arc<Store>,
    requests: RequestStore,
    roots: Vec<tempfile::TempDir>,
}

/// A catalog that tells the request store what is deleted, as the app wires
/// it, with its clock on [`DAY`].
async fn env() -> Env {
    let db = dbtest::open_test_db().await;
    let at = Timestamp::parse_rfc3339(&format!("{DAY}T10:00:00Z"))
        .expect("time")
        .0;
    let mut catalog = Store::new(db.db().clone());
    catalog.set_clock(Some(Arc::new(move || at)));
    catalog.set_delete_hook(Some(Arc::new(RequestStore::new(db.db().clone()))));
    Env {
        requests: RequestStore::new(db.db().clone()),
        catalog: Arc::new(catalog),
        db,
        roots: Vec::new(),
    }
}

impl Env {
    async fn exec(&self, sql: &str, args: &[&str]) {
        let mut q = self.db.db().query(sql);
        for a in args {
            q = q.bind(*a);
        }
        q.execute(self.db.db()).await.unwrap();
    }

    /// A library over a fresh folder.
    async fn library(&mut self, name: &str, kind: &str) -> Library {
        let root = tempfile::tempdir().unwrap();
        let mut library = Library {
            name: name.to_string(),
            kind: kind.to_string(),
            root_path: root.path().to_str().unwrap().to_string(),
            ..Library::default()
        };
        self.catalog.create_library(&mut library).await.unwrap();
        self.roots.push(root);
        library
    }

    /// The film "The Movie" (guide row `tm-film`, marked wanted as a request
    /// marks it) in `library`.
    async fn film(&self, library: &Library) -> Movie {
        self.exec(
            "INSERT INTO titles_metadata (id, kind, provider, provider_id, title, year, fetched_at, \
             wanted) VALUES ('tm-film', 'movie', 'tmdb', '603', 'The Movie', 2021, 0, TRUE) \
             ON CONFLICT (id) DO NOTHING",
            &[],
        )
        .await;
        let movie = fixtures::movie(&self.catalog, library, "The Movie", 2021).await;
        self.exec(
            "UPDATE movies SET metadata_id = 'tm-film' WHERE id = ?",
            &[&movie.id],
        )
        .await;
        movie
    }

    /// The show "Show" (guide row `tm-show`) in `library` with the episodes
    /// `(season, number)`, each with a file on disk, by `"s.e"`.
    async fn show(&self, library: &Library, episodes: &[(i64, i64)]) -> (Series, Episodes) {
        self.exec(
            "INSERT INTO titles_metadata (id, kind, provider, provider_id, title, year, fetched_at, \
             wanted) VALUES ('tm-show', 'series', 'tvdb', '81189', 'Show', 2020, 0, TRUE)",
            &[],
        )
        .await;
        let series = fixtures::series(&self.catalog, library, "Show", 2020).await;
        self.exec(
            "UPDATE series SET metadata_id = 'tm-show' WHERE id = ?",
            &[&series.id],
        )
        .await;
        let mut seasons = std::collections::BTreeMap::new();
        let mut out = std::collections::BTreeMap::new();
        for &(s, e) in episodes {
            if let std::collections::btree_map::Entry::Vacant(slot) = seasons.entry(s) {
                slot.insert(fixtures::season(&self.catalog, &series, s).await);
            }
            let episode = fixtures::episode(&self.catalog, &seasons[&s], e, &format!("E{e}")).await;
            let rel = format!("Show/Season {s:02}/Show - S{s:02}E{e:02}.mkv");
            let file = self
                .on_disk(library, OWNER_EPISODE, &episode.id, &rel)
                .await;
            out.insert(format!("{s}.{e}"), (episode, file));
        }
        (series, out)
    }

    /// A file of `owner` at `rel`, written to disk and stored.
    async fn on_disk(
        &self,
        library: &Library,
        owner_kind: &str,
        owner_id: &str,
        rel: &str,
    ) -> VideoFile {
        let path = std::path::Path::new(&library.root_path).join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"video").unwrap();
        fixtures::file_of(&self.catalog, owner_kind, owner_id, library, rel, false).await
    }

    /// A file `name` of `movie` in its folder, written to disk and stored.
    async fn film_file(&self, library: &Library, movie: &Movie, name: &str) -> VideoFile {
        let rel = format!("The Movie (2021)/{name}");
        self.on_disk(library, OWNER_MOVIE, &movie.id, &rel).await
    }

    /// A stored request for `metadata_id` in `library` in `request_state`.
    async fn request(
        &self,
        metadata_id: &str,
        library: &Library,
        season: Option<u32>,
        episodes: &[u32],
        request_state: &str,
    ) -> RequestRecord {
        let r = RequestRecord {
            id: moss_catalog::new_id(),
            user_id: "u1".into(),
            metadata_id: metadata_id.into(),
            kind: if metadata_id == "tm-film" {
                "movie"
            } else {
                "episode"
            }
            .into(),
            library_id: library.id.clone(),
            profile_id: "hd".into(),
            season,
            episodes: episodes.to_vec(),
            state: request_state.into(),
            reason: None,
            grab_id: None,
            approved_by: None,
            searched_at: None,
            created_at: Timestamp(1),
            updated_at: Timestamp(1),
            options: Default::default(),
            job_id: None,
            retry_at: None,
            retry_count: 0,
        };
        self.requests.insert(&r).await.unwrap();
        r
    }

    /// The state and reason of request `r` now.
    async fn now(&self, r: &RequestRecord) -> (String, Option<String>) {
        let r = self.requests.get(&r.id).await.unwrap().unwrap();
        (r.state, r.reason)
    }

    /// Deletes `files` as the admin file delete does.
    async fn delete_files(&self, library: &Library, files: &[&VideoFile]) {
        self.delete_files_with(library, files, false).await;
    }

    /// As [`Self::delete_files`]; with `unmonitor`, what is left with no file
    /// stops being monitored.
    async fn delete_files_with(&self, library: &Library, files: &[&VideoFile], unmonitor: bool) {
        let work: Vec<FileToDelete> = files
            .iter()
            .map(|f| FileToDelete {
                id: f.id.clone(),
                root: library.root_path.clone(),
                rel: f.rel_path.clone(),
            })
            .collect();
        delete_catalog_files(&self.catalog, None, &work, ADMIN, unmonitor).await;
        for f in files {
            let gone = !std::path::Path::new(&library.root_path)
                .join(&f.rel_path)
                .exists();
            assert!(gone, "{} is deleted from disk", f.rel_path);
        }
    }

    /// Deletes title `id` with its files, as the admin title delete does.
    async fn delete_title(&self, kind: TitleKind, id: &str) {
        let options = RemoveOptions {
            delete_files: true,
            exclude: false,
        };
        remove_title(&self.catalog, kind, id, options, ADMIN)
            .await
            .unwrap();
    }
}

fn cancelled(reason: &str) -> (String, Option<String>) {
    (
        state::CANCELLED.to_string(),
        Some(format!("{reason} by {ADMIN} on {DAY}")),
    )
}

fn available() -> (String, Option<String>) {
    (state::AVAILABLE.to_string(), None)
}

#[tokio::test]
async fn deleting_a_film_cancels_its_available_request() {
    let mut env = env().await;
    let films = env.library("Films", KIND_MOVIES).await;
    let other = env.library("Other films", KIND_MOVIES).await;
    let movie = env.film(&films).await;
    env.film_file(&films, &movie, "The Movie.mkv").await;
    let request = env
        .request("tm-film", &films, None, &[], state::AVAILABLE)
        .await;
    // The same film asked for in another library is not touched.
    let elsewhere = env
        .request("tm-film", &other, None, &[], state::AVAILABLE)
        .await;

    env.delete_title(TitleKind::Movie, &movie.id).await;

    assert_eq!(
        env.now(&request).await,
        cancelled("the film was deleted from the library")
    );
    assert_eq!(env.now(&elsewhere).await, available());
}

#[tokio::test]
async fn deleting_a_films_last_file_cancels_its_available_request() {
    let mut env = env().await;
    let films = env.library("Films", KIND_MOVIES).await;
    let movie = env.film(&films).await;
    let a = env.film_file(&films, &movie, "The Movie.mkv").await;
    let b = env.film_file(&films, &movie, "The Movie 4K.mkv").await;
    let request = env
        .request("tm-film", &films, None, &[], state::AVAILABLE)
        .await;

    // One of two files: the film is still in the library.
    env.delete_files(&films, &[&a]).await;
    assert_eq!(env.now(&request).await, available());

    env.delete_files(&films, &[&b]).await;
    assert_eq!(
        env.now(&request).await,
        cancelled("the film's file was deleted")
    );
}

#[tokio::test]
async fn deleting_a_whole_season_or_the_show_cancels_the_requests_it_covers() {
    let mut env = env().await;
    let shows = env.library("Shows", KIND_SHOWS).await;
    let (series, eps) = env
        .show(&shows, &[(1, 1), (1, 2), (1, 3), (2, 1), (2, 2)])
        .await;
    let one = env
        .request("tm-show", &shows, Some(1), &[], state::AVAILABLE)
        .await;
    let two = env
        .request("tm-show", &shows, Some(2), &[], state::AVAILABLE)
        .await;

    env.delete_files(&shows, &[&eps["2.1"].1, &eps["2.2"].1])
        .await;
    assert_eq!(
        env.now(&two).await,
        cancelled("Season 2 was deleted from the library")
    );
    assert_eq!(env.now(&one).await, available());

    env.delete_title(TitleKind::Series, &series.id).await;
    assert_eq!(
        env.now(&one).await,
        cancelled("the show was deleted from the library")
    );
    // The season 2 request keeps the reason of the delete that cancelled it.
    assert_eq!(
        env.now(&two).await,
        cancelled("Season 2 was deleted from the library")
    );
}

#[tokio::test]
async fn deleting_part_of_a_season_names_the_deleted_episodes() {
    let mut env = env().await;
    let shows = env.library("Shows", KIND_SHOWS).await;
    let (_, eps) = env
        .show(&shows, &[(1, 1), (1, 2), (1, 3), (1, 4), (1, 5)])
        .await;
    let season = env
        .request("tm-show", &shows, Some(1), &[], state::AVAILABLE)
        .await;
    let first_two = env
        .request("tm-show", &shows, Some(1), &[1, 2], state::AVAILABLE)
        .await;

    env.delete_files(&shows, &[&eps["1.3"].1, &eps["1.4"].1, &eps["1.5"].1])
        .await;
    assert_eq!(
        env.now(&season).await,
        cancelled("E3\u{2013}E5 were deleted from the library")
    );
    // It asks for none of the deleted episodes.
    assert_eq!(env.now(&first_two).await, available());

    env.delete_files(&shows, &[&eps["1.1"].1]).await;
    assert_eq!(
        env.now(&first_two).await,
        cancelled("E1 was deleted from the library")
    );
}

#[tokio::test]
async fn a_delete_leaves_requests_in_other_states_as_they_are() {
    let mut env = env().await;
    let films = env.library("Films", KIND_MOVIES).await;
    let shows = env.library("Shows", KIND_SHOWS).await;
    let movie = env.film(&films).await;
    env.film_file(&films, &movie, "The Movie.mkv").await;
    let (series, _) = env.show(&shows, &[(1, 1), (2, 1), (3, 1)]).await;
    let open = [
        env.request("tm-film", &films, None, &[], state::WANTED)
            .await,
        env.request("tm-show", &shows, Some(1), &[], state::GRABBED)
            .await,
        env.request("tm-show", &shows, Some(2), &[], state::PENDING)
            .await,
        env.request("tm-show", &shows, Some(3), &[], state::WANTED)
            .await,
    ];

    env.delete_title(TitleKind::Movie, &movie.id).await;
    env.delete_title(TitleKind::Series, &series.id).await;

    for r in &open {
        assert_eq!(env.now(r).await, (r.state.clone(), None), "{}", r.state);
    }
}

#[tokio::test]
async fn deleting_a_library_cancels_its_available_requests() {
    let mut env = env().await;
    let films = env.library("Films", KIND_MOVIES).await;
    let movie = env.film(&films).await;
    env.film_file(&films, &movie, "The Movie.mkv").await;
    let request = env
        .request("tm-film", &films, None, &[], state::AVAILABLE)
        .await;

    env.catalog.delete_library(&films.id, ADMIN).await.unwrap();

    assert_eq!(
        env.now(&request).await,
        cancelled("the library Films was deleted")
    );
}

#[tokio::test]
async fn a_deleted_film_can_be_requested_again() {
    let mut env = env().await;
    let films = env.library("Films", KIND_MOVIES).await;
    super::quality::Store::new(env.db.db().clone())
        .create_profile(
            "hd",
            &serde_json::from_value(serde_json::json!({
                "name": "HD",
                "items": [{"qualities": ["webdl-1080p"], "allowed": true}],
                "cutoff": 0,
                "upgrade_allowed": false,
                "formats": {"min": 0, "cutoff": 0, "min_upgrade": 1},
            }))
            .unwrap(),
            Timestamp::now(),
        )
        .await
        .unwrap();
    let movie = env.film(&films).await;
    env.film_file(&films, &movie, "The Movie.mkv").await;
    let old = env
        .request("tm-film", &films, None, &[], state::AVAILABLE)
        .await;
    env.delete_title(TitleKind::Movie, &movie.id).await;
    assert_eq!(env.now(&old).await.0, state::CANCELLED);

    let requests = Requests::from_db(
        env.db.db().clone(),
        Arc::clone(&env.catalog),
        moss_platform::background::Background::new(),
        crate::poll::PollWaker::default(),
    );
    let admin = Actor {
        id: "u1".into(),
        is_admin: true,
    };
    let made = requests
        .store_request(
            &admin,
            NewRequest {
                metadata_id: "tm-film".into(),
                library_id: films.id.clone(),
                profile_id: Some("hd".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(made.records.len(), 1);
    assert_ne!(made.records[0].id, old.id);
    assert_eq!(made.records[0].state, state::WANTED);
}

/// A hook that fails, so the delete it is told in must not happen.
struct Failing;

#[async_trait::async_trait]
impl moss_catalog::DeleteHook for Failing {
    async fn deleted(
        &self,
        _tx: &mut db::Tx,
        _deletion: &moss_catalog::Deletion,
    ) -> Result<(), db::Error> {
        Err(db::Error::Message("the hook failed".into()))
    }
}

#[tokio::test]
async fn a_failed_request_update_keeps_what_was_to_be_deleted() {
    let db = dbtest::open_test_db().await;
    let mut catalog = Store::new(db.db().clone());
    catalog.set_delete_hook(Some(Arc::new(Failing)));
    let env = Env {
        requests: RequestStore::new(db.db().clone()),
        catalog: Arc::new(catalog),
        db,
        roots: Vec::new(),
    };
    let films = fixtures::library(&env.catalog).await;
    let movie = env.film(&films).await;
    let file = fixtures::file(&env.catalog, &films, &movie, "The Movie.mkv").await;

    assert!(env
        .catalog
        .delete_movie(&movie.id, &[], ADMIN)
        .await
        .is_err());
    assert!(env.catalog.get_movie(&movie.id).await.is_ok());
    assert!(env
        .catalog
        .mark_files_deleted(std::slice::from_ref(&file.id), ADMIN, false)
        .await
        .is_err());
    assert!(!env
        .catalog
        .get_video_file(&file.id)
        .await
        .unwrap()
        .removed());
}
