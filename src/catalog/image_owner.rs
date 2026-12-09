//! Which row owns a title's art.
//!
//! Title art belongs to the `titles_metadata` row that describes the title:
//! images of owner kind [`OWNER_METADATA`] keyed by the library row's
//! `metadata_id`. Every library row that links the same metadata row (the
//! same title in two libraries) then shows one file. A row with no
//! `metadata_id` (unmatched) keeps its art on the library row itself.
//!
//! This covers movies, series, seasons and episodes. A library episode's
//! `metadata_id` names its row in the series' provider guide (`<provider>:guide`
//! namespace), so its stills live on that guide row.
//!
//! Library image URLs name the library row; readers resolve it here, and
//! prefer the metadata-owned image when both exist.

use super::tables::TitleTable;
use super::OWNER_METADATA;
use crate::platform::db;

/// The owner the art of the library row `(owner_kind, row_id)` is stored on:
/// its metadata row when it has one, else the row itself.
pub fn art_owner(
    owner_kind: &'static str,
    row_id: &str,
    metadata_id: Option<&str>,
) -> (&'static str, String) {
    match metadata_id.filter(|id| !id.is_empty()) {
        Some(metadata_id) if TitleTable::of_owner(owner_kind).is_some() => {
            (OWNER_METADATA, metadata_id.to_string())
        }
        _ => (owner_kind, row_id.to_string()),
    }
}

/// SQL that is true when the row `alias` (a `movies`, `series`, `seasons` or
/// `episodes` row, with `id` and `metadata_id` columns) has an image of one kind, on
/// its metadata row or on itself. Bind [`has_image_args`] at its place.
pub fn has_image_sql(alias: &'static str) -> String {
    format!(
        "(EXISTS (SELECT 1 FROM images i \
             WHERE i.owner_kind = ? AND i.owner_id = {alias}.metadata_id AND i.kind = ?) \
          OR EXISTS (SELECT 1 FROM images i \
             WHERE i.owner_kind = ? AND i.owner_id = {alias}.id AND i.kind = ?))"
    )
}

/// The values [`has_image_sql`] binds, in order, for rows of `owner_kind`
/// and images of `kind`.
pub fn has_image_args(owner_kind: &str, kind: &str) -> [db::Value; 4] {
    [
        OWNER_METADATA.into(),
        kind.into(),
        owner_kind.into(),
        kind.into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{OWNER_EPISODE, OWNER_MOVIE, OWNER_SEASON, OWNER_SERIES};

    #[test]
    fn metadata_row_owns_the_art_when_linked() {
        assert_eq!(
            art_owner(OWNER_MOVIE, "m1", Some("t1")),
            (OWNER_METADATA, "t1".to_string())
        );
        assert_eq!(
            art_owner(OWNER_SEASON, "s1", Some("t2")),
            (OWNER_METADATA, "t2".to_string())
        );
    }

    #[test]
    fn unmatched_row_keeps_its_own_art() {
        assert_eq!(
            art_owner(OWNER_MOVIE, "m1", None),
            (OWNER_MOVIE, "m1".to_string())
        );
        assert_eq!(
            art_owner(OWNER_SERIES, "r1", Some("")),
            (OWNER_SERIES, "r1".to_string())
        );
    }

    #[test]
    fn episode_stills_go_on_the_guide_row() {
        assert_eq!(
            art_owner(OWNER_EPISODE, "e1", Some("g3")),
            (OWNER_METADATA, "g3".to_string())
        );
        assert_eq!(
            art_owner(OWNER_EPISODE, "e1", None),
            (OWNER_EPISODE, "e1".to_string())
        );
    }

    #[test]
    fn people_keep_their_own_images() {
        assert_eq!(
            art_owner(super::super::OWNER_PERSON, "p1", Some("t1")),
            (super::super::OWNER_PERSON, "p1".to_string())
        );
    }
}
