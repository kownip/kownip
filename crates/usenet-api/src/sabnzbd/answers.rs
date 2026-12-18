//! The answers of each mode, in SABnzbd's form.

use std::time::{Duration, SystemTime};

use serde_json::{json, Map, Value as Json};

use moss_download::engine_usenet::{
    JobSnapshot, JobState, UsenetSnapshot, EXTRACTING_STEP, REPAIRING_STEP,
};

use super::{Params, Refused, VERSION};
use crate::jobs::{Job, Jobs, DEFAULT_CATEGORY};

/// SABnzbd's name for the default category.
const DEFAULT: &str = "*";

/// SABnzbd's message of a download that failed for the disk. Sonarr and Radarr know it
/// word for word: they warn. With any other message they blocklist the release.
const DISK_FAILED: &str = "Unpacking failed, write error or disk is full?";

const MIB: f64 = (1u64 << 20) as f64;
const GIB: f64 = (1u64 << 30) as f64;

/// The job category `cat` names. A name no category has goes on as it is, and
/// the add refuses it: in another category the app would never find its job.
pub(super) async fn engine_category(jobs: &Jobs, cat: Option<&String>) -> Result<String, Refused> {
    let cat = cat.map_or("", |cat| cat.trim());
    let none = ["", DEFAULT, "none", DEFAULT_CATEGORY];
    if none.iter().any(|none| cat.eq_ignore_ascii_case(none)) {
        return Ok(DEFAULT_CATEGORY.to_string());
    }
    let offered = jobs.categories().await?;
    Ok(offered
        .into_iter()
        .find(|offered| offered.eq_ignore_ascii_case(cat))
        .unwrap_or_else(|| cat.to_string()))
}

/// The category of `job` as the API names it.
fn category(job: &Job) -> &str {
    match job.entry.job.category.as_str() {
        DEFAULT_CATEGORY => DEFAULT,
        name => name,
    }
}

/// `get_cats`.
pub(super) async fn categories(jobs: &Jobs) -> Result<Json, Refused> {
    let mut names = vec![DEFAULT.to_string()];
    names.extend(jobs.categories().await?);
    Ok(json!({"categories": names}))
}

/// `get_config`: the parts the apps read, all of it or one `section` (and in
/// `misc` one `keyword`).
pub(super) async fn config(jobs: &Jobs, params: &Params) -> Result<Json, Refused> {
    let entry = |order: usize, name: &str, dir: &str| {
        json!({
            "name": name, "order": order, "pp": "3", "script": "None", "dir": dir,
            "newzbin": "", "priority": if name == DEFAULT { 0 } else { -100 },
        })
    };
    let mut categories = vec![entry(0, DEFAULT, DEFAULT_CATEGORY)];
    for (i, name) in jobs.categories().await?.iter().enumerate() {
        categories.push(entry(i + 1, name, name));
    }
    let mut config = json!({
        "misc": {
            "complete_dir": jobs.complete_folder(),
            // kownip sorts nothing, checks nothing first and keeps the history.
            "enable_tv_sorting": false,
            "tv_categories": [],
            "enable_movie_sorting": false,
            "movie_categories": [],
            "enable_date_sorting": false,
            "date_categories": [],
            "pre_check": false,
            "history_retention": "",
            "history_retention_option": "all",
            "history_retention_number": 0,
        },
        "categories": categories,
        "servers": [],
        "sorters": [],
    });
    if let Some(section) = params.get("section").filter(|s| !s.is_empty()) {
        let found = config[section.as_str()].take();
        let keyword = params.get("keyword").filter(|k| !k.is_empty());
        config = match keyword {
            Some(keyword) if found.is_object() => {
                json!({section.as_str(): {keyword.as_str(): found[keyword.as_str()]}})
            }
            _ => json!({section.as_str(): found}),
        };
    }
    Ok(json!({"config": config}))
}

/// What the downloaders do together.
struct Totals {
    paused: bool,
    rate: u64,
    free: u64,
}

impl Totals {
    async fn of(jobs: &Jobs) -> Totals {
        let mut states: Vec<UsenetSnapshot> = Vec::new();
        for downloader in jobs.downloaders().await {
            states.push(downloader.snapshot().await);
        }
        Totals {
            // With one that runs, jobs go on.
            paused: !states.is_empty() && states.iter().all(|s| s.paused),
            rate: states.iter().map(|s| s.rate_bytes_per_second).sum(),
            // They share one folder.
            free: states.iter().find_map(|s| s.free_bytes).unwrap_or(0),
        }
    }

    fn fields(&self) -> Map<String, Json> {
        let free = format!("{:.2}", self.free as f64 / GIB);
        let fields = json!({
            "version": VERSION,
            "paused": self.paused,
            "diskspace1": free,
            "diskspace2": free,
            "diskspace1_norm": units(self.free),
            "diskspace2_norm": units(self.free),
            "speed": units(self.rate),
            "kbpersec": format!("{:.2}", self.rate as f64 / 1024.0),
            "have_warnings": "0",
        });
        match fields {
            Json::Object(fields) => fields,
            _ => Map::new(),
        }
    }
}

/// `status` and `fullstatus`.
pub(super) async fn status(jobs: &Jobs) -> Result<Json, Refused> {
    let mut status = Totals::of(jobs).await.fields();
    status.insert("completedir".into(), json!(jobs.complete_folder()));
    status.insert("servers".into(), json!([]));
    Ok(json!({"status": status}))
}

/// Which jobs a request asks for.
pub(super) struct Filter {
    start: usize,
    /// 0: every one.
    limit: usize,
    search: String,
    categories: Vec<String>,
    statuses: Vec<String>,
    ids: Vec<String>,
    /// The archive, which kownip does not have.
    archive: bool,
}

/// The items of a list separated by commas.
fn list(text: Option<&String>) -> Vec<String> {
    let items = text.map_or("", String::as_str).split(',').map(str::trim);
    items
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

fn is_true(text: Option<&String>) -> bool {
    text.is_some_and(|t| {
        matches!(
            t.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

impl Filter {
    pub(super) fn of(params: &Params) -> Filter {
        let number = |name: &str| {
            let text = params.get(name).map_or("", |t| t.trim());
            text.parse().unwrap_or(0)
        };
        Filter {
            start: number("start"),
            limit: number("limit"),
            search: params
                .get("search")
                .map_or(String::new(), |s| s.to_lowercase()),
            categories: list(params.get("cat").or_else(|| params.get("category"))),
            statuses: if is_true(params.get("failed_only")) {
                vec!["Failed".to_string()]
            } else {
                list(params.get("status"))
            },
            ids: list(params.get("nzo_ids")),
            archive: is_true(params.get("archive")),
        }
    }

    fn takes(&self, job: &Job) -> bool {
        let one_of = |wanted: &[String], it: &str| {
            wanted.is_empty() || wanted.iter().any(|w| w.eq_ignore_ascii_case(it))
        };
        one_of(&self.categories, category(job))
            && one_of(&self.statuses, state(&job.entry.job))
            && one_of(&self.ids, job.id())
            && job.entry.job.name.to_lowercase().contains(&self.search)
    }

    fn page<'j>(&self, jobs: &'j [Job]) -> impl Iterator<Item = (usize, &'j Job)> {
        let limit = match self.limit {
            0 => usize::MAX,
            limit => limit,
        };
        jobs.iter().enumerate().skip(self.start).take(limit)
    }
}

/// SABnzbd's word for the work on the disk that `job` is doing: the post is there.
fn disk_work(job: &JobSnapshot) -> Option<&'static str> {
    if job.state != JobState::Checking {
        return None;
    }
    match job.step.as_deref() {
        Some(REPAIRING_STEP) => Some("Repairing"),
        Some(EXTRACTING_STEP) => Some("Extracting"),
        _ => None,
    }
}

/// SABnzbd's word for what `job` is doing. Sonarr and Radarr know these words only: a
/// job that waits for its turn among the active ones, or for a provider, is "Queued".
fn state(job: &JobSnapshot) -> &'static str {
    if let Some(work) = disk_work(job) {
        return work;
    }
    match job.state {
        JobState::Waiting if job.is_paused() => "Paused",
        JobState::Waiting => "Queued",
        JobState::Checking => "Checking",
        JobState::Downloading => "Downloading",
        JobState::Completed => "Completed",
        JobState::Failed => "Failed",
    }
}

/// The downloads of other apps, the oldest first. A job that streams on demand has no
/// folder an app could import from.
async fn downloads(jobs: &Jobs) -> Result<Vec<Job>, Refused> {
    let mut downloads = jobs.outside().await?;
    downloads.retain(|job| !job.entry.on_demand);
    Ok(downloads)
}

/// Those that are not over, the oldest first.
async fn queued(jobs: &Jobs) -> Result<Vec<Job>, Refused> {
    let mut queued = downloads(jobs).await?;
    queued.retain(|job| job.entry.job.is_active());
    Ok(queued)
}

/// Those that are over, the newest first.
async fn finished(jobs: &Jobs) -> Result<Vec<Job>, Refused> {
    let mut finished = downloads(jobs).await?;
    finished.retain(|job| !job.entry.job.is_active());
    finished.sort_by_key(|job| std::cmp::Reverse(job.entry.job.finished_at));
    Ok(finished)
}

/// Unix seconds.
fn seconds(at: SystemTime) -> u64 {
    let since = at.duration_since(SystemTime::UNIX_EPOCH);
    since.unwrap_or_default().as_secs()
}

/// The time left as `[days:]hours:minutes:seconds`.
fn time_left(left: Option<u64>) -> String {
    let left = left.unwrap_or(0);
    let (days, hours) = (left / 86400, left / 3600 % 24);
    let (minutes, seconds) = (left / 60 % 60, left % 60);
    match days {
        0 => format!("{hours}:{minutes:02}:{seconds:02}"),
        _ => format!("{days}:{hours:02}:{minutes:02}:{seconds:02}"),
    }
}

/// `bytes` with a unit, as a person reads it.
fn units(bytes: u64) -> String {
    let (mut value, mut unit) = (bytes as f64, 0);
    const UNITS: [&str; 6] = ["", "K", "M", "G", "T", "P"];
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    match unit {
        0 | 1 => format!("{value:.0} {}", UNITS[unit]),
        _ => format!("{value:.1} {}", UNITS[unit]),
    }
    .trim_end()
    .to_string()
}

fn mib(bytes: u64) -> String {
    format!("{:.2}", bytes as f64 / MIB)
}

/// The size of `job` and what is left to download of it: all while it is checked,
/// nothing while it is repaired or unpacked.
fn sizes(job: &JobSnapshot) -> (u64, u64) {
    let total = job.total_bytes.unwrap_or(0);
    let left = match disk_work(job) {
        Some(_) => 0,
        None => job.remaining_bytes.unwrap_or(total),
    };
    (total, left)
}

/// `queue`.
pub(super) async fn queue(jobs: &Jobs, filter: &Filter) -> Result<Json, Refused> {
    let mut found = queued(jobs).await?;
    let all = found.len();
    found.retain(|job| filter.takes(job));
    let totals = Totals::of(jobs).await;
    let (total, left) = found
        .iter()
        .map(|job| sizes(&job.entry.job))
        .fold((0, 0), |sum, (total, left)| (sum.0 + total, sum.1 + left));
    let slots: Vec<Json> = filter
        .page(&found)
        .map(|(index, job)| {
            let (total, left) = sizes(&job.entry.job);
            let done = (total.saturating_sub(left) * 100).checked_div(total);
            json!({
                "index": index,
                "nzo_id": job.id(),
                "status": state(&job.entry.job),
                "filename": job.entry.job.name,
                "cat": category(job),
                "priority": "Normal",
                "script": "None",
                "unpackopts": "3",
                "labels": [],
                "password": "",
                "mb": mib(total),
                "mbleft": mib(left),
                "mbmissing": "0.00",
                "size": format!("{}B", units(total)),
                "sizeleft": format!("{}B", units(left)),
                "percentage": done.unwrap_or(0).to_string(),
                "timeleft": time_left(job.entry.job.eta_seconds),
                "avg_age": "-",
                "time_added": seconds(job.entry.job.added_at),
            })
        })
        .collect();
    let mut queue = totals.fields();
    queue.extend([
        (
            "status".to_string(),
            json!(match (totals.paused, totals.rate) {
                (true, _) => "Paused",
                (false, 0) => "Idle",
                (false, _) => "Downloading",
            }),
        ),
        ("mb".into(), json!(mib(total))),
        ("mbleft".into(), json!(mib(left))),
        ("size".into(), json!(format!("{}B", units(total)))),
        ("sizeleft".into(), json!(format!("{}B", units(left)))),
        (
            "timeleft".into(),
            json!(time_left(left.checked_div(totals.rate))),
        ),
        ("noofslots_total".into(), json!(all)),
        ("noofslots".into(), json!(found.len())),
        ("start".into(), json!(filter.start)),
        ("limit".into(), json!(filter.limit)),
        (
            "finish".into(),
            json!(filter.start.saturating_add(filter.limit)),
        ),
        ("slots".into(), json!(slots)),
    ]);
    Ok(json!({"queue": queue}))
}

/// Why `job` failed, for the app; empty for one that did not.
fn fail_message(job: &JobSnapshot) -> &str {
    match &job.message {
        Some(_) if job.disk_failed => DISK_FAILED,
        message => message.as_deref().unwrap_or_default(),
    }
}

/// `history`.
pub(super) async fn history(jobs: &Jobs, filter: &Filter) -> Result<Json, Refused> {
    let mut found = match filter.archive {
        true => Vec::new(),
        false => finished(jobs).await?,
    };
    found.retain(|job| filter.takes(job));
    let slots: Vec<Json> = filter
        .page(&found)
        .map(|(_, job)| {
            let entry = &job.entry.job;
            let (total, _) = sizes(&job.entry.job);
            let ended = entry.finished_at.unwrap_or(entry.added_at);
            let took = ended.duration_since(entry.added_at);
            json!({
                "nzo_id": job.id(),
                "status": state(&job.entry.job),
                "name": entry.name,
                "nzb_name": format!("{}.nzb", entry.name),
                "category": category(job),
                "pp": "D",
                "script": "None",
                "report": "",
                "url": "",
                "storage": if job.is_complete() { job.storage() } else { String::new() },
                "path": "",
                "script_line": "",
                "download_time": took.unwrap_or(Duration::ZERO).as_secs(),
                "postproc_time": 0,
                "stage_log": [],
                "downloaded": total,
                "bytes": total,
                "size": format!("{}B", units(total)),
                "completed": seconds(ended),
                "time_added": seconds(entry.added_at),
                "fail_message": fail_message(entry),
                "url_info": "",
                "action_line": "",
                "loaded": false,
                "retry": false,
                "archive": false,
            })
        })
        .collect();
    Ok(json!({"history": {
        "version": VERSION,
        "noofslots": found.len(),
        "ppslots": 0,
        "slots": slots,
    }}))
}

/// The ids in `value`, or the special word it is.
fn wanted(params: &Params) -> Result<Vec<String>, Refused> {
    let ids = list(params.get("value"));
    if ids.is_empty() {
        return Err(Refused::new("expects one parameter"));
    }
    Ok(ids)
}

/// `queue&name=delete`: the jobs in `value`, or `all` (that match `search`).
pub(super) async fn delete_queued(
    jobs: &Jobs,
    params: &Params,
    filter: &Filter,
) -> Result<Json, Refused> {
    let ids = wanted(params)?;
    let mut found = queued(jobs).await?;
    if ids[0].eq_ignore_ascii_case("all") {
        found.retain(|job| job.entry.job.name.to_lowercase().contains(&filter.search));
    } else {
        found.retain(|job| ids.iter().any(|id| id == job.id()));
    }
    let delete_files = is_true(params.get("del_files"));
    let removed = jobs.remove(&found, |_| delete_files).await;
    Ok(json!({"status": !removed.is_empty(), "nzo_ids": removed}))
}

/// `history&name=delete`: the jobs in `value`, or `all`, `completed` or `failed`
/// (that match `search`). As in SABnzbd, `del_files` deletes what a failed job
/// left, and the files of a completed job stay. An id that is not there is no
/// error.
pub(super) async fn delete_finished(
    jobs: &Jobs,
    params: &Params,
    filter: &Filter,
) -> Result<Json, Refused> {
    let ids = wanted(params)?;
    let mut found = finished(jobs).await?;
    match ids[0].to_ascii_lowercase().as_str() {
        special @ ("all" | "completed" | "failed") => found.retain(|job| {
            (special == "all" || state(&job.entry.job).eq_ignore_ascii_case(special))
                && job.entry.job.name.to_lowercase().contains(&filter.search)
        }),
        _ => found.retain(|job| ids.iter().any(|id| id == job.id())),
    }
    let delete_files = is_true(params.get("del_files"));
    let removed = jobs
        .remove(&found, |job| delete_files && !job.is_complete())
        .await;
    Ok(json!({"status": removed.len() == found.len()}))
}

#[cfg(test)]
mod tests {
    use moss_download::engine_usenet::{QUEUED_DOWNLOAD_STEP, QUEUED_STEP, WAITING_STEP};

    use super::*;

    /// The words are members of Sonarr's and Radarr's `SabnzbdDownloadStatus`, which
    /// fails on any other.
    #[test]
    fn each_state_of_a_job_is_a_word_sonarr_knows() {
        let job = |state, step: Option<&str>| JobSnapshot {
            id: "j".into(),
            name: "Show".into(),
            category: "tv".into(),
            state,
            step: step.map(str::to_string),
            step_percent: None,
            total_bytes: Some(100),
            remaining_bytes: None,
            rate_bytes_per_second: None,
            eta_seconds: None,
            articles_done: 0,
            articles_missing: 0,
            message: None,
            disk_failed: false,
            added_at: SystemTime::UNIX_EPOCH,
            finished_at: None,
        };
        for (is, step, word, left) in [
            (JobState::Waiting, Some("Paused"), "Paused", 100),
            (JobState::Waiting, Some(QUEUED_STEP), "Queued", 100),
            (JobState::Waiting, Some(QUEUED_DOWNLOAD_STEP), "Queued", 100),
            (JobState::Waiting, Some(WAITING_STEP), "Queued", 100),
            (
                JobState::Checking,
                Some("Checking articles"),
                "Checking",
                100,
            ),
            (JobState::Checking, Some("Repairing"), "Repairing", 0),
            (JobState::Checking, Some("Extracting"), "Extracting", 0),
            (JobState::Downloading, None, "Downloading", 100),
            (JobState::Completed, None, "Completed", 100),
            (JobState::Failed, None, "Failed", 100),
        ] {
            let job = job(is, step);
            assert_eq!((state(&job), sizes(&job)), (word, (100, left)), "{step:?}");
        }
    }

    #[test]
    fn times_and_sizes_read_as_sabnzbd_writes_them() {
        assert_eq!(time_left(None), "0:00:00");
        assert_eq!(time_left(Some(3 * 3600 + 5 * 60 + 9)), "3:05:09");
        assert_eq!(time_left(Some(2 * 86400 + 3600)), "2:01:00:00");
        assert_eq!(units(0), "0");
        assert_eq!(units(1536), "2 K");
        assert_eq!(units(3 << 30), "3.0 G");
        assert_eq!(mib(1 << 20), "1.00");
    }
}
