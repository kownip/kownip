//! The `frame_posters` job on a real scheduler, with ffmpeg reading short
//! test clips. Skipped when ffmpeg is not installed.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration as StdDuration, Instant};

use super::tasks::{self, Config, KIND_MAKE};
use crate::segments::detect::extract::Decode;
use moss_catalog::testing::{file_of, insert_image, movie};
use moss_catalog::{Image, Library, Store, IMAGE_BACKDROP, IMAGE_POSTER, KIND_MOVIES, OWNER_MOVIE};
use moss_jobs::tasks::{self as sched, JobState, Priority, Scheduler};
use moss_platform::db::dbtest::{self, TestDb};
use moss_platform::timestamp::{Duration, MILLISECOND};

fn have_ffmpeg() -> bool {
    std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// A 30 s test pattern with a keyframe every second.
fn clip(path: &Path) {
    let made = std::process::Command::new("ffmpeg")
        .args(["-nostdin", "-loglevel", "error", "-f", "lavfi", "-i"])
        .arg("testsrc2=size=320x180:rate=10:duration=30")
        .args(["-c:v", "mpeg4", "-g", "10", "-q:v", "4"])
        .arg(path)
        .status()
        .expect("ffmpeg");
    assert!(made.success());
}

struct Env {
    store: Arc<Store>,
    db: TestDb,
    sched: Arc<Scheduler>,
    tasks: Arc<tasks::Tasks>,
    lib: Library,
    root: tempfile::TempDir,
    data: tempfile::TempDir,
    cancel: tokio_util::sync::CancellationToken,
}

impl Drop for Env {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

async fn env() -> Env {
    let db = dbtest::open_test_db().await;
    let store = Arc::new(Store::new(db.db().clone()));
    let root = tempfile::tempdir().expect("root");
    let data = tempfile::tempdir().expect("data");
    let mut lib = Library {
        name: "Films".into(),
        kind: KIND_MOVIES.into(),
        root_path: root.path().to_string_lossy().into_owned(),
        ..Library::default()
    };
    store.create_library(&mut lib).await.expect("library");
    let sched = Arc::new(Scheduler::new(
        Arc::new(sched::Store::new(db.db().clone())),
        sched::Options {
            flush_interval: Duration(10 * MILLISECOND.0),
            procs: 4,
            ..sched::Options::default()
        },
    ));
    let tasks = tasks::register(
        &sched,
        Arc::clone(&store),
        Config {
            ffmpeg: "ffmpeg".into(),
            decode: Decode::default(),
            data_dir: data.path().to_path_buf(),
        },
    )
    .expect("register");
    let cancel = tokio_util::sync::CancellationToken::new();
    let running = Arc::clone(&sched);
    let token = cancel.clone();
    tokio::spawn(async move {
        let _ = running.run(token).await;
    });
    Env {
        store,
        db,
        sched,
        tasks,
        lib,
        root,
        data,
        cancel,
    }
}

impl Env {
    /// A movie whose file is `make(path)`, with a 30 s duration.
    async fn movie(&self, title: &str, make: impl Fn(&Path)) -> String {
        let m = movie(&self.store, &self.lib, title, 2001).await;
        let rel = format!("{title}.mkv");
        make(&self.root.path().join(&rel));
        let f = file_of(&self.store, OWNER_MOVIE, &m.id, &self.lib, &rel, true).await;
        self.db
            .query("UPDATE video_files SET duration_ms = 30000 WHERE id = ?")
            .bind(f.id)
            .execute(self.db.db())
            .await
            .expect("duration");
        m.id
    }

    async fn plan(&self) -> sched::Job {
        let (job, _) = self
            .tasks
            .start_library(&self.lib.id, Priority::Requested)
            .await
            .expect("start");
        let deadline = Instant::now() + StdDuration::from_secs(60);
        loop {
            let job = self.sched.store().get_job(&job.id).await.expect("job");
            if !job.state.active() {
                return job;
            }
            assert!(Instant::now() < deadline, "job is {:?}", job.state);
            tokio::time::sleep(StdDuration::from_millis(20)).await;
        }
    }

    async fn art(&self, id: &str) -> Vec<Image> {
        self.store.list_art(OWNER_MOVIE, id).await.expect("art")
    }

    fn file(&self, rel: &str) -> PathBuf {
        self.data.path().join(rel)
    }
}

fn is_jpeg(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|b| b.starts_with(&[0xFF, 0xD8, 0xFF]))
}

#[tokio::test]
async fn a_movie_without_art_gets_a_frame_poster_and_backdrop() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg not found; skipped");
        return;
    }
    let env = env().await;
    let bare = env.movie("Bare", clip).await;
    let art = env.movie("Art", clip).await;
    insert_image(
        &env.db,
        OWNER_MOVIE,
        &art,
        IMAGE_POSTER,
        "images/art/poster.jpg",
    )
    .await;

    let job = env.plan().await;
    assert_eq!(job.state, JobState::Completed, "{job:?}");
    let images = env.art(&bare).await;
    let kinds: Vec<(&str, bool)> = images
        .iter()
        .map(|i| (i.kind.as_str(), i.is_frame()))
        .collect();
    assert_eq!(kinds, [(IMAGE_BACKDROP, true), (IMAGE_POSTER, true)]);
    for image in &images {
        assert!(
            image
                .file_path
                .starts_with(&format!("images/{bare}/frame-")),
            "{}",
            image.file_path
        );
        assert!(is_jpeg(&env.file(&image.file_path)), "{}", image.file_path);
        assert!(image.size_bytes.is_some_and(|n| n > 0));
    }
    // The movie with a poster is left alone.
    assert_eq!(env.art(&art).await.len(), 1);

    // A second plan finds nothing to do.
    let job = env.plan().await;
    assert_eq!(job.state, JobState::Completed);
    assert_eq!(env.art(&bare).await, images);
}

#[tokio::test]
async fn provider_art_replaces_the_frame_and_its_file_goes() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg not found; skipped");
        return;
    }
    let env = env().await;
    let id = env.movie("Film", clip).await;
    env.plan().await;
    let frames = env.art(&id).await;
    let poster = frames
        .iter()
        .find(|i| i.kind == IMAGE_POSTER)
        .expect("poster")
        .clone();

    // The lookup found art after all.
    let provider = Image {
        owner_kind: OWNER_MOVIE.into(),
        owner_id: id.clone(),
        kind: IMAGE_POSTER.into(),
        file_path: "images/film/poster.jpg".into(),
        source_url: "https://example.test/poster.jpg".into(),
        ..Image::default()
    };
    env.store
        .replace_images(OWNER_MOVIE, &id, IMAGE_POSTER, &[provider])
        .await
        .expect("provider");
    env.plan().await;
    let after = env.art(&id).await;
    let kinds: Vec<(&str, bool)> = after
        .iter()
        .map(|i| (i.kind.as_str(), i.is_frame()))
        .collect();
    assert_eq!(kinds, [(IMAGE_BACKDROP, true), (IMAGE_POSTER, false)]);
    assert!(
        !env.file(&poster.file_path).exists(),
        "the frame file stays"
    );
}

#[tokio::test]
async fn a_file_ffmpeg_cannot_read_fails_once_and_is_not_planned_again() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg not found; skipped");
        return;
    }
    let env = env().await;
    let id = env
        .movie("Broken", |p| {
            std::fs::write(p, b"not a video").expect("write")
        })
        .await;
    let job = env.plan().await;
    assert_eq!(job.state, JobState::Completed, "{job:?}");
    let failed = env
        .sched
        .store()
        .failed_tasks(KIND_MAKE, 0)
        .await
        .expect("failed");
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].key, format!("movie:{id}"));
    assert!(env.art(&id).await.is_empty());

    // The next plan leaves it alone: no new task.
    env.plan().await;
    let failed = env
        .sched
        .store()
        .failed_tasks(KIND_MAKE, 0)
        .await
        .expect("failed");
    assert_eq!(failed.len(), 1);
}
