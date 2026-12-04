//! Detection wiring: the feature cache, the governor, planning, the season
//! comparison and the `segments` job on a real scheduler.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration as StdDuration, Instant};

use super::cache::FeatureCache;
use super::detect::tests::synthetic_season;
use super::detect::{self, extract, FileFeatures};
use super::governor::{Governor, QuietHours};
use super::scope::{LibraryMode, LibraryScope, Scope};
use super::store::{self, FileInfo, SeasonFile};
use super::tasks::{self, by_season, compare, decode_for, plan, season_input, Rules};
use super::{content_key, Kind, Source};
use crate::platform::db::dbtest::open_test_db;
use crate::platform::tasks::{self as sched, Governor as _, JobState, Priority, Scheduler};
use crate::schedule::ServerZone;
use crate::timestamp::{Duration, Timestamp, MILLISECOND};

const DUR: i64 = 1_320_000;

fn season_file(id: &str, season: &str, episode: i64, size: i64) -> SeasonFile {
    SeasonFile {
        file: FileInfo {
            file_id: id.to_string(),
            path: format!("/media/{id}.mkv"),
            size,
            duration_ms: Some(DUR),
        },
        library_id: "lib".to_string(),
        series_id: "ser".to_string(),
        added_at: 0,
        season_id: season.to_string(),
        episode_id: format!("{season}-e{episode}"),
        episode,
    }
}

// ---- features and cache ----

#[test]
fn file_features_round_trip_and_reject_another_version() {
    let f = synthetic_season(1, &[(30_000, 1_250_000)]).remove(0);
    let b = f.to_bytes();
    assert_eq!(FileFeatures::from_bytes(&b), Some(f));
    let mut other = b.clone();
    other[4] ^= 0xff;
    assert_eq!(FileFeatures::from_bytes(&other), None, "another version");
    assert_eq!(FileFeatures::from_bytes(&b[..b.len() - 1]), None);
    assert_eq!(FileFeatures::from_bytes(b"MSFF"), None);
}

#[test]
fn cache_stores_by_content_key_and_remembers_failures() {
    let dir = tempfile::tempdir().expect("dir");
    let cache = FeatureCache::new(dir.path().join("features"));
    let key = content_key(1000, DUR);
    assert!(!cache.has(&key));
    assert_eq!(cache.load(&key), None);
    let f = synthetic_season(2, &[(5_000, 1_260_000)]).remove(0);
    cache.save(&key, &f).expect("save");
    assert!(cache.has(&key));
    assert_eq!(cache.load(&key), Some(f));
    assert!(!cache.has(&content_key(1001, DUR)));
    let name = cache.path(&key);
    let name = name.file_name().unwrap().to_string_lossy();
    assert_eq!(
        name,
        format!("1000-{DUR}.v{}.bin", detect::FEATURES_VERSION)
    );

    let bad = content_key(5, 6);
    assert!(!cache.failed_recently(&bad));
    cache.mark_failed(&bad, "ffmpeg: broken").expect("mark");
    assert!(cache.failed_recently(&bad));
    assert!(!cache.has(&bad));
}

/// A second pass over a file whose features are stored does not read it:
/// the ffmpeg path is bogus and no error comes back.
#[tokio::test]
async fn ensure_features_reads_a_file_once() {
    let ffmpeg = std::path::Path::new("ffmpeg");
    let ok = std::process::Command::new(ffmpeg)
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        eprintln!("ffmpeg not found; skipped");
        return;
    }
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("t.mkv");
    let made = std::process::Command::new(ffmpeg)
        .args(["-nostdin", "-loglevel", "error", "-f", "lavfi", "-i"])
        .arg("sine=frequency=440:duration=40")
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x90:rate=10:duration=40",
        ])
        .args(["-shortest", "-c:v", "mpeg4", "-c:a", "pcm_s16le"])
        .arg(&path)
        .status()
        .expect("ffmpeg");
    assert!(made.success());
    let mut cfg = tasks::Config {
        ffmpeg: ffmpeg.into(),
        decode: extract::Decode::default(),
        cache: FeatureCache::new(dir.path().join("features")),
        params: detect::Params::default(),
        scorer: None,
        new_anytime: true,
        trust_community: false,
        zone: Arc::new(ServerZone::new(chrono_tz::UTC)),
    };
    let key = content_key(7, 40_000);
    let cancel = tokio_util::sync::CancellationToken::new();
    assert!(
        tasks::ensure_features(&cfg, &path, &key, 40_000, None, &cancel)
            .await
            .expect("first")
    );
    assert!(cfg.cache.load(&key).is_some());
    cfg.ffmpeg = "/nonexistent/ffmpeg".into();
    assert!(
        !tasks::ensure_features(&cfg, &path, &key, 40_000, None, &cancel)
            .await
            .expect("second")
    );
}

// ---- governor ----

#[test]
fn quiet_hours_parse_and_wrap_past_midnight() {
    assert_eq!(QuietHours::parse(""), Ok(None));
    let night = QuietHours::parse("22:30-06:00").unwrap().unwrap();
    assert_eq!((night.start_min, night.end_min), (22 * 60 + 30, 6 * 60));
    assert_eq!(night.text(), "22:30-06:00");
    assert!(night.contains(23 * 60));
    assert!(night.contains(5 * 60 + 59));
    assert!(!night.contains(6 * 60));
    assert!(!night.contains(12 * 60));
    let day = QuietHours::parse("01:00-05:00").unwrap().unwrap();
    assert!(day.contains(60) && !day.contains(5 * 60) && !day.contains(0));
    assert!(QuietHours::parse("00:00-00:00")
        .unwrap()
        .unwrap()
        .contains(777));
    for bad in ["22-06", "25:00-01:00", "01:60-02:00", "nope"] {
        assert!(QuietHours::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn governor_closes_only_the_segments_lane() {
    let busy = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let now = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let gov = {
        let busy = Arc::clone(&busy);
        let now = Arc::clone(&now);
        Governor::new(
            QuietHours::parse("01:00-05:00").unwrap(),
            Arc::new(ServerZone::default()),
            Arc::new(move || {
                busy.load(std::sync::atomic::Ordering::Relaxed)
                    .then_some(Timestamp(i64::MAX))
            }),
        )
        .with_clock(Arc::new(move || {
            Timestamp(now.load(std::sync::atomic::Ordering::Relaxed))
        }))
    };
    let at = |h: i64| now.store(h * 3_600_000, std::sync::atomic::Ordering::Relaxed);
    at(2);
    assert_eq!(
        gov.capacity(sched::LANE_SEGMENTS, 1),
        1,
        "inside quiet hours"
    );
    at(12);
    assert_eq!(gov.capacity(sched::LANE_SEGMENTS, 1), 0, "outside");
    assert_eq!(
        gov.capacity(sched::LANE_SEGMENTS_NOW, 1),
        1,
        "urgent reads ignore the quiet hours"
    );
    assert_eq!(gov.capacity(sched::LANE_DISK, 4), 4, "other lanes pass");
    at(3);
    busy.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(gov.capacity(sched::LANE_SEGMENTS, 1), 0, "playback first");
    assert_eq!(
        gov.capacity(sched::LANE_SEGMENTS_NOW, 1),
        0,
        "playback first, urgent or not"
    );
    assert_eq!(gov.capacity(sched::LANE_CPU, 2), 2);
    busy.store(false, std::sync::atomic::Ordering::Relaxed);
    gov.set_quiet(None);
    at(12);
    assert_eq!(gov.capacity(sched::LANE_SEGMENTS, 1), 1, "no quiet hours");
}

#[test]
fn governor_plans_its_next_change() {
    use sched::Governor as _;
    let busy_until = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let gov = {
        let busy_until = Arc::clone(&busy_until);
        Governor::new(
            QuietHours::parse("01:00-05:00").unwrap(),
            Arc::new(ServerZone::default()),
            Arc::new(move || {
                let at = busy_until.load(std::sync::atomic::Ordering::Relaxed);
                (at > 0).then_some(Timestamp(at))
            }),
        )
    };
    let hour = |h: i64| Timestamp(h * 3_600_000);
    assert_eq!(
        gov.next_change(hour(2)),
        Some(hour(5)),
        "the quiet hours end"
    );
    assert_eq!(
        gov.next_change(hour(12)),
        Some(hour(25)),
        "they start the next day"
    );
    busy_until.store(hour(13).0, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(
        gov.next_change(hour(12)),
        Some(hour(13)),
        "playback ends first"
    );
    gov.set_quiet(None);
    busy_until.store(0, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(
        gov.next_change(hour(12)),
        None,
        "nothing changes on the clock"
    );
}

#[test]
fn decode_follows_the_transcode_settings() {
    assert_eq!(
        decode_for("vaapi", "/dev/dri/renderD128", "off"),
        extract::Decode::default()
    );
    assert_eq!(decode_for("none", "", "on"), extract::Decode::default());
    let vaapi = decode_for("vaapi", "/dev/dri/renderD128", "on");
    assert_eq!(vaapi.hwaccel.as_deref(), Some("vaapi"));
    assert_eq!(vaapi.device.as_deref(), Some("/dev/dri/renderD128"));
    let nv = decode_for("nvenc", "0", "on");
    assert_eq!((nv.hwaccel.as_deref(), nv.device), (Some("cuda"), None));
}

// ---- planning and comparing ----

#[test]
fn plan_reads_missing_files_then_compares_changed_seasons() {
    let files = vec![
        season_file("a1", "A", 1, 100),
        season_file("a2", "A", 2, 200),
        season_file("b1", "B", 1, 300),
        season_file("b2", "B", 2, 400),
        season_file("c1", "C", 1, 500),
        season_file("c2", "C", 2, 600),
    ];
    let stored = ["a1", "b1", "b2", "c1"];
    let failed = ["c2"];
    let done = |f: &SeasonFile| {
        stored.contains(&f.file.file_id.as_str()) || failed.contains(&f.file.file_id.as_str())
    };
    let readable = |f: &SeasonFile| stored.contains(&f.file.file_id.as_str());
    let seasons = by_season(&files);
    let mut runs = HashMap::new();
    runs.insert("B".to_string(), season_input(seasons["B"].iter().copied()));
    let p = plan(&files, done, readable, &runs, &Rules::all(0));
    let ids: Vec<&str> = p.extract.iter().map(|f| f.file.file_id.as_str()).collect();
    assert_eq!(ids, ["a2"], "only the missing file is read");
    assert_eq!(p.compare, ["C"], "B is unchanged; C never ran");

    // A file of B changes (new size): B is compared again.
    let mut changed = files.clone();
    changed[3].file.size = 401;
    let p = plan(&changed, done, readable, &runs, &Rules::all(0));
    assert_eq!(p.compare, ["B", "C"]);
}

fn in_library(mut f: SeasonFile, lib: &str, series: &str, added_at: i64) -> SeasonFile {
    f.library_id = lib.into();
    f.series_id = series.into();
    f.added_at = added_at;
    f
}

fn ids(files: &[SeasonFile]) -> Vec<&str> {
    files.iter().map(|f| f.file.file_id.as_str()).collect()
}

#[test]
fn plan_respects_library_modes_and_series_overrides() {
    let files = vec![
        in_library(season_file("a1", "A", 1, 1), "on", "sa", 0),
        in_library(season_file("b1", "B", 1, 2), "off", "sb", 0),
        in_library(season_file("c1", "C", 1, 3), "off", "sc", 0),
        // Library "new" since t=100: D has one new episode, E none.
        in_library(season_file("d1", "D", 1, 4), "new", "sd", 50),
        in_library(season_file("d2", "D", 2, 5), "new", "sd", 150),
        in_library(season_file("e1", "E", 1, 6), "new", "se", 50),
        in_library(season_file("x1", "X", 1, 7), "on", "sx", 0),
    ];
    let mut scope = Scope::default();
    let lib = |mode, since| LibraryScope {
        mode,
        since,
        budget_bytes: None,
    };
    scope
        .libraries
        .insert("off".into(), lib(LibraryMode::Off, None));
    scope
        .libraries
        .insert("new".into(), lib(LibraryMode::New, Some(100)));
    scope.series.insert("sc".into(), true);
    scope.series.insert("sx".into(), false);
    let rules = Rules {
        scope,
        ..Rules::all(10_000_000_000)
    };
    let p = plan(&files, |_| false, |_| false, &HashMap::new(), &rules);
    assert_eq!(
        ids(&p.extract),
        ["a1", "c1", "d1", "d2"],
        "library on; included series in an off library; the whole season of a new episode; \
         not the off library, the old season or the excluded series"
    );
    assert!(p.urgent.is_empty());
}

#[test]
fn switched_off_detection_plans_nothing() {
    let files = vec![in_library(season_file("a1", "A", 1, 1), "lib", "s", 0)];
    let mut scope = Scope::default();
    scope.libraries.insert(
        "lib".into(),
        LibraryScope {
            mode: LibraryMode::Off,
            since: None,
            budget_bytes: None,
        },
    );
    let rules = Rules {
        scope,
        ..Rules::all(0)
    };
    let stored = |_: &SeasonFile| true;
    let p = plan(&files, stored, stored, &HashMap::new(), &rules);
    assert_eq!(p, tasks::Plan::default(), "no read, no compare");
}

#[test]
fn seasons_with_new_files_are_read_urgently() {
    let day = 24 * 3_600_000;
    let now = 10 * day;
    let files = vec![
        in_library(season_file("a1", "A", 1, 1), "lib", "s", now - 5 * day),
        in_library(season_file("a2", "A", 2, 2), "lib", "s", now - day),
        in_library(season_file("b1", "B", 1, 3), "lib", "s", now - 5 * day),
    ];
    let mut rules = Rules {
        new_anytime: true,
        ..Rules::all(now)
    };
    let p = plan(&files, |_| false, |_| false, &HashMap::new(), &rules);
    assert_eq!(
        ids(&p.urgent),
        ["a1", "a2"],
        "the new episode's whole season"
    );
    assert_eq!(ids(&p.extract), ["b1"]);

    rules.new_anytime = false;
    let p = plan(&files, |_| false, |_| false, &HashMap::new(), &rules);
    assert!(p.urgent.is_empty());
    assert_eq!(p.extract.len(), 3);
}

#[test]
fn the_daily_budget_holds_back_older_reads() {
    // 1 GB files of 22 min: one read is about 1 GB * 10.5 / 22.
    let gb = 1_i64 << 30;
    let files: Vec<SeasonFile> = (1..=4)
        .map(|i| in_library(season_file(&format!("a{i}"), "A", i, gb), "lib", "s", 0))
        .collect();
    let one = tasks::file_read_bytes(&files[0]);
    assert!(one > gb / 3 && one < gb, "{one}");
    let rules = Rules {
        budget_left: Some(one + 1),
        ..Rules::all(0)
    };
    let p = plan(&files, |_| false, |_| false, &HashMap::new(), &rules);
    assert_eq!(
        ids(&p.extract),
        ["a1", "a2"],
        "the read that crosses still runs"
    );
    assert_eq!(p.held, 2);
    let spent = Rules {
        budget_left: Some(0),
        ..Rules::all(0)
    };
    let p = plan(&files, |_| false, |_| false, &HashMap::new(), &spent);
    assert!(p.extract.is_empty());
    assert_eq!(p.held, 4);
}

#[test]
fn compare_gives_each_version_its_own_candidates() {
    let feats = synthetic_season(
        9,
        &[
            (30_000, 1_250_000),
            (95_000, 1_240_000),
            (5_000, 1_260_000),
            (30_000, 1_250_000),
        ],
    );
    let files = [
        season_file("e1", "S", 1, 1),
        season_file("e2", "S", 2, 2),
        season_file("e3", "S", 3, 3),
        // A second version of episode 1.
        SeasonFile {
            episode_id: "S-e1".into(),
            ..season_file("e1b", "S", 1, 4)
        },
    ];
    let pairs: Vec<(&SeasonFile, FileFeatures)> = files.iter().zip(feats).collect();
    let got: HashMap<String, Vec<super::Candidate>> = compare(&pairs, &detect::Params::default())
        .into_iter()
        .collect();
    assert_eq!(got.len(), 4);
    for (id, intro_at) in [
        ("e1", 30_000),
        ("e2", 95_000),
        ("e3", 5_000),
        ("e1b", 30_000),
    ] {
        let i = got[id]
            .iter()
            .find(|c| c.kind == Kind::Intro)
            .unwrap_or_else(|| panic!("{id}: no intro"));
        assert!((i.start_ms - intro_at).abs() <= 1_000, "{id}: {i:?}");
        assert_eq!(i.source, Source::Fingerprint);
    }
}

// ---- the job ----

pub(super) async fn seed_season(db: &crate::platform::db::Db, n: i64) {
    for sql in [
        "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES ('lib', 'TV', 'shows', '/media/tv', 0)",
        "INSERT INTO series (id, library_id, title, sort_title, added_at, updated_at) VALUES ('ser', 'lib', 'Show', 'show', 0, 0)",
        "INSERT INTO seasons (id, series_id, number, added_at, updated_at) VALUES ('sea', 'ser', 1, 0, 0)",
        "INSERT INTO seasons (id, series_id, number, added_at, updated_at) VALUES ('sp', 'ser', 0, 0, 0)",
    ] {
        db.execute(sql).await.unwrap();
    }
    for i in 1..=n {
        db.query(
            "INSERT INTO episodes (id, season_id, series_id, number, title, added_at, updated_at) \
             VALUES (?, 'sea', 'ser', ?, 'Ep', 0, 0)",
        )
        .bind(format!("ep{i}"))
        .bind(i)
        .execute(db)
        .await
        .unwrap();
        db.query(
            "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, \
             version, duration_ms, media_info, added_at) VALUES (?, 'episode', ?, 'lib', ?, ?, 0, 'v1', ?, '{}', 0)",
        )
        .bind(format!("f{i}"))
        .bind(format!("ep{i}"))
        .bind(format!("Show/S01E0{i}.mkv"))
        .bind(1000 + i)
        .bind(DUR)
        .execute(db)
        .await
        .unwrap();
    }
    // A special: never compared.
    db.execute(
        "INSERT INTO episodes (id, season_id, series_id, number, title, added_at, updated_at) \
         VALUES ('sp1', 'sp', 'ser', 1, 'Special', 0, 0)",
    )
    .await
    .unwrap();
    db.execute(
        "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, \
         version, duration_ms, media_info, added_at) VALUES ('fsp', 'episode', 'sp1', 'lib', 'Show/S00E01.mkv', 9, 0, 'v1', 1320000, '{}', 0)",
    )
    .await
    .unwrap();
}

pub(super) async fn wait_job(s: &Scheduler, id: &str) -> sched::Job {
    let deadline = Instant::now() + StdDuration::from_secs(20);
    loop {
        let job = s.store().get_job(id).await.expect("job");
        if !job.state.active() {
            return job;
        }
        assert!(Instant::now() < deadline, "job is {:?}", job.state);
        tokio::time::sleep(StdDuration::from_millis(10)).await;
    }
}

/// With every file's features stored, a plan needs no ffmpeg: the job
/// compares the season, writes fingerprint candidates, resolves the files and
/// records the run; a second plan finds nothing to do.
#[tokio::test]
async fn job_compares_a_stored_season_and_resolves_it() {
    let db = open_test_db().await;
    seed_season(&db, 3).await;
    let dir = tempfile::tempdir().expect("dir");
    let cache = FeatureCache::new(dir.path());
    let feats = synthetic_season(
        5,
        &[(30_000, 1_250_000), (95_000, 1_240_000), (5_000, 1_260_000)],
    );
    for (i, f) in feats.iter().enumerate() {
        cache
            .save(&content_key(1001 + i as i64, DUR), f)
            .expect("save");
    }
    let scheduler = Arc::new(Scheduler::new(
        Arc::new(sched::Store::new(db.db().clone())),
        sched::Options {
            flush_interval: Duration(10 * MILLISECOND.0),
            procs: 4,
            ..sched::Options::default()
        },
    ));
    let t = tasks::register(
        &scheduler,
        db.db().clone(),
        tasks::Config {
            ffmpeg: "/nonexistent/ffmpeg".into(),
            decode: extract::Decode::default(),
            cache,
            params: detect::Params::default(),
            scorer: None,
            new_anytime: true,
            trust_community: false,
            zone: Arc::new(ServerZone::new(chrono_tz::UTC)),
        },
    )
    .expect("register");
    let cancel = tokio_util::sync::CancellationToken::new();
    let running = Arc::clone(&scheduler);
    let token = cancel.clone();
    let handle = tokio::spawn(async move {
        let _ = running.run(token).await;
    });

    let (job, _) = t
        .start_library("lib", Priority::Requested, "")
        .await
        .expect("start");
    let job = wait_job(&scheduler, &job.id).await;
    assert_eq!(job.state, JobState::Completed, "{job:?}");
    for (i, intro_at) in [(1, 30_000), (2, 95_000), (3, 5_000)] {
        let segs = store::resolve_file(&db, &format!("f{i}")).await.unwrap();
        let intro = segs
            .iter()
            .find(|s| s.kind == Kind::Intro)
            .unwrap_or_else(|| panic!("f{i}: no intro in {segs:?}"));
        assert!(
            (intro.start_ms - intro_at).abs() <= 1_000,
            "f{i}: {intro:?}"
        );
        assert_eq!(intro.source, Source::Fingerprint);
    }
    assert!(store::season_run(&db, "sea").await.unwrap().is_some());
    assert!(
        store::season_run(&db, "sp").await.unwrap().is_none(),
        "specials are skipped"
    );

    // Nothing changed: the second job only plans.
    let (again, _) = t
        .start_library("lib", Priority::Requested, "")
        .await
        .expect("start");
    let again = wait_job(&scheduler, &again.id).await;
    assert_eq!(again.state, JobState::Completed);
    assert_eq!(again.tasks_total, 1, "only the plan ran: {again:?}");

    // "Detect now" compares the season again although nothing changed, and
    // ignores scope (the library is off).
    super::scope::set_library(&db, "lib", LibraryMode::Off, None)
        .await
        .unwrap();
    let (now, _) = t
        .detect_now(&tasks::Target::Series("ser".into()), "admin")
        .await
        .expect("detect now");
    let now = wait_job(&scheduler, &now.id).await;
    assert_eq!(now.state, JobState::Completed, "{now:?}");
    assert_eq!(now.tasks_total, 2, "plan_now and one compare: {now:?}");

    // The library is off: a plan queues nothing.
    let (off, _) = t
        .start_library("lib", Priority::Requested, "")
        .await
        .expect("start");
    let off = wait_job(&scheduler, &off.id).await;
    assert_eq!(off.tasks_total, 1, "{off:?}");

    // The scan hand-off: a scan that finishes after the first look plans the
    // library once (the scanner's after-scan hook runs it).
    let latest = |sched: Arc<Scheduler>| async move {
        sched
            .store()
            .latest_job(tasks::JOB_KIND, "lib")
            .await
            .unwrap()
            .map(|j| j.id)
    };
    let mut seen = std::collections::HashMap::new();
    t.after_scans(&mut seen).await.unwrap();
    assert_eq!(
        latest(Arc::clone(&scheduler)).await,
        Some(off.id.clone()),
        "first look only records"
    );
    crate::catalog::Store::new(db.db().clone())
        .touch_scan("lib", Timestamp::now())
        .await
        .expect("a scan finishes");
    t.after_scans(&mut seen).await.unwrap();
    let planned = latest(Arc::clone(&scheduler)).await.expect("plan");
    assert_ne!(planned, off.id, "a finished scan starts a plan");
    wait_job(&scheduler, &planned).await;
    t.after_scans(&mut seen).await.unwrap();
    assert_eq!(
        latest(Arc::clone(&scheduler)).await,
        Some(planned),
        "no new scan, no new plan"
    );

    scheduler.close().await;
    cancel.cancel();
    handle.abort();
}

// ---- movies ----

fn movie(id: &str, added_at: i64) -> store::MovieEntry {
    store::MovieEntry {
        file: FileInfo {
            file_id: id.to_string(),
            path: format!("/media/{id}.mkv"),
            size: (1 << 30) + id.len() as i64 * 7 + id.as_bytes()[0] as i64,
            duration_ms: Some(7_200_000),
        },
        library_id: "mlib".to_string(),
        movie_id: format!("m-{id}"),
        added_at,
    }
}

#[test]
fn movie_plans_read_new_model_keys_and_detect_changed_files() {
    let now = tasks::NEW_WINDOW_MS + 1_000;
    let files = [
        movie("a", 0),
        movie("b", 0),
        movie("c", 0),
        movie("new", now - 100),
    ];
    let key = |f: &store::MovieEntry| tasks::movie_key(&f.content_key(), "m1");
    // A new model gives another key.
    assert_ne!(
        key(&files[0]),
        tasks::movie_key(&files[0].content_key(), "m2")
    );
    let stored = [key(&files[0]), key(&files[1])];
    let runs = HashMap::from([("a".to_string(), key(&files[0]))]);
    let rules = Rules {
        new_anytime: true,
        budget_left: Some(0),
        ..Rules::all(now)
    };
    let p = tasks::plan_movies(
        &files,
        key,
        |k| stored.iter().any(|s| s == k),
        &runs,
        &rules,
    );
    assert_eq!(p.compare, ["b"], "a ran with this key already");
    assert_eq!(
        p.urgent
            .iter()
            .map(|f| f.file.file_id.as_str())
            .collect::<Vec<_>>(),
        ["new"]
    );
    assert!(p.extract.is_empty());
    assert_eq!(p.held, 1, "c waits for the budget");
    // A movie read takes the end window only: 10 of 120 minutes.
    let one = tasks::movie_read_bytes(&files[0]);
    assert!(one > (1 << 30) / 13 && one < (1 << 30) / 11, "{one}");
    // An off library reads nothing.
    let mut off = Rules::all(1_000);
    off.scope.libraries.insert(
        "mlib".to_string(),
        LibraryScope {
            mode: LibraryMode::Off,
            ..LibraryScope::default()
        },
    );
    let p = tasks::plan_movies(&files, key, |_| false, &HashMap::new(), &off);
    assert_eq!(p, tasks::MoviePlan::default());
}

/// A movies library with a credits model: the plan detects a movie whose
/// scored features are stored, records the run, and plans nothing more.
#[tokio::test]
async fn job_detects_a_stored_movies_credits() {
    let db = open_test_db().await;
    for sql in [
        "INSERT INTO libraries (id, name, kind, root_path, created_at) VALUES ('mlib', 'Films', 'movies', '/media/films', 0)",
        "INSERT INTO movies (id, library_id, title, sort_title, added_at, updated_at) VALUES ('mov', 'mlib', 'Film', 'film', 0, 0)",
        "INSERT INTO video_files (id, owner_kind, owner_id, library_id, rel_path, size, mtime_ms, \
         version, duration_ms, media_info, added_at) VALUES ('mf', 'movie', 'mov', 'mlib', 'Film.mkv', 5000, 0, 'v1', 7200000, '{}', 0)",
    ] {
        db.execute(sql).await.unwrap();
    }
    let dir = tempfile::tempdir().expect("dir");
    let cache = FeatureCache::new(dir.path());
    let scorer = super::detect::score::testing::DarkScorer;
    let key = tasks::movie_key(&content_key(5000, 7_200_000), "test-dark-v1");
    cache
        .save(
            &key,
            &super::detect::tests::scored_movie((6_800_000, 7_170_000), "test-dark-v1"),
        )
        .expect("save");
    let scheduler = Arc::new(Scheduler::new(
        Arc::new(sched::Store::new(db.db().clone())),
        sched::Options {
            flush_interval: Duration(10 * MILLISECOND.0),
            procs: 4,
            ..sched::Options::default()
        },
    ));
    let t = tasks::register(
        &scheduler,
        db.db().clone(),
        tasks::Config {
            ffmpeg: "/nonexistent/ffmpeg".into(),
            decode: extract::Decode::default(),
            cache,
            params: detect::Params::default(),
            scorer: Some(Arc::new(scorer)),
            new_anytime: true,
            trust_community: false,
            zone: Arc::new(ServerZone::new(chrono_tz::UTC)),
        },
    )
    .expect("register");
    let cancel = tokio_util::sync::CancellationToken::new();
    let running = Arc::clone(&scheduler);
    let token = cancel.clone();
    let handle = tokio::spawn(async move {
        let _ = running.run(token).await;
    });

    let (job, _) = t
        .start_library("mlib", Priority::Requested, "")
        .await
        .expect("start");
    let job = wait_job(&scheduler, &job.id).await;
    assert_eq!(job.state, JobState::Completed, "{job:?}");
    assert_eq!(job.tasks_total, 2, "plan and one movie compare: {job:?}");
    let segs = store::resolve_file(&db, "mf").await.unwrap();
    let credits = segs
        .iter()
        .find(|s| s.kind == Kind::Credits)
        .unwrap_or_else(|| panic!("no credits in {segs:?}"));
    assert_eq!(
        (credits.start_ms, credits.source),
        (6_800_000, Source::Visual)
    );
    assert_eq!(store::file_run(&db, "mf").await.unwrap(), Some(key));

    let (again, _) = t
        .start_library("mlib", Priority::Requested, "")
        .await
        .expect("start");
    let again = wait_job(&scheduler, &again.id).await;
    assert_eq!(again.tasks_total, 1, "only the plan ran: {again:?}");

    let (now, _) = t
        .detect_now(&tasks::Target::Movie("mov".into()), "admin")
        .await
        .expect("detect now");
    let now = wait_job(&scheduler, &now.id).await;
    assert_eq!(now.state, JobState::Completed, "{now:?}");
    assert_eq!(now.tasks_total, 2, "plan_now and the compare: {now:?}");

    scheduler.close().await;
    cancel.cancel();
    handle.abort();
}

/// A season whose fourth episode has a long cold open: with its late intro
/// window stored, the compare finds the intro there and reads nothing.
#[tokio::test]
async fn job_finds_a_late_intro_from_a_stored_late_window() {
    let db = open_test_db().await;
    seed_season(&db, 4).await;
    let dir = tempfile::tempdir().expect("dir");
    let cache = FeatureCache::new(dir.path());
    let (feats, late) = super::detect::tests::late_season(3);
    for (i, f) in feats.iter().enumerate() {
        cache
            .save(&content_key(1001 + i as i64, DUR), f)
            .expect("save");
    }
    cache
        .save(
            &tasks::late_key(&content_key(1004, DUR)),
            &detect::late_features(DUR, late),
        )
        .expect("save late");
    let scheduler = Arc::new(Scheduler::new(
        Arc::new(sched::Store::new(db.db().clone())),
        sched::Options {
            flush_interval: Duration(10 * MILLISECOND.0),
            procs: 4,
            ..sched::Options::default()
        },
    ));
    let t = tasks::register(
        &scheduler,
        db.db().clone(),
        tasks::Config {
            ffmpeg: "/nonexistent/ffmpeg".into(),
            decode: extract::Decode::default(),
            cache,
            params: detect::Params::default(),
            scorer: None,
            new_anytime: true,
            trust_community: false,
            zone: Arc::new(ServerZone::new(chrono_tz::UTC)),
        },
    )
    .expect("register");
    let cancel = tokio_util::sync::CancellationToken::new();
    let running = Arc::clone(&scheduler);
    let token = cancel.clone();
    let handle = tokio::spawn(async move {
        let _ = running.run(token).await;
    });
    let (job, _) = t
        .start_library("lib", Priority::Requested, "")
        .await
        .expect("start");
    let job = wait_job(&scheduler, &job.id).await;
    assert_eq!(job.state, JobState::Completed, "{job:?}");
    assert_eq!(
        job.tasks_total, 2,
        "plan and compare, no late read: {job:?}"
    );
    let segs = store::resolve_file(&db, "f4").await.unwrap();
    let intro = segs
        .iter()
        .find(|s| s.kind == Kind::Intro)
        .unwrap_or_else(|| panic!("no intro in {segs:?}"));
    assert!((intro.start_ms - 400_000).abs() <= 1_000, "{intro:?}");
    scheduler.close().await;
    cancel.cancel();
    handle.abort();
}

fn set(ids: &[&str]) -> HashSet<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

#[test]
fn covered_seasons_read_only_a_sample() {
    let mut files: Vec<SeasonFile> = (1..=8)
        .map(|i| season_file(&format!("a{i}"), "A", i, i))
        .collect();
    files.extend((1..=4).map(|i| season_file(&format!("b{i}"), "B", i, 10 + i)));
    files.extend((1..=6).map(|i| season_file(&format!("c{i}"), "C", i, 20 + i)));
    let a: Vec<String> = (1..=8).map(|i| format!("a{i}")).collect();
    let mut trust = tasks::Trust {
        covered: a
            .iter()
            .cloned()
            .chain(set(&["b1", "c4", "c5", "c6"]))
            .collect(),
        has_intro: a
            .iter()
            .cloned()
            .chain(set(&["b1", "c1", "c2", "c3", "c4", "c5", "c6"]))
            .collect(),
        distrusted: HashSet::new(),
    };
    let rules = |trust: &tasks::Trust| Rules {
        trust: trust.clone(),
        ..Rules::all(0)
    };
    let p = plan(
        &files,
        |_| false,
        |_| false,
        &HashMap::new(),
        &rules(&trust),
    );
    assert_eq!(
        ids(&p.extract),
        ["a2", "a5", "a7", "b1", "b2", "b3", "b4", "c1", "c2", "c3"],
        "A: three covered files spread over the season; B: the files not covered, \
         and b1 to check its intro; C: its three uncovered files with intros check them"
    );

    trust.distrusted = set(&["A"]);
    let p = plan(
        &files,
        |_| false,
        |_| false,
        &HashMap::new(),
        &rules(&trust),
    );
    assert_eq!(
        ids(&p.extract)
            .iter()
            .filter(|id| id.starts_with('a'))
            .count(),
        8,
        "a season whose check failed is read whole"
    );

    // The sample is stored: A is compared, not read further.
    let stored = ["a2", "a5", "a7"];
    trust.distrusted.clear();
    let p = plan(
        &files[..8],
        |f| stored.contains(&f.file.file_id.as_str()),
        |f| stored.contains(&f.file.file_id.as_str()),
        &HashMap::new(),
        &rules(&trust),
    );
    assert!(p.extract.is_empty(), "{:?}", ids(&p.extract));
    assert_eq!(p.compare, ["A"]);

    let p = plan(
        &files,
        |_| false,
        |_| false,
        &HashMap::new(),
        &Rules::all(0),
    );
    assert_eq!(
        p.extract.len(),
        18,
        "with the setting off every file is read"
    );
}

#[test]
fn community_intros_hold_unless_detection_mostly_disagrees() {
    let intro = |source, start: i64| {
        super::Candidate::new(source, Kind::Intro, start, Some(start + 60_000), 0.8)
    };
    // (community intro start, detected intro start) per file; `None` = none.
    let season = |pairs: &[(Option<i64>, Option<i64>)]| -> Vec<(i64, Vec<super::Candidate>)> {
        pairs
            .iter()
            .map(|(c, d)| {
                let mut v = Vec::new();
                v.extend(c.map(|s| intro(Source::Introdb, s)));
                v.extend(d.map(|s| intro(Source::Fingerprint, s)));
                (DUR, v)
            })
            .collect()
    };
    assert!(tasks::intros_hold(&season(
        &[(Some(30_000), Some(33_000)); 3]
    )));
    assert!(
        tasks::intros_hold(&season(&[
            (Some(30_000), Some(31_000)),
            (Some(30_000), Some(31_000)),
            (Some(30_000), Some(140_000)),
        ])),
        "one detection miss in three keeps the community data"
    );
    assert!(!tasks::intros_hold(&season(&[
        (Some(130_000), Some(24_000)),
        (Some(130_000), Some(24_000)),
        (Some(30_000), Some(31_000)),
    ])));
    assert!(
        tasks::intros_hold(&season(&[(Some(30_000), None), (None, Some(30_000))])),
        "files without both intros say nothing"
    );
    assert!(
        !tasks::intros_hold(&season(&[
            (Some(DUR + 5_000), Some(30_000)),
            (Some(130_000), Some(30_000))
        ])),
        "an intro the file check rejects does not count; the other disagrees"
    );
}

/// Runs a library plan with community intro and credits stored for every
/// file of a five-episode season and features only for the sample (f1, f3,
/// f5). Returns the finished job.
async fn plan_with_community_intros(offset_ms: i64) -> sched::Job {
    let db = open_test_db().await;
    seed_season(&db, 5).await;
    let at = [30_000, 95_000, 5_000, 60_000, 20_000];
    for (i, start) in at.iter().enumerate() {
        let id = format!("f{}", i + 1);
        let key = content_key(1001 + i as i64, DUR);
        let community = [
            super::Candidate::new(
                Source::Introdb,
                Kind::Intro,
                start + offset_ms,
                Some(start + offset_ms + 60_000),
                0.7,
            ),
            super::Candidate::new(Source::Introdb, Kind::Credits, 1_250_000, None, 0.7),
        ];
        store::replace_candidates(&db, &id, &key, Source::Introdb, &community)
            .await
            .unwrap();
    }
    let dir = tempfile::tempdir().expect("dir");
    let cache = FeatureCache::new(dir.path());
    let feats = synthetic_season(5, &at.map(|s| (s, 1_250_000)));
    for i in [0, 2, 4] {
        cache
            .save(&content_key(1001 + i as i64, DUR), &feats[i])
            .expect("save");
    }
    // An ffmpeg that always fails: a read is tried, fails for good, and is
    // counted.
    let ffmpeg = dir.path().join("ffmpeg");
    std::fs::write(&ffmpeg, "#!/bin/sh\nexit 1\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&ffmpeg, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let scheduler = Arc::new(Scheduler::new(
        Arc::new(sched::Store::new(db.db().clone())),
        sched::Options {
            flush_interval: Duration(10 * MILLISECOND.0),
            procs: 4,
            ..sched::Options::default()
        },
    ));
    let t = tasks::register(
        &scheduler,
        db.db().clone(),
        tasks::Config {
            ffmpeg,
            decode: extract::Decode::default(),
            cache,
            params: detect::Params::default(),
            scorer: None,
            new_anytime: true,
            trust_community: true,
            zone: Arc::new(ServerZone::new(chrono_tz::UTC)),
        },
    )
    .expect("register");
    let cancel = tokio_util::sync::CancellationToken::new();
    let running = Arc::clone(&scheduler);
    let token = cancel.clone();
    let handle = tokio::spawn(async move {
        let _ = running.run(token).await;
    });
    let (job, _) = t
        .start_library("lib", Priority::Requested, "")
        .await
        .expect("start");
    let job = wait_job(&scheduler, &job.id).await;
    scheduler.close().await;
    cancel.cancel();
    handle.abort();
    job
}

#[tokio::test]
async fn a_sample_that_matches_the_community_intros_is_enough() {
    let job = plan_with_community_intros(0).await;
    assert_eq!(
        (job.tasks_total, job.tasks_failed),
        (2, 0),
        "plan and one compare of the sample; f2 and f4 are not read: {job:?}"
    );
}

#[tokio::test]
async fn a_sample_that_disagrees_reads_the_whole_season() {
    let job = plan_with_community_intros(120_000).await;
    assert_eq!(
        (job.tasks_total, job.tasks_failed),
        (4, 2),
        "plan, compare, then reads of f2 and f4 (which fail here): {job:?}"
    );
}
