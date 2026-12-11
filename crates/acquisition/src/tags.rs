//! Tags: free-text labels on titles, indexers and download clients, and the
//! rule that picks which indexers and clients a title may use. Design:
//! `docs/title-management.md` sections 1 and 4 ("Tags in effect").
//!
//! - A tag is trimmed and lower-cased, then checked: 1 to [`MAX_TAG`]
//!   characters, `[a-z0-9-]` only. A list drops repeats and is sorted.
//!   [`normalize`] is the one check every write path uses.
//! - [`applies`] is Sonarr's rule: a title uses an indexer or client that has
//!   no tags or shares at least one tag with it. A title with no tags uses
//!   only those with no tags.

use serde_json::Value as Json;

use moss_catalog::history;
use moss_platform::api::{self, ErrorCode, Expected, Got, Invalid};
use moss_platform::db::{self, Db};

/// The longest tag, in characters.
pub const MAX_TAG: usize = 40;

/// The most tags one list holds.
pub const MAX_TAGS: usize = 50;

/// Why a tag list was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagError {
    /// More than [`MAX_TAGS`] distinct tags.
    TooMany,
    /// A tag that is empty after trimming.
    Empty,
    /// A tag longer than [`MAX_TAG`] characters (the normalized tag).
    TooLong(String),
    /// A tag with a character outside `[a-z0-9-]` (the normalized tag).
    BadCharacter(String),
}

/// The list as stored: each tag trimmed and lower-cased, then checked;
/// repeats dropped; sorted.
pub fn normalize(tags: &[String]) -> Result<Vec<String>, TagError> {
    let mut out = Vec::with_capacity(tags.len());
    for tag in tags {
        let tag = tag.trim().to_lowercase();
        if tag.is_empty() {
            return Err(TagError::Empty);
        }
        if tag.chars().count() > MAX_TAG {
            return Err(TagError::TooLong(tag));
        }
        if !tag
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(TagError::BadCharacter(tag));
        }
        out.push(tag);
    }
    out.sort();
    out.dedup();
    if out.len() > MAX_TAGS {
        return Err(TagError::TooMany);
    }
    Ok(out)
}

/// [`normalize`], with a refusal as a 400 with `code` on `field`.
pub fn check(
    code: ErrorCode,
    field: &'static str,
    tags: &[String],
) -> Result<Vec<String>, api::Error> {
    normalize(tags).map_err(|e| match e {
        TagError::TooMany => Invalid::new(field, Expected::List, Got::TooLong)
            .max(MAX_TAGS)
            .error(code, format!("{field} holds at most {MAX_TAGS} tags")),
        TagError::Empty => Invalid::new(field, Expected::String, Got::Missing)
            .range(1, MAX_TAG)
            .error(code, "a tag cannot be empty"),
        TagError::TooLong(tag) => Invalid::new(field, Expected::String, Got::TooLong)
            .range(1, MAX_TAG)
            .error(
                code,
                format!("tag {tag:?} is longer than {MAX_TAG} characters"),
            ),
        TagError::BadCharacter(tag) => Invalid::new(field, Expected::String, Got::Malformed)
            .range(1, MAX_TAG)
            .error(
                code,
                format!("tag {tag:?} may hold only a to z, 0 to 9 and -"),
            ),
    })
}

/// Whether a title with `title` tags may use an indexer or client with
/// `resource` tags: the resource has no tags, or shares one with the title.
/// A title with no tags so uses only resources with no tags.
pub fn applies(title: &[String], resource: &[String]) -> bool {
    resource.is_empty() || resource.iter().any(|t| title.contains(t))
}

/// The tags of the title row `id` of `title_kind` (`movie` or `series`),
/// sorted.
pub async fn of_title(db: &Db, title_kind: &str, id: &str) -> Result<Vec<String>, db::Error> {
    let rows = db
        .query("SELECT tag FROM title_tags WHERE title_kind = ? AND title_id = ? ORDER BY tag")
        .bind(title_kind)
        .bind(id)
        .fetch_all(db)
        .await?;
    rows.iter().map(|r| r.get("tag")).collect()
}

/// The tags of the library titles a grab target names (see
/// [`history::targets`]), with the tags a request put on the target
/// (`tags`), sorted. A target whose title is not in the library yet has
/// only the request's tags.
pub async fn of_target(db: &Db, target: &Json) -> Result<Vec<String>, db::Error> {
    let mut out: Vec<String> = target
        .get("tags")
        .and_then(Json::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Json::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut seen = Vec::new();
    for title in history::targets(db, target).await? {
        if seen.contains(&(title.kind.clone(), title.id.clone())) {
            continue;
        }
        out.extend(of_title(db, &title.kind, &title.id).await?);
        seen.push((title.kind, title.id));
    }
    out.sort();
    out.dedup();
    Ok(out)
}
