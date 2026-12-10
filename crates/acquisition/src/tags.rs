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

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn normalize_trims_lowers_dedups_and_sorts() {
        assert_eq!(
            normalize(&tags(&["  Kids ", "anime", "KIDS", "4k-hdr"])),
            Ok(tags(&["4k-hdr", "anime", "kids"]))
        );
        assert_eq!(normalize(&[]), Ok(Vec::new()));
        // Exactly the longest tag.
        let longest = "a".repeat(MAX_TAG);
        assert_eq!(normalize(std::slice::from_ref(&longest)), Ok(vec![longest]));
        // Upper case and padding are normalized before the checks.
        assert_eq!(normalize(&tags(&[" A-B "])), Ok(tags(&["a-b"])));
    }

    #[test]
    fn normalize_refusals() {
        assert_eq!(normalize(&tags(&[""])), Err(TagError::Empty));
        assert_eq!(normalize(&tags(&["   "])), Err(TagError::Empty));
        let long = "a".repeat(MAX_TAG + 1);
        assert_eq!(
            normalize(std::slice::from_ref(&long)),
            Err(TagError::TooLong(long.clone()))
        );
        // Padding does not count towards the length.
        assert!(normalize(&[format!("  {}  ", "a".repeat(MAX_TAG))]).is_ok());
        for bad in ["a b", "a_b", "a.b", "été", "a/b", "tag!"] {
            assert_eq!(
                normalize(&tags(&[bad])),
                Err(TagError::BadCharacter(bad.to_lowercase())),
                "{bad}"
            );
        }
        let many: Vec<String> = (0..=MAX_TAGS).map(|i| format!("t{i}")).collect();
        assert_eq!(normalize(&many), Err(TagError::TooMany));
        // Repeats count once.
        let repeated: Vec<String> = (0..MAX_TAGS * 2)
            .map(|i| format!("t{}", i % MAX_TAGS))
            .collect();
        assert_eq!(normalize(&repeated).map(|l| l.len()), Ok(MAX_TAGS));
    }

    #[test]
    fn check_reports_the_field() {
        let e = check(crate::codes::INVALID_INDEXER, "tags", &tags(&["a b"])).unwrap_err();
        assert_eq!(e.status, http::StatusCode::BAD_REQUEST);
        assert_eq!(e.code, crate::codes::INVALID_INDEXER);
        let details: serde_json::Value =
            serde_json::from_str(e.details.as_ref().unwrap().get()).unwrap();
        assert_eq!(details["field"], "tags");
        assert_eq!(details["got_kind"], "malformed");
    }

    #[test]
    fn tagged_title_with_untagged_resource() {
        assert!(applies(&tags(&["kids"]), &[]));
    }

    #[test]
    fn tagged_title_with_resource_sharing_a_tag() {
        assert!(applies(&tags(&["anime", "kids"]), &tags(&["kids", "4k"])));
    }

    #[test]
    fn tagged_title_with_no_shared_tag() {
        assert!(!applies(&tags(&["kids"]), &tags(&["anime"])));
    }

    #[test]
    fn untagged_title_with_untagged_resource() {
        assert!(applies(&[], &[]));
    }

    #[test]
    fn untagged_title_with_tagged_resource() {
        assert!(!applies(&[], &tags(&["anime"])));
    }
}
