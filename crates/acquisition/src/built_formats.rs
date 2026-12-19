//! The custom formats with their patterns built, and where releases are
//! scored with them.
//!
//! Building every pattern takes much longer than reading the rows, and a built
//! set takes tens of megabytes. So the whole process has one set, which
//! everything that scores a release shares ([`Store::formats`]). It is built
//! again only when a row changed, and then only the formats that changed.
//!
//! What all formats together may take is limited here ([`Limit`]), and not
//! only for one file: many small additions are as large as one big one.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use tokio::sync::{Mutex, Semaphore};

use super::quality::{scan_format, Error, Store, StoredFormat};
use moss_platform::{db, languagecode};
use moss_release::{Compiled, CompiledFormats, CustomFormat};

/// The most custom formats one server holds.
pub const MAX_FORMATS: usize = 2_000;
/// The most conditions in all of them. Both lists of the public guides
/// together have 3,400.
pub const MAX_CONDITIONS: usize = 10_000;
/// The most memory their built patterns take, in bytes. Both lists of the
/// public guides together take up to 40 MB.
pub const MAX_BUILT_BYTES: usize = 128 * 1024 * 1024;
/// How many jobs score releases at the same time. More would leave the server
/// less for playback, and each one needs working memory for every pattern.
const SCORING_JOBS: usize = 2;

/// A limit for all custom formats together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// [`MAX_FORMATS`].
    Formats,
    /// [`MAX_CONDITIONS`].
    Conditions,
    /// [`MAX_BUILT_BYTES`].
    Patterns,
}

impl Limit {
    /// A sentence for a person.
    pub fn text(self) -> String {
        match self {
            Limit::Formats => {
                format!("kownip holds {MAX_FORMATS} custom formats at most. Delete some first.")
            }
            Limit::Conditions => format!(
                "All custom formats together may have {MAX_CONDITIONS} conditions at most. Delete some formats first."
            ),
            Limit::Patterns => {
                "The patterns of all custom formats together take too much memory. Delete some formats first."
                    .into()
            }
        }
    }
}

/// The original language of a title as custom formats name it, from what the
/// metadata provider says. `None` when it says none.
pub fn original_language(provider: &str) -> Option<String> {
    let code = languagecode::normalize(provider);
    // TMDB writes `xx` for a film with no language.
    if code.is_empty() || code == "xx" {
        return None;
    }
    // A language with no name here still counts: the release is then not in
    // English only because nobody says what it is in.
    Some(languagecode::name_of(provider).map_or(code, str::to_string))
}

/// Every stored format, ordered by name, with the patterns built.
#[derive(Debug, Default)]
pub struct BuiltFormats {
    /// The formats as they are stored.
    pub stored: Vec<StoredFormat>,
    /// The formats ready to match. One that is not valid any more is not in
    /// it.
    pub compiled: CompiledFormats,
    rows: Vec<FormatRow>,
    built: HashMap<String, Arc<Compiled>>,
}

impl BuiltFormats {
    /// The name of the format `id`.
    pub fn name_of(&self, id: &str) -> Option<&str> {
        self.stored
            .iter()
            .find(|f| f.id == id)
            .map(|f| f.format.name.as_str())
    }

    /// What the formats take, without the one with the id `except`.
    fn load(&self, except: Option<&str>) -> Load {
        let mut load = Load::default();
        for (row, stored) in self.rows.iter().zip(&self.stored) {
            if except != Some(stored.id.as_str()) {
                load.add(
                    &stored.format,
                    self.built.get(&row.body).map_or(0, |b| b.size()),
                );
            }
        }
        load
    }
}

/// One row as it is stored.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct FormatRow {
    pub(super) id: String,
    pub(super) body: String,
    pub(super) origin: Option<String>,
    pub(super) created_at: i64,
    pub(super) updated_at: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Load {
    formats: usize,
    conditions: usize,
    bytes: usize,
}

impl Load {
    fn add(&mut self, format: &CustomFormat, bytes: usize) {
        self.formats += 1;
        self.conditions += format.conditions.len();
        self.bytes += bytes;
    }

    /// The limit it is over and that `before` was not further over: a server
    /// that is over a limit can still make its formats smaller.
    fn over(self, before: Load) -> Option<Limit> {
        [
            (Limit::Formats, self.formats, before.formats, MAX_FORMATS),
            (
                Limit::Conditions,
                self.conditions,
                before.conditions,
                MAX_CONDITIONS,
            ),
            (Limit::Patterns, self.bytes, before.bytes, MAX_BUILT_BYTES),
        ]
        .into_iter()
        .find(|(_, now, before, most)| now > most && now > before)
        .map(|(limit, ..)| limit)
    }
}

#[derive(Default)]
struct Shared {
    /// The set in use.
    current: Arc<BuiltFormats>,
    /// What a write has just built, for the next set.
    fresh: HashMap<String, Arc<Compiled>>,
}

static SHARED: LazyLock<Mutex<Shared>> = LazyLock::new(Mutex::default);

/// Held by a write from the check of the limits to the commit, so two writes
/// cannot each take the last room.
static WRITING: Mutex<()> = Mutex::const_new(());

static SCORING: Semaphore = Semaphore::const_new(SCORING_JOBS);

/// Runs `work`, which scores releases, on a thread that may be busy for long.
/// The server's own threads only wait for it.
///
/// # Panics
///
/// When `work` panics.
pub async fn scoring<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let _turn = SCORING
        .acquire()
        .await
        .expect("the semaphore is never closed");
    blocking(work).await
}

/// [`scoring`] for other long work, without its limit.
pub async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(work).await {
        Ok(out) => out,
        Err(e) => match e.try_into_panic() {
            Ok(panic) => std::panic::resume_unwind(panic),
            Err(e) => panic!("a blocking task was cancelled: {e}"),
        },
    }
}

/// The right to write custom formats that were checked. Keep it until the
/// transaction ends.
pub(super) struct Admission {
    _writing: tokio::sync::MutexGuard<'static, ()>,
    fresh: HashMap<String, Arc<Compiled>>,
}

impl Admission {
    /// Puts what was written in the shared set, after the commit. The next
    /// search would do it too, only later: so a failure is left to it.
    pub(super) async fn done(self, store: &Store) {
        SHARED.lock().await.fresh = self.fresh;
        let _ = store.formats().await;
    }
}

impl Store {
    /// Every custom format with its patterns built: the one set of this
    /// process, as the database is now.
    pub async fn formats(&self) -> Result<Arc<BuiltFormats>, Error> {
        let rows = self.format_rows().await?;
        let mut shared = SHARED.lock().await;
        if shared.current.rows == rows {
            return Ok(Arc::clone(&shared.current));
        }
        let old = Arc::clone(&shared.current);
        let fresh = std::mem::take(&mut shared.fresh);
        let next = blocking(move || build(rows, &old, fresh)).await?;
        shared.current = Arc::new(next);
        Ok(Arc::clone(&shared.current))
    }

    /// Checks `formats` and that there is room for them beside the stored
    /// ones; `replaced` is the stored format that the only one of them takes
    /// the place of. The error has the name of the format at fault, when one
    /// is.
    pub(super) async fn admit(
        &self,
        formats: &[&CustomFormat],
        replaced: Option<&str>,
    ) -> Result<Admission, (Option<String>, Error)> {
        let writing = WRITING.lock().await;
        let none = |error| (None, error);
        let current = self.formats().await.map_err(none)?;
        let before = current.load(None);
        let mut after = current.load(replaced);
        // The counts are known before a pattern is built.
        for format in formats {
            after.add(format, 0);
        }
        if let Some(limit) = after.over(before) {
            return Err(none(Error::TooMuch(limit)));
        }
        let own: Vec<CustomFormat> = formats.iter().map(|f| (*f).clone()).collect();
        let room = MAX_BUILT_BYTES.max(before.bytes) - after.bytes;
        let fresh = blocking(move || {
            let mut fresh: HashMap<String, Arc<Compiled>> = HashMap::new();
            let mut bytes = 0;
            for format in own {
                let built = Compiled::new(&format)
                    .map_err(|e| (Some(format.name.trim().to_string()), Error::Invalid(e)))?;
                bytes += built.size();
                if bytes > room {
                    return Err((None, Error::TooMuch(Limit::Patterns)));
                }
                fresh.insert(body_of(&format), Arc::new(built));
            }
            Ok(fresh)
        })
        .await?;
        Ok(Admission {
            _writing: writing,
            fresh,
        })
    }

    pub(super) async fn format_rows(&self) -> Result<Vec<FormatRow>, db::Error> {
        let rows = self
            .db()
            .query(
                "SELECT id, body, origin, created_at, updated_at FROM custom_formats ORDER BY name_key, id",
            )
            .fetch_all(self.db())
            .await?;
        rows.iter().map(format_row).collect()
    }
}

/// A format as its row keeps it.
pub(super) fn body_of(format: &CustomFormat) -> String {
    serde_json::to_string(format).expect("a format is JSON")
}

pub(super) fn format_row(row: &db::Row) -> Result<FormatRow, db::Error> {
    Ok(FormatRow {
        id: row.get("id")?,
        body: row.get("body")?,
        origin: row.get("origin")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

/// The set of `rows`. A pattern set that is in `old` or `fresh` is not built
/// again.
fn build(
    rows: Vec<FormatRow>,
    old: &BuiltFormats,
    mut fresh: HashMap<String, Arc<Compiled>>,
) -> Result<BuiltFormats, Error> {
    let stored = rows
        .iter()
        .map(scan_format)
        .collect::<Result<Vec<StoredFormat>, Error>>()?;
    let mut built: HashMap<String, Arc<Compiled>> = HashMap::new();
    let mut compiled: Vec<(String, Arc<Compiled>)> = Vec::new();
    for (row, stored) in rows.iter().zip(&stored) {
        let known = built
            .get(&row.body)
            .or_else(|| old.built.get(&row.body))
            .cloned()
            .or_else(|| fresh.remove(&row.body));
        // A row that is not valid must not stop every search.
        let Some(one) = known.or_else(|| Some(Arc::new(Compiled::new(&stored.format).ok()?)))
        else {
            continue;
        };
        built.insert(row.body.clone(), Arc::clone(&one));
        compiled.push((stored.id.clone(), one));
    }
    Ok(BuiltFormats {
        compiled: compiled.into_iter().collect(),
        stored,
        rows,
        built,
    })
}

#[cfg(test)]
#[path = "built_formats_tests.rs"]
mod tests;
