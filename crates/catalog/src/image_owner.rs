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
use moss_platform::db;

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
/// its metadata row or on itself, a frame of its video included. Bind
/// [`has_image_args`] at its place.
pub fn has_image_sql(alias: &'static str) -> String {
    format!(
        "(EXISTS (SELECT 1 FROM images i \
             WHERE i.owner_kind = ? AND i.owner_id = {alias}.metadata_id AND i.kind = ?) \
          OR EXISTS (SELECT 1 FROM images i \
             WHERE i.owner_kind = ? AND i.owner_id = {alias}.id AND i.kind = ?))"
    )
}

/// As [`has_image_sql`], counting provider art only (not a frame of the
/// video). Bind [`has_image_args`] at its place.
pub fn has_art_sql(alias: &'static str) -> String {
    format!(
        "(EXISTS (SELECT 1 FROM images i \
             WHERE i.owner_kind = ? AND i.owner_id = {alias}.metadata_id AND i.kind = ? \
               AND i.origin <> 'frame') \
          OR EXISTS (SELECT 1 FROM images i \
             WHERE i.owner_kind = ? AND i.owner_id = {alias}.id AND i.kind = ? \
               AND i.origin <> 'frame'))"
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

/// SQL that gives the id of the image of one kind of the row `alias` (as in
/// [`has_image_sql`]), or NULL when it has none: the one the image routes
/// serve, its metadata row's before its own, and on its own row provider art
/// before a frame of the video. Bind [`has_image_args`] at its place.
pub fn first_image_sql(alias: &'static str) -> String {
    format!(
        "COALESCE((SELECT i.id FROM images i \
             WHERE i.owner_kind = ? AND i.owner_id = {alias}.metadata_id AND i.kind = ? \
             ORDER BY i.created_at, i.id LIMIT 1), \
          (SELECT i.id FROM images i \
             WHERE i.owner_kind = ? AND i.owner_id = {alias}.id AND i.kind = ? \
             ORDER BY CASE WHEN i.origin = 'frame' THEN 1 ELSE 0 END, i.created_at, i.id LIMIT 1))"
    )
}
