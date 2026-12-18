//! The jobs other apps add to the built-in Usenet downloaders, see and remove.
//!
//! A job goes to the downloader a grab of kownip's own would take: the enabled
//! built-in Usenet client with the lowest priority number (one that is kept for
//! tagged titles is not used). In download mode its files are written to
//! `<folder>/<category>/<name>/`; an on-demand job writes nothing, and its files
//! are at `/dav/content/<category>/<name>/`. An app of the SABnzbd API imports from a
//! folder on disk, so its jobs go to clients in download mode only ([`Way`]).
//!
//! A job belongs to another app when it is in none of kownip's own categories
//! and no grab names it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use moss_acquisition::clients::model::ClientSettings;
use moss_acquisition::clients::store::{Store as ClientStore, Stored};
use moss_acquisition::grab::{self, client_order, FetchedNzb, GrabError};
use moss_acquisition::tags;
use moss_download::engine_usenet::{
    files_in, safe, split_name, DownloaderConfig, JobEntry, JobFile, JobState, Passwords,
    UsenetRuntime, UsenetRuntimes,
};
use moss_download::indexer::Outbound;
use moss_download::ClientKind;

/// The largest NZB an app may upload. The NZB of a whole season in 4K is tens
/// of MB.
pub const MAX_NZB: usize = 100 << 20;

/// The category of a job that was added with none: SABnzbd's `*`.
pub const DEFAULT_CATEGORY: &str = "default";

/// The folders of the downloads folder that hold no category.
const RESERVED: [&str; 2] = [".jobs", "patches"];

/// The longest job name, in bytes: a folder name holds 255, with room for the
/// number of a second job of the name.
const MAX_NAME: usize = 240;

/// How many ids one query asks for.
const IDS_PER_QUERY: usize = 500;

/// A failure to read the database or the downloaders.
pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// Why an NZB was not added. The text is for the app that sent it.
#[derive(Debug)]
pub enum AddError {
    /// No enabled built-in Usenet client takes it.
    NoDownloader,
    /// None that writes files does.
    NoDownloadMode,
    /// The category is that of the on-demand client of this name.
    OnDemand(String),
    /// The category is not one of [`Jobs::categories`].
    UnknownCategory,
    /// A job has the name already.
    Exists,
    /// The downloader refused it: it is no NZB, or the downloader stops.
    Refused(String),
    /// kownip failed.
    Failed(Error),
}

impl std::fmt::Display for AddError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AddError::NoDownloader => {
                f.write_str("kownip has no enabled built-in Usenet client that takes this download")
            }
            AddError::NoDownloadMode => f.write_str(
                "kownip has no enabled built-in Usenet client in download mode, and one that \
                 streams on demand writes no files to import",
            ),
            AddError::OnDemand(client) => write!(
                f,
                "the download client \"{client}\" streams on demand and writes no files to \
                 import; use one in download mode"
            ),
            AddError::UnknownCategory => f.write_str("kownip has no such download category"),
            AddError::Exists => f.write_str("a download with this name exists"),
            AddError::Refused(why) => f.write_str(why),
            AddError::Failed(_) => f.write_str("kownip could not add the download"),
        }
    }
}

/// The way an NZB comes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// The SABnzbd API. It needs a client in download mode, and a job whose name is
    /// taken gets a number: `Name (2)`.
    Sabnzbd,
    /// A file put in the share. Any client takes it, and a name that is taken is
    /// [`AddError::Exists`].
    Share,
}

/// One job and the downloader that has it.
#[derive(Clone)]
pub struct Job {
    /// The job.
    pub entry: JobEntry,
    /// Its downloader.
    pub downloader: Arc<UsenetRuntime>,
    /// The name of its folder in the share, different from that of every other
    /// job of the category.
    pub folder: String,
}

impl Job {
    /// Its id.
    pub fn id(&self) -> &str {
        &self.entry.job.id
    }

    /// Its category's folder name.
    pub fn category_folder(&self) -> String {
        safe(&self.entry.job.category)
    }

    /// Whether its files are there.
    pub fn is_complete(&self) -> bool {
        self.entry.job.state == JobState::Completed
    }

    /// Its files: none until the check is over. Those of a post that was unpacked are
    /// the ones in its folder, once it is complete.
    pub async fn files(&self) -> Result<Vec<JobFile>, Error> {
        if !self.entry.unpacked {
            return Ok(self.entry.files.clone());
        }
        if !self.is_complete() {
            return Ok(Vec::new());
        }
        let folder = self.entry.folder.clone();
        Ok(tokio::task::spawn_blocking(move || files_in(&folder)).await??)
    }

    /// The folder on disk a download is written to.
    pub fn storage(&self) -> String {
        absolute(&self.entry.folder)
    }
}

/// `path` from the root of the file system.
fn absolute(path: &Path) -> String {
    std::path::absolute(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .display()
        .to_string()
}

/// The service over the downloaders.
pub struct Jobs {
    clients: ClientStore,
    downloaders: Arc<UsenetRuntimes>,
    http: Outbound,
    /// The categories the operator set, as set.
    categories: RwLock<Vec<String>>,
    /// Held from the look for a free name to the add.
    adding: tokio::sync::Mutex<()>,
}

impl Jobs {
    /// The jobs of `downloaders`, whose clients are in `clients`, in
    /// `categories` (the setting's text).
    pub fn new(clients: ClientStore, downloaders: Arc<UsenetRuntimes>, categories: &str) -> Jobs {
        Jobs {
            clients,
            downloaders,
            http: Outbound::new(),
            categories: RwLock::new(split_categories(categories)),
            adding: tokio::sync::Mutex::new(()),
        }
    }

    /// The same service with links fetched through `http`.
    #[cfg(test)]
    pub(crate) fn with_http(mut self, http: Outbound) -> Jobs {
        self.http = http;
        self
    }

    /// Takes the categories setting `text` (names separated by commas).
    pub fn set_categories(&self, text: &str) {
        *self.categories.write().expect("categories") = split_categories(text);
    }

    /// The built-in Usenet clients.
    async fn usenet_clients(&self) -> Result<Vec<Stored<ClientSettings>>, Error> {
        let mut clients = self.clients.list_clients().await?;
        clients.retain(|c| c.settings.client_kind() == ClientKind::BuiltinUsenet);
        clients.sort_by(client_order);
        Ok(clients)
    }

    /// The categories another app may add to, beside [`DEFAULT_CATEGORY`]: the
    /// ones set, without those kownip's own downloads go to.
    pub async fn categories(&self) -> Result<Vec<String>, Error> {
        let own = own_categories(&self.usenet_clients().await?);
        let set = self.categories.read().expect("categories").clone();
        Ok(set.into_iter().filter(|c| !own.contains(c)).collect())
    }

    /// The folder on disk that holds the categories of finished downloads.
    pub fn complete_folder(&self) -> String {
        absolute(self.downloaders.folder())
    }

    /// The downloaders that run.
    pub async fn downloaders(&self) -> Vec<Arc<UsenetRuntime>> {
        self.downloaders.all().await
    }

    /// Every job of every downloader that runs, the oldest first.
    pub async fn all(&self) -> Vec<Job> {
        let mut jobs: Vec<Job> = Vec::new();
        for downloader in self.downloaders.all().await {
            jobs.extend(downloader.engine().entries().into_iter().map(|entry| Job {
                folder: safe(&entry.job.name),
                entry,
                downloader: Arc::clone(&downloader),
            }));
        }
        jobs.sort_by(|a, b| (a.entry.job.added_at, a.id()).cmp(&(b.entry.job.added_at, b.id())));
        // kownip can have the same release twice. The oldest keeps the name.
        let mut seen = HashSet::new();
        for job in &mut jobs {
            if !seen.insert((job.category_folder(), job.folder.clone())) {
                let id: String = job.id().chars().take(8).collect();
                job.folder = format!("{} ({id})", job.folder);
            }
        }
        jobs
    }

    /// The jobs other apps added, the oldest first.
    pub async fn outside(&self) -> Result<Vec<Job>, Error> {
        let own = own_categories(&self.usenet_clients().await?);
        let mut jobs = self.all().await;
        jobs.retain(|job| !own.contains(&job.entry.job.category));
        let ids: Vec<&str> = jobs.iter().map(Job::id).collect();
        let grabbed = self.grabbed(&ids).await?;
        jobs.retain(|job| !grabbed.contains(job.id()));
        Ok(jobs)
    }

    /// Which of `ids` are jobs of grabs.
    async fn grabbed(&self, ids: &[&str]) -> Result<HashSet<String>, Error> {
        let db = self.clients.db();
        let mut found = HashSet::new();
        for ids in ids.chunks(IDS_PER_QUERY) {
            let marks = vec!["?"; ids.len()].join(", ");
            let sql = format!("SELECT client_item_id FROM grabs WHERE client_item_id IN ({marks})");
            let mut query = db.query(&sql);
            for id in ids {
                query = query.bind(*id);
            }
            for row in query.fetch_all(&db).await? {
                found.insert(row.get("client_item_id")?);
            }
        }
        Ok(found)
    }

    /// Adds `nzb` as a job named `name` (an `.nzb` ending is dropped) in
    /// `category`, one of [`Self::categories`] or [`DEFAULT_CATEGORY`], and
    /// returns its id. The post's archives are tried with `password` and with the one
    /// of a `name{{password}}`, which is cut off before the name is used.
    pub async fn add(
        &self,
        nzb: Vec<u8>,
        name: &str,
        password: Option<&str>,
        category: &str,
        way: Way,
    ) -> Result<String, AddError> {
        let (name, in_name) = without_password(name);
        let mut passwords = Passwords::default();
        for password in [password, in_name.as_deref()].into_iter().flatten() {
            passwords.push(password);
        }
        let clients = self.usenet_clients().await.map_err(AddError::Failed)?;
        let offered = self.categories().await.map_err(AddError::Failed)?;
        if category != DEFAULT_CATEGORY && !offered.iter().any(|c| c == category) {
            let named = clients.into_iter().find(|c| {
                way == Way::Sabnzbd
                    && c.settings.on_demand()
                    && c.connection().category().eq_ignore_ascii_case(category)
            });
            return Err(named.map_or(AddError::UnknownCategory, |client| {
                AddError::OnDemand(client.settings.name)
            }));
        }
        let takes = |c: &&Stored<ClientSettings>| {
            c.settings.enabled
                && !c.settings.enabled_accounts().is_empty()
                && tags::applies(&[], &c.settings.tags)
                && !(way == Way::Sabnzbd && c.settings.on_demand())
        };
        let client = clients.iter().find(takes).ok_or(match way {
            Way::Sabnzbd => AddError::NoDownloadMode,
            Way::Share => AddError::NoDownloader,
        })?;
        let connection = client.connection();
        let on_demand = connection.on_demand;

        let _adding = self.adding.lock().await;
        let name = self
            .free_name(&job_name(&name), category, on_demand, way)
            .await?;
        let downloader = self
            .downloaders
            .start(&DownloaderConfig::of(&connection))
            .await
            .map_err(|e| AddError::Failed(e.into()))?
            .ok_or(AddError::NoDownloader)?;
        let category = category.to_string();
        // It parses the whole NZB.
        let added = tokio::task::spawn_blocking(move || {
            let engine = downloader.engine();
            let verify = connection.verify;
            engine.add_with(&nzb, &name, passwords, &category, on_demand, verify)
        });
        added
            .await
            .map_err(|e| AddError::Failed(e.into()))?
            .map_err(|e| AddError::Refused(e.to_string()))
    }

    /// `name`, with a number when a job of `category` has it or, for a
    /// download, when a folder of that name is there (a removed job can leave
    /// its files).
    async fn free_name(
        &self,
        name: &str,
        category: &str,
        on_demand: bool,
        way: Way,
    ) -> Result<String, AddError> {
        let folder = safe(category);
        // Names that differ in case only are one folder on some disks.
        let used: HashSet<String> = self
            .all()
            .await
            .iter()
            .filter(|job| job.category_folder() == folder)
            .map(|job| job.folder.to_lowercase())
            .collect();
        if way == Way::Share && used.contains(&name.to_lowercase()) {
            return Err(AddError::Exists);
        }
        let on_disk: PathBuf = self.downloaders.folder().join(folder);
        let numbered = (2u64..).map(|n| format!("{name} ({n})"));
        for candidate in std::iter::once(name.to_string()).chain(numbered) {
            if used.contains(&candidate.to_lowercase()) {
                continue;
            }
            let there = !on_demand
                && tokio::fs::try_exists(on_disk.join(&candidate))
                    .await
                    .map_err(|e| AddError::Failed(e.into()))?;
            if !there {
                return Ok(candidate);
            }
        }
        unreachable!("the numbers do not end")
    }

    /// Fetches the NZB at `url` ([`grab::fetch_nzb`]).
    pub async fn fetch(&self, url: &str) -> Result<FetchedNzb, GrabError> {
        grab::fetch_nzb(&self.http, url).await
    }

    /// Removes those of `jobs` and returns the ids of the ones that are gone.
    /// What each wrote goes too when `delete_files` is true of it.
    pub async fn remove(&self, jobs: &[Job], delete_files: impl Fn(&Job) -> bool) -> Vec<String> {
        let mut removed = Vec::new();
        for job in jobs {
            let engine = job.downloader.engine();
            match engine.remove(job.id(), delete_files(job)).await {
                Ok(()) => removed.push(job.id().to_string()),
                Err(e) => tracing::warn!(error = %e, job = %job.entry.job.name,
                    "usenet api: the download could not be removed"),
            }
        }
        removed
    }
}

/// The categories kownip's own downloads go to.
fn own_categories(clients: &[Stored<ClientSettings>]) -> HashSet<String> {
    clients
        .iter()
        .map(|c| c.connection().category().to_string())
        .collect()
}

/// The category names in the setting `text`: separated by commas, each a name
/// one folder can have, none twice.
fn split_categories(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    text.split(',')
        .map(str::trim)
        .filter(|name| is_category(name))
        .filter(|name| seen.insert(name.to_lowercase()))
        .map(str::to_string)
        .collect()
}

/// Whether `name` can be a category: a plain folder name that nothing else has
/// (`*` is SABnzbd's name for [`DEFAULT_CATEGORY`]).
fn is_category(name: &str) -> bool {
    !matches!(name, "" | "*")
        && safe(name) == name
        && !name.starts_with('.')
        && !name.eq_ignore_ascii_case(DEFAULT_CATEGORY)
        && !RESERVED.iter().any(|r| name.eq_ignore_ascii_case(r))
}

/// `name` without its `{{password}}`, and the password. The braces can be
/// percent-encoded: the name may be the end of a link.
pub(crate) fn without_password(name: &str) -> (String, Option<String>) {
    let plain = split_name(name);
    if plain.1.is_some() {
        return plain;
    }
    let decoded = percent_encoding::percent_decode_str(name).decode_utf8_lossy();
    match split_name(&decoded) {
        (name, Some(password)) => (name, Some(password)),
        _ => plain,
    }
}

/// The job name in the file name `name`: without `.nzb` (and `.gz`), safe as
/// one folder name.
fn job_name(name: &str) -> String {
    let mut name = name.trim();
    for ending in [".gz", ".nzb"] {
        let cut = name.len().saturating_sub(ending.len());
        if name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(ending) {
            name = &name[..cut];
        }
    }
    let mut name = safe(name);
    if name.len() > MAX_NAME {
        let cut = (0..=MAX_NAME)
            .rev()
            .find(|&i| name.is_char_boundary(i))
            .unwrap_or(0);
        name.truncate(cut);
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_categories_setting_keeps_only_names_a_folder_can_have() {
        assert_eq!(
            split_categories(" tv, movies,,TV, .jobs, Patches, a/b, *, default, anime "),
            ["tv", "movies", "anime"]
        );
    }

    #[test]
    fn the_password_of_a_name_is_cut_off_also_when_it_is_encoded() {
        for (name, clean, password) in [
            ("Show{{a/b}}.nzb", "Show.nzb", Some("a/b")),
            (
                "Show%7B%7Bs%C3%A9cret%7D%7D.nzb",
                "Show.nzb",
                Some("sécret"),
            ),
            ("Show{{}}.nzb", "Show.nzb", None),
            ("100%25.nzb", "100%25.nzb", None),
        ] {
            let (got, found) = without_password(name);
            assert_eq!((got.as_str(), found.as_deref()), (clean, password));
        }
    }

    #[test]
    fn a_job_is_named_after_its_file() {
        assert_eq!(job_name("Show.S01E01.nzb"), "Show.S01E01");
        assert_eq!(job_name("Show.S01E01.NZB.gz"), "Show.S01E01");
        assert_eq!(job_name("../../etc/passwd"), ".._.._etc_passwd");
        assert_eq!(job_name(".nzb"), "_");
        let long = job_name(&"é".repeat(300));
        assert_eq!(long.len(), MAX_NAME);
    }
}
