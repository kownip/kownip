//! The migration runner and the embedded migrations. Port of
//! `internal/platform/db/migrate.go`.
//!
//! The SQL files are `include_str!`-ed in place from
//! `internal/platform/db/migrations/`, so they stay byte-identical and
//! single-sourced with the Go server.

use std::collections::HashSet;

use super::{Db, Error};

/// Every migration, in version order: the version (the file name without
/// `.sql`) and its body.
pub const MIGRATIONS: &[(&str, &str)] = &[
    (
        "0001_init",
        include_str!("../../../migrations/0001_init.sql"),
    ),
    (
        "0002_watch_progress",
        include_str!("../../../migrations/0002_watch_progress.sql"),
    ),
    (
        "0003_shows",
        include_str!("../../../migrations/0003_shows.sql"),
    ),
    (
        "0004_settings",
        include_str!("../../../migrations/0004_settings.sql"),
    ),
    (
        "0005_accounts",
        include_str!("../../../migrations/0005_accounts.sql"),
    ),
    (
        "0006_access",
        include_str!("../../../migrations/0006_access.sql"),
    ),
    (
        "0007_user_preferences",
        include_str!("../../../migrations/0007_user_preferences.sql"),
    ),
    (
        "0008_titles_metadata",
        include_str!("../../../migrations/0008_titles_metadata.sql"),
    ),
    (
        "0009_collections",
        include_str!("../../../migrations/0009_collections.sql"),
    ),
    (
        "0010_titles_listing",
        include_str!("../../../migrations/0010_titles_listing.sql"),
    ),
    (
        "0011_libraries_updated_at",
        include_str!("../../../migrations/0011_libraries_updated_at.sql"),
    ),
    (
        "0012_shortcuts",
        include_str!("../../../migrations/0012_shortcuts.sql"),
    ),
    (
        "0013_track_details",
        include_str!("../../../migrations/0013_track_details.sql"),
    ),
    (
        "0014_tasks",
        include_str!("../../../migrations/0014_tasks.sql"),
    ),
    (
        "0015_scan_stamp",
        include_str!("../../../migrations/0015_scan_stamp.sql"),
    ),
    (
        "0016_metadata_scheduling",
        include_str!("../../../migrations/0016_metadata_scheduling.sql"),
    ),
    (
        "0017_logo_images",
        include_str!("../../../migrations/0017_logo_images.sql"),
    ),
    (
        "0018_credits",
        include_str!("../../../migrations/0018_credits.sql"),
    ),
    (
        "0019_progress_revision",
        include_str!("../../../migrations/0019_progress_revision.sql"),
    ),
    (
        "0020_credits_backfill_pending",
        include_str!("../../../migrations/0020_credits_backfill_pending.sql"),
    ),
    (
        "0021_title_guide",
        include_str!("../../../migrations/0021_title_guide.sql"),
    ),
    (
        "0022_settings_secret_key",
        include_str!("../../../migrations/0022_settings_secret_key.sql"),
    ),
    (
        "0023_quality_profiles",
        include_str!("../../../migrations/0023_quality_profiles.sql"),
    ),
    (
        "0024_custom_formats",
        include_str!("../../../migrations/0024_custom_formats.sql"),
    ),
    (
        "0025_quality_titles",
        include_str!("../../../migrations/0025_quality_titles.sql"),
    ),
    (
        "0026_library_scan_schedule",
        include_str!("../../../migrations/0026_library_scan_schedule.sql"),
    ),
    (
        "0027_naming_config",
        include_str!("../../../migrations/0027_naming_config.sql"),
    ),
    (
        "0028_lounges",
        include_str!("../../../migrations/0028_lounges.sql"),
    ),
    (
        "0029_library_lounge_sharing",
        include_str!("../../../migrations/0029_library_lounge_sharing.sql"),
    ),
    (
        "0030_jobs_request_id",
        include_str!("../../../migrations/0030_jobs_request_id.sql"),
    ),
    (
        "0031_issues",
        include_str!("../../../migrations/0031_issues.sql"),
    ),
    (
        "0032_passkeys",
        include_str!("../../../migrations/0032_passkeys.sql"),
    ),
    (
        "0033_login_codes",
        include_str!("../../../migrations/0033_login_codes.sql"),
    ),
    (
        "0034_oidc_keys",
        include_str!("../../../migrations/0034_oidc_keys.sql"),
    ),
    (
        "0035_oidc_clients",
        include_str!("../../../migrations/0035_oidc_clients.sql"),
    ),
    (
        "0036_oidc_flow",
        include_str!("../../../migrations/0036_oidc_flow.sql"),
    ),
    (
        "0037_oidc_refresh",
        include_str!("../../../migrations/0037_oidc_refresh.sql"),
    ),
    (
        "0038_indexers_download_clients",
        include_str!("../../../migrations/0038_indexers_download_clients.sql"),
    ),
    (
        "0039_grabs",
        include_str!("../../../migrations/0039_grabs.sql"),
    ),
    (
        "0040_blocklist",
        include_str!("../../../migrations/0040_blocklist.sql"),
    ),
    (
        "0041_requests",
        include_str!("../../../migrations/0041_requests.sql"),
    ),
    (
        "0042_library_profiles",
        include_str!("../../../migrations/0042_library_profiles.sql"),
    ),
    (
        "0043_indexer_health",
        include_str!("../../../migrations/0043_indexer_health.sql"),
    ),
    (
        "0044_lounge_idle",
        include_str!("../../../migrations/0044_lounge_idle.sql"),
    ),
    (
        "0045_still_images",
        include_str!("../../../migrations/0045_still_images.sql"),
    ),
    (
        "0046_image_retention",
        include_str!("../../../migrations/0046_image_retention.sql"),
    ),
    (
        "0047_episode_has_file",
        include_str!("../../../migrations/0047_episode_has_file.sql"),
    ),
    (
        "0048_title_management",
        include_str!("../../../migrations/0048_title_management.sql"),
    ),
    (
        "0049_wanted_engine",
        include_str!("../../../migrations/0049_wanted_engine.sql"),
    ),
    (
        "0050_request_options",
        include_str!("../../../migrations/0050_request_options.sql"),
    ),
    (
        "0051_file_release_title",
        include_str!("../../../migrations/0051_file_release_title.sql"),
    ),
    (
        "0052_usenet_par2",
        include_str!("../../../migrations/0052_usenet_par2.sql"),
    ),
    (
        "0053_usenet_health",
        include_str!("../../../migrations/0053_usenet_health.sql"),
    ),
    (
        "0054_usenet_repair",
        include_str!("../../../migrations/0054_usenet_repair.sql"),
    ),
    (
        "0055_request_dedupe",
        include_str!("../../../migrations/0055_request_dedupe.sql"),
    ),
    (
        "0056_request_jobs",
        include_str!("../../../migrations/0056_request_jobs.sql"),
    ),
    (
        "0057_job_subject",
        include_str!("../../../migrations/0057_job_subject.sql"),
    ),
    (
        "0058_episode_order",
        include_str!("../../../migrations/0058_episode_order.sql"),
    ),
    (
        "0059_stream_sources",
        include_str!("../../../migrations/0059_stream_sources.sql"),
    ),
    (
        "0060_access_keys",
        include_str!("../../../migrations/0060_access_keys.sql"),
    ),
    (
        "0061_media_segments",
        include_str!("../../../migrations/0061_media_segments.sql"),
    ),
    (
        "0062_segment_runs",
        include_str!("../../../migrations/0062_segment_runs.sql"),
    ),
    (
        "0063_segment_scope",
        include_str!("../../../migrations/0063_segment_scope.sql"),
    ),
    (
        "0064_import_mark_target",
        include_str!("../../../migrations/0064_import_mark_target.sql"),
    ),
    (
        "0065_person_photos",
        include_str!("../../../migrations/0065_person_photos.sql"),
    ),
    (
        "0066_grab_formats",
        include_str!("../../../migrations/0066_grab_formats.sql"),
    ),
    (
        "0067_fast_start_result_shape",
        include_str!("../../../migrations/0067_fast_start_result_shape.sql"),
    ),
    (
        "0068_drop_one_off_fixups",
        include_str!("../../../migrations/0068_drop_one_off_fixups.sql"),
    ),
    (
        "0069_progress_save_order",
        include_str!("../../../migrations/0069_progress_save_order.sql"),
    ),
    (
        "0070_one_title_per_library",
        include_str!("../../../migrations/0070_one_title_per_library.sql"),
    ),
    (
        "0071_session_signed_in_at",
        include_str!("../../../migrations/0071_session_signed_in_at.sql"),
    ),
    (
        "0072_indexer_base_local",
        include_str!("../../../migrations/0072_indexer_base_local.sql"),
    ),
    (
        "0073_drop_prefix_title_indexes",
        include_str!("../../../migrations/0073_drop_prefix_title_indexes.sql"),
    ),
];

const CREATE_MIGRATIONS_TABLE: &str = "CREATE TABLE IF NOT EXISTS schema_migrations (\n\tversion    TEXT PRIMARY KEY,\n\tapplied_at TEXT NOT NULL\n)";

/// What [`migrate`] would do to a database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// How many migrations the database records as applied.
    pub applied: usize,
    /// The versions still to apply, in order.
    pub pending: Vec<&'static str>,
}

/// Reads which migrations are still to apply. It fails when the database
/// records a migration this build does not have (see [`migrate`]).
pub async fn plan(db: &Db) -> Result<Plan, Error> {
    create_migrations_table(db).await?;
    let applied = applied_versions(db).await?;
    check_known(&applied)?;
    Ok(Plan {
        applied: applied.len(),
        pending: MIGRATIONS
            .iter()
            .filter(|(version, _)| !applied.contains(*version))
            .map(|(version, _)| *version)
            .collect(),
    })
}

/// Fails when `applied` holds a version that is not in [`MIGRATIONS`]: a newer
/// build wrote the schema, and this build would run against tables it does
/// not know.
fn check_known(applied: &HashSet<String>) -> Result<(), Error> {
    let known: HashSet<&str> = MIGRATIONS.iter().map(|(version, _)| *version).collect();
    let mut unknown: Vec<&str> = applied
        .iter()
        .map(String::as_str)
        .filter(|version| !known.contains(version))
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    unknown.sort_unstable();
    Err(Error::Message(format!(
        "the database has migrations this build does not know ({}): a newer moss wrote it; \
         run that version, or restore a snapshot from the backups folder",
        unknown.join(", ")
    )))
}

/// Applies every embedded migration not yet recorded in `schema_migrations`.
/// Each migration runs in its own transaction; running it twice applies
/// nothing new. It refuses a database that records a migration this build
/// does not have.
pub async fn migrate(db: &Db) -> Result<(), Error> {
    create_migrations_table(db).await?;
    let applied = applied_versions(db).await?;
    check_known(&applied)?;
    for (version, body) in MIGRATIONS {
        if applied.contains(*version) {
            continue;
        }
        apply_migration(db, version, body).await?;
    }
    Ok(())
}

/// Creates the version-tracking table. `migrate` does this first; the tests use
/// it to apply a subset of the migrations.
pub(crate) async fn create_migrations_table(db: &Db) -> Result<(), Error> {
    db.execute(CREATE_MIGRATIONS_TABLE)
        .await
        .map_err(|e| Error::query("create schema_migrations", e))?;
    Ok(())
}

async fn applied_versions(db: &Db) -> Result<HashSet<String>, Error> {
    let rows = db
        .fetch_all("SELECT version FROM schema_migrations")
        .await
        .map_err(|e| Error::query("read schema_migrations", e))?;
    let mut applied = HashSet::with_capacity(rows.len());
    for row in rows {
        let version: String = row
            .get("version")
            .map_err(|e| Error::query("scan schema_migrations", e))?;
        applied.insert(version);
    }
    Ok(applied)
}

/// Applies one migration in its own transaction and records it.
pub(crate) async fn apply_migration(db: &Db, version: &str, body: &str) -> Result<(), Error> {
    let mut tx = db
        .begin()
        .await
        .map_err(|e| Error::query(format!("begin migration {version}"), e))?;

    // Migrations hold several statements, so they need the raw multi-statement
    // executor rather than a prepared query.
    tx.execute_raw(body)
        .await
        .map_err(|e| Error::query(format!("apply migration {version}"), e))?;

    let insert = tx
        .query("INSERT INTO schema_migrations (version, applied_at) VALUES (?, CURRENT_TIMESTAMP)")
        .bind(version);
    tx.execute(insert)
        .await
        .map_err(|e| Error::query(format!("record migration {version}"), e))?;

    tx.commit()
        .await
        .map_err(|e| Error::query(format!("commit migration {version}"), e))?;
    Ok(())
}
