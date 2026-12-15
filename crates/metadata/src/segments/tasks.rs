//! Intro and credits detection as scheduler tasks.
//!
//! One `segments` job per shows library (key: the library id) holds these
//! kinds:
//!
//! - `segments.plan` (key: library id) lists the library's season files in
//!   scope ([`super::scope`]) and enqueues an extract for each file with no
//!   stored features, and a compare for each season whose files changed since
//!   its last comparison. Reads of older files stop at the library's daily
//!   budget.
//! - `segments.extract` (key: `file id:content key`) reads one file's two
//!   windows with ffmpeg and stores the features ([`FeatureCache`]). It holds
//!   the `disk` lane and the `segments` lane, which the [`Governor`] closes
//!   outside quiet hours and during playback. When it stores the last missing
//!   file of its season it enqueues that season's compare.
//! - `segments.extract_now` is the same read in the `segments_now` lane, which
//!   ignores the quiet hours (playback still comes first). The plan uses it
//!   for seasons with a file added in the last [`NEW_WINDOW_MS`] (when
//!   [`Config::new_anytime`] is on), and "detect now" always.
//! - `segments.compare` (key: season id) runs [`detect::detect`] over the
//!   season's stored features, writes the candidates as source `fingerprint`
//!   and resolves each file. It holds the `cpu` lane and reads no media.
//!   When most of the season has an intro, it enqueues an extract of the
//!   late intro window ([`detect::late_window`], stored under [`late_key`])
//!   for each file with none (a long cold open); each such read compares the
//!   season again.
//!
//! Movies libraries use the same job. A movie has no season to compare with,
//! so only a credits model ([`Config::scorer`]) finds its credits
//! ([`detect::detect_movie`]); without one their plan does nothing. Their
//! plan reads each movie file in scope with no features for the current
//! model (its end window only, [`movie_key`]), and enqueues a
//! `segments.compare_movie` (key: file id) for each file whose features
//! changed since its last detection. A model with a new id reads every movie
//! again.
//!
//! [`Tasks::start_timed`] starts a plan for every shows and movies library on
//! a schedule, and a library's plan when its scan finishes (the scanner's
//! after-scan hook, [`Tasks::start_library`]). The [`Governor`] tells the
//! scheduler when the lane reopens: the quiet hours' edges and the end of
//! playback are planned dispatch rounds, and the last viewer leaving wakes it.
//!
//! "Detect now" ([`Tasks::detect_now`]) is a `segments.now` job (key: the
//! target) with one `segments.plan_now` task: it reads the target's seasons
//! in the `segments_now` lane, ignoring scope and budget, and compares them
//! again even when their files did not change.
//!
//! [`Governor`]: super::governor::Governor

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::Digest as _;
use tokio_util::sync::CancellationToken;

use super::cache::FeatureCache;
use super::detect::{self, extract, FileFeatures};
use super::scope::{self, Scope};
use super::store::{self, SeasonFile};
use super::Source;
use moss_jobs::tasks::{
    self, JobSpec, Kind, NewTask, Priority, Runtime, Scheduler, Task, TaskFailure,
};
use moss_jobs::timer::{First, Timer, When};
use moss_platform::db::Db;
use moss_platform::schedule::ServerZone;
use moss_platform::timestamp::{Duration, Timestamp, MINUTE};

/// The result of a detection job (`segments`, `segments.now`,
/// `segments.community`): what its finished comparisons and lookups found.
/// Each one adds its counts, so the job says what it found and not only how
/// many tasks ran.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundCounts {
    /// Files compared or looked up.
    pub files: i64,
    /// Of those, files that have at least one segment now.
    pub with_segments: i64,
    /// Segments (intros, recaps, credits, previews) those files have now.
    pub segments: i64,
}

/// Adds one comparison's or lookup's counts to the job result. `per_file` is
/// the number of segments of each file it decided.
pub(crate) async fn add_found(rt: &Runtime, per_file: &[usize]) {
    let files = per_file.len() as i64;
    let with_segments = per_file.iter().filter(|n| **n > 0).count() as i64;
    let segments = per_file.iter().sum::<usize>() as i64;
    rt.set_result(|previous| {
        let mut counts = previous
            .and_then(|value| serde_json::from_str::<FoundCounts>(value.get()).ok())
            .unwrap_or_default();
        counts.files += files;
        counts.with_segments += with_segments;
        counts.segments += segments;
        tasks::to_raw(&counts)
    })
    .await;
}

/// The library's detection job; its key is the library id.
pub const JOB_KIND: &str = "segments";
/// Plans a library; its key is the library id.
pub const KIND_PLAN: &str = "segments.plan";
/// Reads one file; its key is `file id:content key`.
pub const KIND_EXTRACT: &str = "segments.extract";
/// Reads one file in the `segments_now` lane; its key is `file id:content key`.
pub const KIND_EXTRACT_NOW: &str = "segments.extract_now";
/// A "detect now" job; its key is the target (`series:<id>`, `season:<id>`
/// or `file:<id>`).
pub const JOB_KIND_NOW: &str = "segments.now";
/// Plans a "detect now" job; its key is the target.
pub const KIND_PLAN_NOW: &str = "segments.plan_now";
/// Files added this recently (ms) are new: their season is read in the
/// `segments_now` lane.
pub const NEW_WINDOW_MS: i64 = 2 * 24 * 3_600_000;
/// Compares one season; its key is the season id.
pub const KIND_COMPARE: &str = "segments.compare";
/// Detects one movie file's credits; its key is the file id.
pub const KIND_COMPARE_MOVIE: &str = "segments.compare_movie";
/// An extract that runs longer is stopped (a 5 GB remux over NFS takes about
/// a minute).
pub const EXTRACT_TIMEOUT: Duration = Duration(15 * MINUTE.0);
/// A compare that runs longer is stopped.
pub const COMPARE_TIMEOUT: Duration = Duration(10 * MINUTE.0);

/// What detection needs to run.
#[derive(Clone, Debug)]
pub struct Config {
    /// The ffmpeg binary.
    pub ffmpeg: PathBuf,
    /// Software or hardware decode.
    pub decode: extract::Decode,
    /// Where features are stored.
    pub cache: FeatureCache,
    /// Detector knobs.
    pub params: detect::Params,
    /// The credits model that scores end-window frames while they are read
    /// (`detect::score`); `None` reads without scores.
    pub scorer: Option<std::sync::Arc<dyn detect::score::FrameScorer>>,
    /// Read seasons with new files right away (`segments_now` lane), not in
    /// the quiet hours.
    pub new_anytime: bool,
    /// Trust community times that pass the file check
    /// (`KOWNIP_SEGMENTS_TRUST_COMMUNITY`): a movie they cover is not read;
    /// in a season, the episodes they cover are read only as a sample that
    /// checks the community intros ([`Trust`], [`season_need`]).
    pub trust_community: bool,
    /// The server time zone: the read budget counts per local day.
    pub zone: Arc<ServerZone>,
}

#[derive(Debug, Serialize, Deserialize)]
struct ExtractPayload {
    file_id: String,
    content_key: String,
    season_id: String,
    #[serde(default)]
    library_id: String,
    /// The estimated bytes of the read ([`scope::read_bytes`]).
    #[serde(default)]
    bytes: i64,
    /// A movie file: read its end window only, under [`movie_key`].
    #[serde(default)]
    movie: bool,
    /// Read the late intro window only, under [`late_key`].
    #[serde(default)]
    late: bool,
}

/// The feature cache key of a file's late intro window.
pub fn late_key(content_key: &str) -> String {
    format!("{content_key}:late")
}

/// The bytes a late intro window read of `f` takes.
pub fn late_read_bytes(f: &SeasonFile) -> i64 {
    let d = f.file.duration_ms.unwrap_or(0);
    let len = detect::late_window(d).map_or(0, |w| w.len_ms);
    scope::read_bytes(f.file.size, d, len)
}

fn late_task(f: &SeasonFile, urgent: bool) -> NewTask {
    let payload = ExtractPayload {
        file_id: f.file.file_id.clone(),
        content_key: f.content_key(),
        season_id: f.season_id.clone(),
        library_id: f.library_id.clone(),
        bytes: late_read_bytes(f),
        movie: false,
        late: true,
    };
    NewTask {
        payload: serde_json::to_value(&payload).ok(),
        ..NewTask::new(
            if urgent {
                KIND_EXTRACT_NOW
            } else {
                KIND_EXTRACT
            },
            &format!("{}:{}:late", payload.file_id, payload.content_key),
        )
    }
}

/// The feature cache key of a movie read: its content key and the credits
/// model, so a new model reads the movie again (movie features are only
/// useful with scores).
pub fn movie_key(content_key: &str, scorer_id: &str) -> String {
    let digest = sha2::Sha256::digest(scorer_id.as_bytes());
    let n = u64::from_le_bytes(digest[..8].try_into().unwrap_or_default());
    format!("{content_key}:m{n}")
}

/// The bytes one movie read takes (its end window).
pub fn movie_read_bytes(f: &store::MovieEntry) -> i64 {
    let d = f.file.duration_ms.unwrap_or(0);
    scope::read_bytes(f.file.size, d, detect::movie_window(d).len_ms)
}

/// What one movie plan pass found to do.
#[derive(Debug, Default, PartialEq)]
pub struct MoviePlan {
    /// Files to read when the `segments` lane is open.
    pub extract: Vec<store::MovieEntry>,
    /// Files to read right away (`segments_now` lane).
    pub urgent: Vec<store::MovieEntry>,
    /// File ids to detect from stored features.
    pub compare: Vec<String>,
    /// Files the daily budget holds back until tomorrow.
    pub held: usize,
}

/// Plans one movies library, like [`plan`] but per file: `key` gives a
/// file's feature key ([`movie_key`]), `done` whether it is stored (or
/// failed lately), and `runs` (by file id) the key of its last detection.
pub fn plan_movies(
    files: &[store::MovieEntry],
    key: impl Fn(&store::MovieEntry) -> String,
    done: impl Fn(&str) -> bool,
    runs: &HashMap<String, String>,
    rules: &Rules,
) -> MoviePlan {
    let mut out = MoviePlan::default();
    let mut spent = 0i64;
    for f in files {
        if !rules.scope.wants(&f.library_id, "", f.added_at)
            || rules.trust.covered.contains(&f.file.file_id)
        {
            continue;
        }
        let k = key(f);
        if done(&k) {
            if runs.get(&f.file.file_id) != Some(&k) {
                out.compare.push(f.file.file_id.clone());
            }
            continue;
        }
        if rules.new_anytime && f.added_at >= rules.now - NEW_WINDOW_MS {
            out.urgent.push(f.clone());
            continue;
        }
        match rules.budget_left {
            Some(left) if spent >= left => out.held += 1,
            _ => {
                spent += movie_read_bytes(f);
                out.extract.push(f.clone());
            }
        }
    }
    out
}

/// What one plan pass found to do.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// Files to read when the `segments` lane is open.
    pub extract: Vec<SeasonFile>,
    /// Files to read right away (`segments_now` lane).
    pub urgent: Vec<SeasonFile>,
    /// Seasons to compare.
    pub compare: Vec<String>,
    /// Files the daily budget holds back until tomorrow.
    pub held: usize,
}

/// What a plan pass may read.
#[derive(Clone, Debug)]
pub struct Rules {
    pub scope: Scope,
    /// Now, in ms.
    pub now: i64,
    /// [`Config::new_anytime`].
    pub new_anytime: bool,
    /// Bytes the library may still read today; `None` = no budget.
    pub budget_left: Option<i64>,
    /// What community data saves ([`Config::trust_community`]).
    pub trust: Trust,
}

impl Rules {
    /// Every file in scope, no budget, new files not urgent.
    pub fn all(now: i64) -> Rules {
        Rules {
            scope: Scope::default(),
            now,
            new_anytime: false,
            budget_left: None,
            trust: Trust::default(),
        }
    }
}

/// Episodes per season read to check the community intros against
/// detection before the rest of the season is trusted. Audio detection needs
/// a few episodes of a season to find an intro, and community errors seen so
/// far are per show or per release, so each season is checked.
pub const SAMPLE: usize = 3;

/// What community data means for a plan ([`Config::trust_community`]).
/// Empty when the setting is off: every file is read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trust {
    /// File ids whose community times pass the file check for every kind
    /// asked: intro and credits for an episode, credits for a movie. Such an
    /// episode is read only as part of its season's sample ([`season_need`]);
    /// such a movie is not read.
    pub covered: HashSet<String>,
    /// File ids with a community intro that passes the file check, covered
    /// ones included: the files whose intros detection can check.
    pub has_intro: HashSet<String>,
    /// Seasons where detection disagreed with the community intros
    /// ([`intros_hold`]): read whole, and detection wins there.
    pub distrusted: HashSet<String>,
}

/// The [`Trust`] of episode files from their stored candidates (by file id,
/// stale ones included; [`store::trust_candidates`]).
pub fn season_trust(
    files: &[SeasonFile],
    cands: &HashMap<String, Vec<store::StoredCandidate>>,
) -> Trust {
    let mut out = Trust::default();
    let mut seasons: BTreeMap<&str, Vec<(i64, Vec<super::Candidate>)>> = BTreeMap::new();
    for f in files {
        let Some(d) = f.file.duration_ms.filter(|d| *d > 0) else {
            continue;
        };
        let key = f.content_key();
        let current: Vec<super::Candidate> = cands
            .get(&f.file.file_id)
            .into_iter()
            .flatten()
            .filter(|c| c.content_key == key)
            .map(|c| c.candidate.clone())
            .collect();
        let id = &f.file.file_id;
        if super::check::community_covers(&current, d, &[super::Kind::Intro, super::Kind::Credits])
        {
            out.covered.insert(id.clone());
        }
        if super::check::community_covers(&current, d, &[super::Kind::Intro]) {
            out.has_intro.insert(id.clone());
        }
        seasons
            .entry(f.season_id.as_str())
            .or_default()
            .push((d, current));
    }
    for (season, files) in seasons {
        if !intros_hold(&files) {
            out.distrusted.insert(season.to_string());
        }
    }
    out
}

/// Whether detection agrees with the community intros of one season's files
/// (`(duration_ms, current candidates)` each). A file counts when it has a
/// detected intro and a community intro that passes the file check, and
/// agrees when one such pair has both edges within [`super::AGREE_MS`].
/// Credits are not compared: community credits start at the text, detected
/// ones at the end music. The intros hold unless more files disagree than
/// agree, since detection itself misses about one intro in six: one miss in
/// a sample of three must not throw out good data.
pub fn intros_hold(files: &[(i64, Vec<super::Candidate>)]) -> bool {
    let (mut agree, mut disagree) = (0usize, 0usize);
    for (d, cands) in files {
        let community: Vec<&super::Candidate> = cands
            .iter()
            .filter(|c| {
                c.kind == super::Kind::Intro
                    && c.source.is_community()
                    && super::check::check(c, *d, cands).is_ok()
            })
            .collect();
        let detected: Vec<&super::Candidate> = cands
            .iter()
            .filter(|c| c.kind == super::Kind::Intro && c.source.is_detection())
            .collect();
        if community.is_empty() || detected.is_empty() {
            continue;
        }
        if detected
            .iter()
            .any(|a| community.iter().any(|b| super::resolve::edges_agree(a, b)))
        {
            agree += 1;
        } else {
            disagree += 1;
        }
    }
    disagree <= agree
}

/// The files of one season (`eps`, in episode order) a plan reads. All of
/// them unless the season has covered files ([`Trust::covered`]) and is not
/// distrusted. Then: every file that is not covered, plus covered files
/// spread over the season until [`SAMPLE`] read files have a community intro
/// for detection to check.
pub fn season_need<'a>(season: &str, eps: &[&'a SeasonFile], trust: &Trust) -> Vec<&'a SeasonFile> {
    let covered = |f: &SeasonFile| trust.covered.contains(&f.file.file_id);
    if trust.distrusted.contains(season) || !eps.iter().any(|f| covered(f)) {
        return eps.to_vec();
    }
    let checked = eps
        .iter()
        .filter(|f| !covered(f) && trust.has_intro.contains(&f.file.file_id))
        .count();
    let pool: Vec<&SeasonFile> = eps.iter().copied().filter(|f| covered(f)).collect();
    let k = SAMPLE.saturating_sub(checked);
    let picked: HashSet<&str> = if pool.len() <= k {
        pool.iter().map(|f| f.file.file_id.as_str()).collect()
    } else {
        (0..k)
            .map(|i| {
                pool[(2 * i + 1) * pool.len() / (2 * k)]
                    .file
                    .file_id
                    .as_str()
            })
            .collect()
    };
    eps.iter()
        .copied()
        .filter(|f| !covered(f) || picked.contains(f.file.file_id.as_str()))
        .collect()
}

/// The bytes one read of `f` takes.
pub fn file_read_bytes(f: &SeasonFile) -> i64 {
    let d = f.file.duration_ms.unwrap_or(0);
    let window: i64 = detect::windows(d).iter().map(|w| w.len_ms).sum();
    scope::read_bytes(f.file.size, d, window)
}

/// Groups season files by season, keeping their order.
pub fn by_season(files: &[SeasonFile]) -> BTreeMap<&str, Vec<&SeasonFile>> {
    let mut out: BTreeMap<&str, Vec<&SeasonFile>> = BTreeMap::new();
    for f in files {
        out.entry(f.season_id.as_str()).or_default().push(f);
    }
    out
}

/// The digest of what a comparison of `files` would read: each file id with
/// its content key.
pub fn season_input<'a>(files: impl IntoIterator<Item = &'a SeasonFile>) -> String {
    let mut parts: Vec<String> = files
        .into_iter()
        .map(|f| format!("{}={}", f.file.file_id, f.content_key()))
        .collect();
    parts.sort();
    let digest = sha2::Sha256::digest(parts.join("\n").as_bytes());
    hex::encode(&digest[..16])
}

/// Plans one library. Only seasons with a file in scope (`rules.scope`) take
/// part, and all of their files are read, since an episode is compared with
/// its season; with community data, only the files [`season_need`] gives.
/// Every such file `done` says has no features is read: urgently when
/// its season has a file added in the last [`NEW_WINDOW_MS`] and
/// `rules.new_anytime` is on, otherwise when the quiet hours allow, up to
/// `rules.budget_left` bytes (the read that crosses it still runs). A season
/// with nothing to read is compared when the digest of its readable files
/// differs from its last run (`runs`, by season id).
pub fn plan(
    files: &[SeasonFile],
    done: impl Fn(&SeasonFile) -> bool,
    readable: impl Fn(&SeasonFile) -> bool,
    runs: &HashMap<String, String>,
    rules: &Rules,
) -> Plan {
    let mut out = Plan::default();
    let wanted = |f: &SeasonFile| rules.scope.wants(&f.library_id, &f.series_id, f.added_at);
    let mut spent = 0i64;
    for (season, eps) in by_season(files) {
        if !eps.iter().any(|f| wanted(f)) {
            continue;
        }
        let missing: Vec<&SeasonFile> = season_need(season, &eps, &rules.trust)
            .into_iter()
            .filter(|f| !done(f))
            .collect();
        if !missing.is_empty() {
            let fresh = rules.new_anytime
                && eps
                    .iter()
                    .any(|f| wanted(f) && f.added_at >= rules.now - NEW_WINDOW_MS);
            if fresh {
                out.urgent.extend(missing.into_iter().cloned());
                continue;
            }
            for f in missing {
                match rules.budget_left {
                    Some(left) if spent >= left => out.held += 1,
                    _ => {
                        spent += file_read_bytes(f);
                        out.extract.push(f.clone());
                    }
                }
            }
            continue;
        }
        let input = season_input(eps.iter().copied().filter(|f| readable(f)));
        if runs.get(season) != Some(&input) {
            out.compare.push(season.to_string());
        }
    }
    out
}

/// Detects segments in one season. One file per episode takes part in the
/// comparison (the first); each further version of an episode is compared in
/// its place in a second pass, so two copies of one episode never match each
/// other. Returns the candidates per file id.
pub fn compare(
    files: &[(&SeasonFile, FileFeatures)],
    params: &detect::Params,
) -> Vec<(String, Vec<super::Candidate>)> {
    let mut main: Vec<usize> = Vec::new();
    let mut extra: Vec<usize> = Vec::new();
    for (i, (f, _)) in files.iter().enumerate() {
        let taken = main.iter().any(|&j| files[j].0.episode_id == f.episode_id);
        if taken {
            extra.push(i);
        } else {
            main.push(i);
        }
    }
    let refs: Vec<&FileFeatures> = main.iter().map(|&i| &files[i].1).collect();
    let mut out: Vec<(String, Vec<super::Candidate>)> = main
        .iter()
        .zip(detect::detect(&refs, params))
        .map(|(&i, c)| (files[i].0.file.file_id.clone(), c))
        .collect();
    for i in extra {
        let Some(slot) = main
            .iter()
            .position(|&j| files[j].0.episode_id == files[i].0.episode_id)
        else {
            continue;
        };
        let mut refs = refs.clone();
        refs[slot] = &files[i].1;
        if let Some(c) = detect::detect(&refs, params).into_iter().nth(slot) {
            out.push((files[i].0.file.file_id.clone(), c));
        }
    }
    out
}

/// How many [`Tasks::frames`] reads run at once; more wait.
const MAX_STRIPS: usize = 2;

/// Runs detection on the task scheduler. [`register`] returns it.
pub struct Tasks {
    db: Db,
    sched: Arc<Scheduler>,
    cfg: Config,
    /// Strips read at the same time for admins who set times by hand.
    readers: tokio::sync::Semaphore,
}

impl std::fmt::Debug for Tasks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("segments::Tasks").finish_non_exhaustive()
    }
}

fn failure(context: &str) -> impl Fn(moss_platform::db::Error) -> TaskFailure + '_ {
    move |e| TaskFailure::plain(format!("{context}: {e}"))
}

/// Adds the detection kinds to `scheduler`. Call it before the scheduler
/// runs.
pub fn register(scheduler: &Arc<Scheduler>, db: Db, cfg: Config) -> tasks::Result<Arc<Tasks>> {
    let t = Arc::new(Tasks {
        db,
        sched: Arc::clone(scheduler),
        cfg,
        readers: tokio::sync::Semaphore::new(MAX_STRIPS),
    });
    let me = Arc::clone(&t);
    scheduler.register(Kind {
        preemptible: true,
        ..Kind::new(KIND_PLAN, move |task, rt| {
            let me = Arc::clone(&me);
            Box::pin(async move { me.run_plan(task, rt).await })
        })
    })?;
    let me = Arc::clone(&t);
    scheduler.register(Kind {
        lanes: vec![
            tasks::LANE_DISK.to_string(),
            tasks::LANE_SEGMENTS.to_string(),
        ],
        preemptible: true,
        max_attempts: 2,
        timeout: EXTRACT_TIMEOUT,
        ..Kind::new(KIND_EXTRACT, move |task, rt| {
            let me = Arc::clone(&me);
            Box::pin(async move { me.run_extract(task, rt).await })
        })
    })?;
    let me = Arc::clone(&t);
    scheduler.register(Kind {
        lanes: vec![
            tasks::LANE_DISK.to_string(),
            tasks::LANE_SEGMENTS_NOW.to_string(),
        ],
        preemptible: true,
        max_attempts: 2,
        timeout: EXTRACT_TIMEOUT,
        ..Kind::new(KIND_EXTRACT_NOW, move |task, rt| {
            let me = Arc::clone(&me);
            Box::pin(async move { me.run_extract(task, rt).await })
        })
    })?;
    let me = Arc::clone(&t);
    scheduler.register(Kind {
        preemptible: true,
        ..Kind::new(KIND_PLAN_NOW, move |task, rt| {
            let me = Arc::clone(&me);
            Box::pin(async move { me.run_plan_now(task, rt).await })
        })
    })?;
    let me = Arc::clone(&t);
    scheduler.register(Kind {
        lanes: vec![tasks::LANE_CPU.to_string()],
        preemptible: true,
        timeout: COMPARE_TIMEOUT,
        ..Kind::new(KIND_COMPARE, move |task, rt| {
            let me = Arc::clone(&me);
            Box::pin(async move { me.run_compare(task, rt).await })
        })
    })?;
    let me = Arc::clone(&t);
    scheduler.register(Kind {
        lanes: vec![tasks::LANE_CPU.to_string()],
        preemptible: true,
        timeout: COMPARE_TIMEOUT,
        ..Kind::new(KIND_COMPARE_MOVIE, move |task, rt| {
            let me = Arc::clone(&me);
            Box::pin(async move { me.run_compare_movie(task, rt).await })
        })
    })?;
    Ok(t)
}

fn compare_task(season_id: &str) -> NewTask {
    NewTask::new(KIND_COMPARE, season_id)
}

fn extract_task(f: &SeasonFile, urgent: bool) -> NewTask {
    let payload = ExtractPayload {
        file_id: f.file.file_id.clone(),
        content_key: f.content_key(),
        season_id: f.season_id.clone(),
        library_id: f.library_id.clone(),
        bytes: file_read_bytes(f),
        movie: false,
        late: false,
    };
    NewTask {
        payload: serde_json::to_value(&payload).ok(),
        ..NewTask::new(
            if urgent {
                KIND_EXTRACT_NOW
            } else {
                KIND_EXTRACT
            },
            &format!("{}:{}", payload.file_id, payload.content_key),
        )
    }
}

fn movie_extract_task(f: &store::MovieEntry, urgent: bool) -> NewTask {
    let payload = ExtractPayload {
        file_id: f.file.file_id.clone(),
        content_key: f.content_key(),
        season_id: String::new(),
        library_id: f.library_id.clone(),
        bytes: movie_read_bytes(f),
        movie: true,
        late: false,
    };
    NewTask {
        payload: serde_json::to_value(&payload).ok(),
        ..NewTask::new(
            if urgent {
                KIND_EXTRACT_NOW
            } else {
                KIND_EXTRACT
            },
            &format!("{}:{}:movie", payload.file_id, payload.content_key),
        )
    }
}

fn compare_movie_task(file_id: &str) -> NewTask {
    NewTask::new(KIND_COMPARE_MOVIE, file_id)
}

/// What "detect now" runs on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
pub enum Target {
    Series(String),
    Season(String),
    /// Every file of a movie.
    Movie(String),
    /// One video file: its season, or itself for a movie file.
    File(String),
}

impl Target {
    /// The id of the series, season, movie or file.
    pub fn id(&self) -> &str {
        match self {
            Target::Series(id) | Target::Season(id) | Target::Movie(id) | Target::File(id) => id,
        }
    }

    /// The job and task key.
    pub fn key(&self) -> String {
        match self {
            Target::Series(id) => format!("series:{id}"),
            Target::Season(id) => format!("season:{id}"),
            Target::Movie(id) => format!("movie:{id}"),
            Target::File(id) => format!("file:{id}"),
        }
    }
}

impl Tasks {
    /// A strip of `count` pictures of `window` of the file at `path`, for the
    /// times editor. It is read while the caller waits and stops when the
    /// caller goes away.
    pub async fn frames(
        &self,
        path: &std::path::Path,
        window: detect::Window,
        count: u32,
    ) -> Result<Vec<u8>, extract::Error> {
        // The semaphore is never closed.
        let _turn = self.readers.acquire().await.ok();
        detect::frames::read(&self.cfg.ffmpeg, path, window, count).await
    }

    /// Starts (or joins) the detection job of a library with a plan task.
    pub async fn start_library(
        &self,
        library_id: &str,
        priority: Priority,
        created_by: &str,
    ) -> tasks::Result<(tasks::Job, bool)> {
        self.sched
            .start_job(
                &JobSpec {
                    kind: JOB_KIND.to_string(),
                    key: library_id.to_string(),
                    subject: None,
                    priority,
                    created_by: created_by.to_string(),
                    params: None,
                },
                vec![NewTask::new(KIND_PLAN, library_id)],
            )
            .await
    }

    /// Starts (or joins) a "detect now" job for `target`, named by `subject`
    /// (the target in words, see [`super::store::subject`]). The caller checks
    /// that the target exists.
    pub async fn detect_now(
        &self,
        target: &Target,
        subject: Option<String>,
        created_by: &str,
    ) -> tasks::Result<(tasks::Job, bool)> {
        let key = target.key();
        self.sched
            .start_job(
                &JobSpec {
                    kind: JOB_KIND_NOW.to_string(),
                    key: key.clone(),
                    subject,
                    priority: Priority::Requested,
                    created_by: created_by.to_string(),
                    params: serde_json::to_value(target).ok(),
                },
                vec![NewTask {
                    payload: serde_json::to_value(target).ok(),
                    ..NewTask::new(KIND_PLAN_NOW, &key)
                }],
            )
            .await
    }

    /// The server's time zone (budget days).
    pub fn zone(&self) -> chrono_tz::Tz {
        self.cfg.zone.get()
    }

    /// Starts a plan for every shows and movies library.
    pub async fn start_all(&self, priority: Priority) -> Result<usize, String> {
        let libs = store::segment_libraries(&self.db)
            .await
            .map_err(|e| format!("segments: {e}"))?;
        for (id, _) in &libs {
            self.start_library(id, priority, "")
                .await
                .map_err(|e| format!("segments: start {id}: {e}"))?;
        }
        Ok(libs.len())
    }

    /// "Run now": starts every library's job at `requested` for `user`, or
    /// raises the active ones.
    async fn start_all_for(
        &self,
        user: &str,
    ) -> Result<moss_jobs::schedules::Started, moss_jobs::schedules::RunError> {
        use moss_jobs::schedules::RunError;
        let libs = store::segment_libraries(&self.db)
            .await
            .map_err(RunError::failed)?;
        let mut started = Vec::new();
        for (id, _) in &libs {
            let job = self
                .start_library(id, Priority::Requested, user)
                .await
                .map_err(RunError::failed)?;
            started.push(job);
        }
        Ok(started)
    }

    /// Plans every shows and movies library at once and then on `schedule`
    /// (every 6 hours when it plans none), on the Schedules page as
    /// `segments.detect`. A library whose scan finished is planned when
    /// `scanned` is notified (the scanner's after-scan hook). Runs on
    /// `background` until it is cancelled.
    pub fn start_timed(
        self: Arc<Self>,
        schedule: Arc<moss_platform::schedule::Live>,
        scanned: Arc<tokio::sync::Notify>,
        schedules: Arc<moss_jobs::schedules::Registry>,
        background: &moss_platform::background::Background,
    ) {
        {
            let tasks = Arc::clone(&self);
            schedules.set_runner(
                "segments.detect",
                Arc::new(move |user| {
                    let tasks = Arc::clone(&tasks);
                    Box::pin(async move { tasks.start_all_for(&user).await })
                }),
            );
        }
        let scans = Arc::new(tokio::sync::Mutex::new(HashMap::new()));
        let timed = Arc::clone(&self);
        let seen = Arc::clone(&scans);
        Timer::new(
            "segments.detect",
            When::Live {
                live: schedule,
                fallback: Duration(6 * moss_platform::timestamp::HOUR.0).std(),
            },
        )
        .first(First::Now)
        .spawn(background, Some(schedules), move |_| {
            let tasks = Arc::clone(&timed);
            let seen = Arc::clone(&seen);
            async move {
                let mut scans = seen.lock().await;
                if let Ok(finished) = tasks.finished_scans().await {
                    *scans = finished;
                }
                if let Err(e) = tasks.start_all(Priority::Background).await {
                    tracing::warn!(error = %e, "segments: plan pass");
                }
            }
        });
        let cancel = background.token();
        background.spawn("segments.after_scan", async move {
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = scanned.notified() => {}
                }
                if let Err(e) = self.after_scans(&mut *scans.lock().await).await {
                    tracing::warn!(error = %e, "segments: scan hand-off");
                }
            }
        });
    }

    /// When each shows and movies library's latest scan finished (0 when it
    /// never did). A scan sets it before the after-scan hook fires.
    async fn finished_scans(&self) -> Result<HashMap<String, i64>, String> {
        store::segment_library_scans(&self.db)
            .await
            .map_err(|e| format!("segments: {e}"))
    }

    /// The scan hand-off: plans each library whose scan finished since
    /// `seen` (by library id) was taken, and updates `seen`. A library absent
    /// from `seen` is only recorded.
    pub(crate) async fn after_scans(&self, seen: &mut HashMap<String, i64>) -> Result<(), String> {
        let now = self.finished_scans().await?;
        for (id, at) in &now {
            let before = seen.get(id).copied();
            if matches!(before, Some(b) if *at > b) {
                self.start_library(id, Priority::Normal, "")
                    .await
                    .map_err(|e| format!("segments: start {id}: {e}"))?;
            }
        }
        *seen = now;
        Ok(())
    }

    fn done(&self, f: &SeasonFile) -> bool {
        let key = f.content_key();
        self.cfg.cache.has(&key) || self.cfg.cache.failed_recently(&key)
    }

    async fn rules(&self, library_id: &str) -> Result<Rules, TaskFailure> {
        let scope = scope::load(&self.db)
            .await
            .map_err(failure("segments: plan"))?;
        let now = Timestamp::now();
        let budget_left = match scope.library(library_id).budget_bytes {
            None => None,
            Some(budget) => {
                let day = scope::today(self.cfg.zone.get(), now);
                let read = scope::bytes_read(&self.db, library_id, &day)
                    .await
                    .map_err(failure("segments: plan"))?;
                Some((budget - read).max(0))
            }
        };
        Ok(Rules {
            scope,
            now: now.0,
            new_anytime: self.cfg.new_anytime,
            budget_left,
            trust: Trust::default(),
        })
    }

    /// The [`Trust`] of episode files; empty unless
    /// [`Config::trust_community`] is on. `all` loads every file's
    /// candidates at once (a library plan); otherwise each file's are read
    /// (one season).
    async fn trust_of(&self, files: &[SeasonFile], all: bool) -> Result<Trust, TaskFailure> {
        if !self.cfg.trust_community {
            return Ok(Trust::default());
        }
        let fail = failure("segments: trust");
        let cands = if all {
            store::trust_candidates(&self.db).await.map_err(&fail)?
        } else {
            let mut out = HashMap::new();
            for f in files {
                let c = store::candidates(&self.db, &f.file.file_id)
                    .await
                    .map_err(&fail)?;
                out.insert(f.file.file_id.clone(), c);
            }
            out
        };
        Ok(season_trust(files, &cands))
    }

    /// The files of `files` (id, content key, duration) whose current
    /// community candidates cover `kinds`; empty unless
    /// [`Config::trust_community`] is on.
    async fn covered(
        &self,
        files: Vec<(String, String, Option<i64>)>,
        kinds: &[super::Kind],
    ) -> Result<HashSet<String>, TaskFailure> {
        if !self.cfg.trust_community {
            return Ok(HashSet::new());
        }
        let all = store::trust_candidates(&self.db)
            .await
            .map_err(failure("segments: plan"))?;
        Ok(files
            .into_iter()
            .filter(|(id, key, duration)| {
                let Some(d) = duration.filter(|d| *d > 0) else {
                    return false;
                };
                let cands: Vec<super::Candidate> = all
                    .get(id)
                    .into_iter()
                    .flatten()
                    .filter(|c| &c.content_key == key)
                    .map(|c| c.candidate.clone())
                    .collect();
                super::check::community_covers(&cands, d, kinds)
            })
            .map(|(id, _, _)| id)
            .collect())
    }

    /// The current credits model's feature key for a movie file.
    fn movie_key_of(&self, f: &store::MovieEntry) -> Option<String> {
        let scorer = self.cfg.scorer.as_ref()?;
        Some(movie_key(&f.content_key(), scorer.id()))
    }

    async fn run_plan(&self, task: Task, rt: Runtime) -> Result<(), TaskFailure> {
        let kind = store::library_kind(&self.db, &task.key)
            .await
            .map_err(failure("segments: plan"))?;
        if kind.as_deref() == Some(moss_catalog::KIND_MOVIES) {
            return self.run_plan_movies(task, rt).await;
        }
        let mut rules = self.rules(&task.key).await?;
        let files = store::library_season_files(&self.db, &task.key)
            .await
            .map_err(failure("segments: plan"))?;
        rules.trust = self.trust_of(&files, true).await?;
        let mut runs = HashMap::new();
        for season in by_season(&files).keys() {
            if let Some(input) = store::season_run(&self.db, season)
                .await
                .map_err(failure("segments: plan"))?
            {
                runs.insert(season.to_string(), input);
            }
        }
        let cache = self.cfg.cache.clone();
        let p = tokio::task::spawn_blocking({
            move || {
                plan(
                    &files,
                    |f| {
                        let key = f.content_key();
                        cache.has(&key) || cache.failed_recently(&key)
                    },
                    |f| cache.has(&f.content_key()),
                    &runs,
                    &rules,
                )
            }
        })
        .await
        .map_err(|e| TaskFailure::plain(format!("segments: plan: {e}")))?;
        rt.log(
            tasks::Level::Info,
            "segments: planned",
            vec![
                ("extract", p.extract.len().into()),
                ("urgent", p.urgent.len().into()),
                ("compare", p.compare.len().into()),
                ("held", p.held.into()),
            ],
        );
        let mut next: Vec<NewTask> = p.urgent.iter().map(|f| extract_task(f, true)).collect();
        next.extend(p.extract.iter().map(|f| extract_task(f, false)));
        next.extend(p.compare.iter().map(|s| compare_task(s)));
        if next.is_empty() {
            return Ok(());
        }
        rt.enqueue(next)
            .await
            .map_err(|e| TaskFailure::plain(format!("segments: plan: {e}")))
    }

    async fn run_plan_movies(&self, task: Task, rt: Runtime) -> Result<(), TaskFailure> {
        let Some(scorer) = self.cfg.scorer.clone() else {
            rt.log(
                tasks::Level::Info,
                "segments: no credits model, movies are not read",
                vec![],
            );
            return Ok(());
        };
        let mut rules = self.rules(&task.key).await?;
        let fail = failure("segments: plan");
        let files = store::library_movie_files(&self.db, &task.key)
            .await
            .map_err(&fail)?;
        rules.trust.covered = self
            .covered(
                files
                    .iter()
                    .map(|f| (f.file.file_id.clone(), f.content_key(), f.file.duration_ms))
                    .collect(),
                &[super::Kind::Credits],
            )
            .await?;
        let runs = store::library_file_runs(&self.db, &task.key)
            .await
            .map_err(&fail)?;
        let cache = self.cfg.cache.clone();
        let p = tokio::task::spawn_blocking(move || {
            plan_movies(
                &files,
                |f| movie_key(&f.content_key(), scorer.id()),
                |k| cache.has(k) || cache.failed_recently(k),
                &runs,
                &rules,
            )
        })
        .await
        .map_err(|e| TaskFailure::plain(format!("segments: plan: {e}")))?;
        rt.log(
            tasks::Level::Info,
            "segments: planned movies",
            vec![
                ("extract", p.extract.len().into()),
                ("urgent", p.urgent.len().into()),
                ("compare", p.compare.len().into()),
                ("held", p.held.into()),
            ],
        );
        let mut next: Vec<NewTask> = p
            .urgent
            .iter()
            .map(|f| movie_extract_task(f, true))
            .collect();
        next.extend(p.extract.iter().map(|f| movie_extract_task(f, false)));
        next.extend(p.compare.iter().map(|id| compare_movie_task(id)));
        if next.is_empty() {
            return Ok(());
        }
        rt.enqueue(next)
            .await
            .map_err(|e| TaskFailure::plain(format!("segments: plan: {e}")))
    }

    /// "Detect now" on movie files: reads each one with no features for the
    /// current model, and detects the others again.
    fn plan_now_movies(&self, files: &[store::MovieEntry], next: &mut Vec<NewTask>) -> usize {
        let mut reads = 0;
        for f in files {
            let Some(key) = self.movie_key_of(f) else {
                continue;
            };
            if self.cfg.cache.has(&key) {
                next.push(compare_movie_task(&f.file.file_id));
            } else {
                reads += 1;
                next.push(movie_extract_task(f, true));
            }
        }
        reads
    }

    async fn run_plan_now(&self, task: Task, rt: Runtime) -> Result<(), TaskFailure> {
        let target: Target = task
            .payload
            .as_ref()
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .ok_or_else(|| TaskFailure::permanent("segments: detect now: bad payload"))?;
        let fail = failure("segments: detect now");
        let mut next = Vec::new();
        let movies = match &target {
            Target::Movie(id) => store::movie_files_of(&self.db, id).await.map_err(&fail)?,
            Target::File(id) => store::movie_file_of(&self.db, id)
                .await
                .map_err(&fail)?
                .into_iter()
                .collect(),
            _ => Vec::new(),
        };
        if !movies.is_empty() {
            if self.cfg.scorer.is_none() {
                rt.log(
                    tasks::Level::Info,
                    "segments: no credits model, movies are not read",
                    vec![],
                );
                return Ok(());
            }
            let reads = self.plan_now_movies(&movies, &mut next);
            rt.log(
                tasks::Level::Info,
                "segments: detect now planned",
                vec![
                    ("movies", movies.len().into()),
                    ("extract", reads.into()),
                    ("compare", (movies.len() - reads).into()),
                ],
            );
            return rt
                .enqueue(next)
                .await
                .map_err(|e| TaskFailure::plain(format!("segments: detect now: {e}")));
        }
        let seasons: Vec<String> = match &target {
            Target::Movie(_) => Vec::new(),
            Target::Season(id) => vec![id.clone()],
            Target::Series(id) => {
                let files = store::series_season_files(&self.db, id)
                    .await
                    .map_err(&fail)?;
                by_season(&files).keys().map(|s| s.to_string()).collect()
            }
            Target::File(id) => store::season_file_of(&self.db, id)
                .await
                .map_err(&fail)?
                .map(|f| vec![f.season_id])
                .unwrap_or_default(),
        };
        let (mut reads, mut compares) = (0usize, 0usize);
        for season in &seasons {
            let files = store::season_files(&self.db, season).await.map_err(&fail)?;
            let missing: Vec<&SeasonFile> = files
                .iter()
                .filter(|f| !self.cfg.cache.has(&f.content_key()))
                .collect();
            if missing.is_empty() {
                compares += 1;
                next.push(compare_task(season));
            } else {
                reads += missing.len();
                next.extend(missing.into_iter().map(|f| extract_task(f, true)));
            }
        }
        rt.log(
            tasks::Level::Info,
            "segments: detect now planned",
            vec![
                ("seasons", seasons.len().into()),
                ("extract", reads.into()),
                ("compare", compares.into()),
            ],
        );
        if next.is_empty() {
            return Ok(());
        }
        rt.enqueue(next)
            .await
            .map_err(|e| TaskFailure::plain(format!("segments: detect now: {e}")))
    }

    async fn run_extract(&self, task: Task, rt: Runtime) -> Result<(), TaskFailure> {
        let payload: ExtractPayload = task
            .payload
            .as_ref()
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .ok_or_else(|| TaskFailure::permanent("segments: extract: bad payload"))?;
        let Some(info) = store::file(&self.db, &payload.file_id)
            .await
            .map_err(failure("segments: extract"))?
        else {
            return Ok(());
        };
        let (Some(duration), Some(key)) = (info.duration_ms, info.content_key()) else {
            return Ok(());
        };
        if key != payload.content_key {
            return Ok(());
        }
        // A movie read is stored under its model's key, a late window under
        // its own.
        let key = if payload.movie {
            let Some(scorer) = &self.cfg.scorer else {
                return Ok(());
            };
            movie_key(&key, scorer.id())
        } else if payload.late {
            late_key(&key)
        } else {
            key
        };
        let day = scope::today(self.cfg.zone.get(), Timestamp::now());
        if task.kind == KIND_EXTRACT && !payload.library_id.is_empty() {
            // The budget may have been spent since the plan: wait for the
            // next plan pass.
            let budget = scope::load(&self.db)
                .await
                .map_err(failure("segments: extract"))?
                .library(&payload.library_id)
                .budget_bytes;
            if let Some(budget) = budget {
                let read = scope::bytes_read(&self.db, &payload.library_id, &day)
                    .await
                    .map_err(failure("segments: extract"))?;
                if read >= budget {
                    rt.log(
                        tasks::Level::Info,
                        "segments: daily read budget reached",
                        vec![("file", payload.file_id.clone().into())],
                    );
                    return Ok(());
                }
            }
        }
        if rt.cancel_token().is_cancelled() {
            return Err(TaskFailure::plain("segments: extract: canceled"));
        }
        let subs = if payload.late {
            None
        } else {
            store::media_info(&self.db, &payload.file_id)
                .await
                .map_err(failure("segments: extract"))?
                .and_then(|m| detect::subs::pick_track(&m))
        };
        let path = PathBuf::from(&info.path);
        let cancel = rt.cancel_token();
        let got = if payload.movie {
            ensure_movie_features(&self.cfg, &path, &key, duration, subs, &cancel).await
        } else if payload.late {
            ensure_late_features(&self.cfg, &path, &key, duration, &cancel).await
        } else {
            ensure_features(&self.cfg, &path, &key, duration, subs, &cancel).await
        };
        if !payload.library_id.is_empty() && matches!(got, Ok(true)) {
            scope::add_bytes_read(&self.db, &payload.library_id, &day, payload.bytes)
                .await
                .map_err(failure("segments: extract"))?;
        }
        match got {
            Ok(_) => {}
            Err(extract::Error::Ffmpeg(msg)) => {
                // The file itself is the problem: do not read it again for a while.
                let _ = self.cfg.cache.mark_failed(&key, &msg);
                return Err(TaskFailure::permanent(format!(
                    "segments: extract {}: {msg}",
                    info.path
                )));
            }
            Err(e) => {
                return Err(TaskFailure::plain(format!(
                    "segments: extract {}: {e}",
                    info.path
                )))
            }
        }
        if payload.movie {
            return rt
                .enqueue(vec![compare_movie_task(&payload.file_id)])
                .await
                .map_err(|e| TaskFailure::plain(format!("segments: extract: {e}")));
        }
        if payload.late {
            return rt
                .enqueue(vec![compare_task(&payload.season_id)])
                .await
                .map_err(|e| TaskFailure::plain(format!("segments: extract: {e}")));
        }
        // Compare the season once its last missing file is stored, or once
        // the files the plan needs are (the community check's sample): this
        // file is one of them and none is missing.
        let season = store::season_files(&self.db, &payload.season_id)
            .await
            .map_err(failure("segments: extract"))?;
        let all_done = season.iter().all(|f| self.done(f));
        let need_done = !all_done && {
            let trust = self.trust_of(&season, false).await?;
            let eps: Vec<&SeasonFile> = season.iter().collect();
            let need = season_need(&payload.season_id, &eps, &trust);
            need.iter().any(|f| f.file.file_id == payload.file_id)
                && need.iter().all(|f| self.done(f))
        };
        if all_done || need_done {
            rt.enqueue(vec![compare_task(&payload.season_id)])
                .await
                .map_err(|e| TaskFailure::plain(format!("segments: extract: {e}")))?;
        }
        Ok(())
    }

    async fn run_compare_movie(&self, task: Task, rt: Runtime) -> Result<(), TaskFailure> {
        let fail = failure("segments: compare movie");
        let Some(f) = store::movie_file_of(&self.db, &task.key)
            .await
            .map_err(&fail)?
        else {
            return Ok(());
        };
        let Some(key) = self.movie_key_of(&f) else {
            return Ok(());
        };
        let cfg = self.cfg.clone();
        let k = key.clone();
        let found = tokio::task::spawn_blocking(move || {
            cfg.cache.load(&k).map(|mut ff| {
                ff.dialogue = cfg.cache.load_cues(&k);
                detect::detect_movie(&ff, &cfg.params)
            })
        })
        .await
        .map_err(|e| TaskFailure::plain(format!("segments: compare movie: {e}")))?;
        let Some(cands) = found else {
            return Ok(());
        };
        store::replace_candidates(
            &self.db,
            &f.file.file_id,
            &f.content_key(),
            Source::Visual,
            &cands,
        )
        .await
        .map_err(&fail)?;
        let segments = store::resolve_file(&self.db, &f.file.file_id)
            .await
            .map_err(&fail)?
            .len();
        store::set_file_run(&self.db, &f.file.file_id, &key)
            .await
            .map_err(&fail)?;
        rt.log(
            tasks::Level::Info,
            "segments: detected movie",
            vec![("segments", segments.into())],
        );
        add_found(&rt, &[segments]).await;
        Ok(())
    }

    async fn run_compare(&self, task: Task, rt: Runtime) -> Result<(), TaskFailure> {
        let season = store::season_files(&self.db, &task.key)
            .await
            .map_err(failure("segments: compare"))?;
        let cfg = self.cfg.clone();
        let files = season.clone();
        let (input, found) = tokio::task::spawn_blocking(move || {
            let loaded: Vec<(&SeasonFile, FileFeatures)> = files
                .iter()
                .filter_map(|f| {
                    let mut ff = cfg.cache.load(&f.content_key())?;
                    ff.late = cfg.cache.load(&late_key(&f.content_key())).map(|l| l.intro);
                    ff.dialogue = cfg.cache.load_cues(&f.content_key());
                    Some((f, ff))
                })
                .collect();
            let input = season_input(loaded.iter().map(|(f, _)| *f));
            let keys: HashMap<String, String> = loaded
                .iter()
                .map(|(f, _)| (f.file.file_id.clone(), f.content_key()))
                .collect();
            let found: Vec<(String, String, Vec<super::Candidate>)> = compare(&loaded, &cfg.params)
                .into_iter()
                .map(|(id, c)| {
                    let key = keys.get(&id).cloned().unwrap_or_default();
                    (id, key, c)
                })
                .collect();
            (input, found)
        })
        .await
        .map_err(|e| TaskFailure::plain(format!("segments: compare: {e}")))?;
        let mut segments = 0;
        let mut per_file = Vec::with_capacity(found.len());
        for (file_id, key, cands) in &found {
            for source in [Source::Fingerprint, Source::Visual] {
                let mine: Vec<super::Candidate> = cands
                    .iter()
                    .filter(|c| c.source == source)
                    .cloned()
                    .collect();
                store::replace_candidates(&self.db, file_id, key, source, &mine)
                    .await
                    .map_err(failure("segments: compare"))?;
            }
            let resolved = store::resolve_file(&self.db, file_id)
                .await
                .map_err(failure("segments: compare"))?
                .len();
            per_file.push(resolved);
            segments += resolved;
        }
        store::set_season_run(&self.db, &task.key, &input)
            .await
            .map_err(failure("segments: compare"))?;
        let cands: Vec<Vec<super::Candidate>> = found.iter().map(|(_, _, c)| c.clone()).collect();
        let now = Timestamp::now().0;
        let urgent = task.priority >= Priority::Requested
            || (self.cfg.new_anytime && season.iter().any(|f| f.added_at >= now - NEW_WINDOW_MS));
        // The community check: when detection disagrees with the community
        // intros of the sample, the season is read whole.
        let rest: Vec<NewTask> = {
            let trust = self.trust_of(&season, false).await?;
            if trust.distrusted.contains(&task.key) {
                let eps: Vec<&SeasonFile> = season.iter().collect();
                season_need(&task.key, &eps, &trust)
                    .into_iter()
                    .filter(|f| !self.done(f))
                    .map(|f| extract_task(f, urgent))
                    .collect()
            } else {
                Vec::new()
            }
        };
        if !rest.is_empty() {
            rt.log(
                tasks::Level::Info,
                "segments: community intros disagree with detection, reading the whole season",
                vec![("files", rest.len().into())],
            );
            rt.enqueue(rest)
                .await
                .map_err(|e| TaskFailure::plain(format!("segments: compare: {e}")))?;
        }
        let late: Vec<NewTask> = {
            detect::wants_late(&cands)
                .into_iter()
                .filter_map(|i| season.iter().find(|f| f.file.file_id == found[i].0))
                .filter(|f| {
                    let k = late_key(&f.content_key());
                    detect::late_window(f.file.duration_ms.unwrap_or(0)).is_some()
                        && !self.cfg.cache.has(&k)
                        && !self.cfg.cache.failed_recently(&k)
                })
                .map(|f| late_task(f, urgent))
                .collect()
        };
        if !late.is_empty() {
            rt.log(
                tasks::Level::Info,
                "segments: reading late intro windows",
                vec![("files", late.len().into())],
            );
            rt.enqueue(late)
                .await
                .map_err(|e| TaskFailure::plain(format!("segments: compare: {e}")))?;
        }
        rt.log(
            tasks::Level::Info,
            "segments: compared season",
            vec![("files", found.len().into()), ("segments", segments.into())],
        );
        add_found(&rt, &per_file).await;
        Ok(())
    }
}

/// The decode detection uses for the transcode settings: hardware only when
/// hardware decode is `on` and the backend is one ffmpeg can decode with
/// (`nvenc` decodes with `cuda`). The device is passed for `vaapi` only; the
/// other backends find their own.
pub fn decode_for(hwaccel: &str, device: &str, hw_decode: &str) -> extract::Decode {
    if hw_decode.trim() != "on" {
        return extract::Decode::default();
    }
    let name = match hwaccel.trim() {
        "videotoolbox" => "videotoolbox",
        "qsv" => "qsv",
        "vaapi" => "vaapi",
        "nvenc" => "cuda",
        _ => return extract::Decode::default(),
    };
    let device = device.trim();
    extract::Decode {
        hwaccel: Some(name.to_string()),
        device: (name == "vaapi" && !device.is_empty()).then(|| device.to_string()),
    }
}

/// Reads one file's windows and stores the features, unless features for
/// `content_key` are stored already, with the dialogue cues of subtitle
/// track `subs` ([`detect::subs`]). Returns whether it read the file.
/// `cancel` stops the read ([`extract::extract`]).
pub async fn ensure_features(
    cfg: &Config,
    path: &std::path::Path,
    content_key: &str,
    duration_ms: i64,
    subs: Option<usize>,
    cancel: &CancellationToken,
) -> Result<bool, extract::Error> {
    if cfg.cache.has(content_key) {
        return Ok(false);
    }
    let ws = detect::windows(duration_ms);
    let (mut got, cues) = extract::extract_with_subs(
        &cfg.ffmpeg,
        path,
        &ws,
        &cfg.decode,
        cfg.scorer.clone(),
        subs,
        cancel,
    )
    .await?;
    if let Some(cues) = cues {
        cfg.cache.save_cues(content_key, &cues)?;
    }
    let (Some(end), Some(intro)) = (got.pop(), got.pop()) else {
        return Err(extract::Error::Ffmpeg("no windows read".to_string()));
    };
    let features = FileFeatures {
        duration_ms,
        intro,
        end,
        late: None,
        dialogue: None,
    };
    cfg.cache.save(content_key, &features)?;
    Ok(true)
}

/// Reads one movie file's end window, scored by [`Config::scorer`], and
/// stores the features under `key` ([`movie_key`]), unless they are stored
/// already. Returns whether it read the file. `cancel` stops the read.
pub async fn ensure_movie_features(
    cfg: &Config,
    path: &std::path::Path,
    key: &str,
    duration_ms: i64,
    subs: Option<usize>,
    cancel: &CancellationToken,
) -> Result<bool, extract::Error> {
    if cfg.cache.has(key) {
        return Ok(false);
    }
    let Some(scorer) = cfg.scorer.clone() else {
        return Ok(false);
    };
    let w = detect::movie_window(duration_ms);
    let (mut got, cues) = extract::extract_with_subs(
        &cfg.ffmpeg,
        path,
        &[w],
        &cfg.decode,
        Some(scorer),
        subs,
        cancel,
    )
    .await?;
    if let Some(cues) = cues {
        cfg.cache.save_cues(key, &cues)?;
    }
    let Some(end) = got.pop() else {
        return Err(extract::Error::Ffmpeg("no windows read".to_string()));
    };
    cfg.cache
        .save(key, &detect::movie_features(duration_ms, end))?;
    Ok(true)
}

/// Reads one file's late intro window ([`detect::late_window`]) and stores
/// it under `key` ([`late_key`]), unless it is stored already or the file
/// has no room for one. Returns whether it read the file. `cancel` stops
/// the read.
pub async fn ensure_late_features(
    cfg: &Config,
    path: &std::path::Path,
    key: &str,
    duration_ms: i64,
    cancel: &CancellationToken,
) -> Result<bool, extract::Error> {
    if cfg.cache.has(key) {
        return Ok(false);
    }
    let Some(w) = detect::late_window(duration_ms) else {
        return Ok(false);
    };
    let mut got = extract::extract(&cfg.ffmpeg, path, &[w], &cfg.decode, None, cancel).await?;
    let Some(late) = got.pop() else {
        return Err(extract::Error::Ffmpeg("no windows read".to_string()));
    };
    cfg.cache
        .save(key, &detect::late_features(duration_ms, late))?;
    Ok(true)
}
