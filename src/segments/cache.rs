//! Stored detection features: one file per content key under the data
//! directory, so a file is read once however often its season is compared.
//!
//! Files, not a table: features are 50 to 100 KB per episode, are only read
//! by the compare task, and are keyed by content (size and duration), so a
//! file that moves or is scanned again keeps them. A file of another
//! [`FEATURES_VERSION`] is ignored and read again.

use std::path::{Path, PathBuf};

use super::detect::{FileFeatures, FEATURES_VERSION};

/// A file whose read failed is not read again for this long.
pub const FAILED_RETRY: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

/// The feature files of one server.
#[derive(Clone, Debug)]
pub struct FeatureCache {
    dir: PathBuf,
}

impl FeatureCache {
    /// A cache in `dir` (created on the first save).
    pub fn new(dir: impl Into<PathBuf>) -> FeatureCache {
        FeatureCache { dir: dir.into() }
    }

    /// The cache under a data directory: `<data_dir>/segments/features`.
    pub fn in_data_dir(data_dir: &Path) -> FeatureCache {
        FeatureCache::new(data_dir.join("segments").join("features"))
    }

    /// The file for `content_key` (`size:duration`).
    pub fn path(&self, content_key: &str) -> PathBuf {
        let name: String = content_key
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        self.dir.join(format!("{name}.v{FEATURES_VERSION}.bin"))
    }

    /// Whether features of the current version are stored for `content_key`.
    pub fn has(&self, content_key: &str) -> bool {
        self.path(content_key).is_file()
    }

    /// The stored features, if any are readable and of the current version.
    pub fn load(&self, content_key: &str) -> Option<FileFeatures> {
        let bytes = std::fs::read(self.path(content_key)).ok()?;
        FileFeatures::from_bytes(&bytes)
    }

    /// Stores features for `content_key`. Written to a temporary name and
    /// renamed, so a reader never sees half a file.
    pub fn save(&self, content_key: &str, features: &FileFeatures) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.path(content_key);
        let tmp = path.with_extension(format!("tmp-{}", crate::catalog::new_id()));
        std::fs::write(&tmp, features.to_bytes())?;
        std::fs::rename(&tmp, &path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }

    fn failed_path(&self, content_key: &str) -> PathBuf {
        self.path(content_key).with_extension("failed")
    }

    /// Stores the dialogue cues read with the features of `content_key`.
    pub fn save_cues(&self, content_key: &str, cues: &[(i64, i64)]) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        std::fs::write(
            self.cues_path(content_key),
            super::detect::subs::to_bytes(cues),
        )
    }

    /// The stored dialogue cues of `content_key`, if its subtitles were read.
    pub fn load_cues(&self, content_key: &str) -> Option<Vec<(i64, i64)>> {
        let bytes = std::fs::read(self.cues_path(content_key)).ok()?;
        super::detect::subs::from_bytes(&bytes)
    }

    fn cues_path(&self, content_key: &str) -> PathBuf {
        self.path(content_key).with_extension("subs")
    }

    /// Records that reading `content_key` failed with `message`.
    pub fn mark_failed(&self, content_key: &str, message: &str) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        std::fs::write(self.failed_path(content_key), message)
    }

    /// Whether a read of `content_key` failed less than [`FAILED_RETRY`] ago.
    pub fn failed_recently(&self, content_key: &str) -> bool {
        std::fs::metadata(self.failed_path(content_key))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age < FAILED_RETRY)
    }
}
