//! The bytes of a stored image, at full size or as a smaller copy, for every
//! client layer that serves art.

use std::path::{Component, Path, PathBuf};

use moss_platform::timestamp::Timestamp;

use super::image_sizes;
use super::Image;

/// The bytes of one image, ready to serve.
#[derive(Debug, Clone)]
pub struct ArtFile {
    /// The image row id: it changes when the picture does.
    pub id: String,
    /// The encoded image.
    pub bytes: Vec<u8>,
    /// `image/jpeg`, `image/png` or `image/webp`.
    pub content_type: &'static str,
    /// When the stored file last changed; zero when unknown.
    pub modified: Timestamp,
    /// The width of the smaller copy; `None` for the stored file.
    pub width: Option<u32>,
}

impl ArtFile {
    /// The strong ETag of these bytes: the image id, and the width of a copy.
    pub fn etag(&self) -> String {
        match self.width {
            Some(width) => format!("\"{}-w{width}\"", self.id),
            None => format!("\"{}\"", self.id),
        }
    }
}

/// Whether the file of `image` is on disk under `data_dir`, so [`load`]
/// can read it.
pub fn exists(data_dir: &Path, image: &Image) -> bool {
    locate(data_dir, image).is_some()
}

/// The bytes of `image`, stored under `data_dir`: a copy `width` wide when
/// one is asked and the stored file is wider, else the stored file. `None`
/// when the file is not on disk or has no image type moss serves.
pub async fn load(data_dir: &Path, image: &Image, width: Option<u32>) -> Option<ArtFile> {
    let (path, content_type, metadata) = locate(data_dir, image)?;
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| Timestamp(d.as_millis() as i64))
        .unwrap_or_default();
    if let Some(width) = width {
        let stamp = image_sizes::Stamp::of(&metadata);
        match image_sizes::variant(data_dir, &image.file_path, stamp, width).await {
            Ok(Some(variant)) => {
                return Some(ArtFile {
                    id: image.id.clone(),
                    bytes: variant.bytes,
                    content_type: variant.content_type,
                    modified,
                    width: Some(width),
                })
            }
            // Not wider than asked, or not decodable: the stored file.
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, image = %image.id, width, "images: resize failed");
            }
        }
    }
    let bytes = tokio::fs::read(&path).await.ok()?;
    Some(ArtFile {
        id: image.id.clone(),
        bytes,
        content_type,
        modified,
        width: None,
    })
}

/// The path, type and file facts of `image`, when its file is a local path
/// under `data_dir` that exists.
fn locate(data_dir: &Path, image: &Image) -> Option<(PathBuf, &'static str, std::fs::Metadata)> {
    let rel = PathBuf::from(&image.file_path);
    if !is_local(&rel) {
        return None;
    }
    let content_type = content_type(&image.file_path)?;
    let path = data_dir.join(rel);
    let metadata = std::fs::metadata(&path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    Some((path, content_type, metadata))
}

fn content_type(path: &str) -> Option<&'static str> {
    let extension = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    Some(match extension.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        _ => return None,
    })
}

/// Relative, with no `..`, and not empty.
fn is_local(path: &Path) -> bool {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return false;
    }
    let mut components = path.components().peekable();
    if components.peek().is_none() {
        return false;
    }
    components.all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
}
