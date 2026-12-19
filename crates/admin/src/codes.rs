//! The error codes of the admin portal (see `moss_platform::api::codes`).

moss_platform::error_codes! {
    // 400
    INVALID_ACCESS = "invalid_access", BAD_REQUEST, "A replace request left out a required list.";
    INVALID_AFTER = "invalid_after", BAD_REQUEST, "The `after` value is not a non-negative integer.";
    INVALID_CLIENT = "invalid_client", BAD_REQUEST, "A field of the client info is too long.";
    INVALID_DELAY_PROFILE = "invalid_delay_profile", BAD_REQUEST, "The delay profile is invalid. `details.field` names the field.";
    INVALID_DEPENDENTS ="invalid_dependents", BAD_REQUEST, "The `dependents` value is not one the route allows (`keep` or `redownload`; `remove` for a sign-in provider).";
    INVALID_EMAIL = "invalid_email", BAD_REQUEST, "The email address is not valid.";
    INVALID_FORMAT = "invalid_format", BAD_REQUEST, "The custom format is invalid.";
    INVALID_GRAB = "invalid_grab", BAD_REQUEST, "The release to grab is invalid.";
    INVALID_LAST_EVENT_ID = "invalid_last_event_id", BAD_REQUEST, "Last-Event-ID is not a non-negative integer.";
    INVALID_LEVEL = "invalid_level", BAD_REQUEST, "The log level is not one of the allowed values.";
    INVALID_NAMING = "invalid_naming", BAD_REQUEST, "The naming settings break a rule; `details` lists every violation.";
    INVALID_NOTE = "invalid_note", BAD_REQUEST, "The note is too long.";
    INVALID_PRIORITY = "invalid_priority", BAD_REQUEST, "The priority is not one of the allowed values.";
    INVALID_RELEASE_NAME = "invalid_release_name", BAD_REQUEST, "The release name is empty or too long.";
    INVALID_REMOVAL = "invalid_removal", BAD_REQUEST, "The `blocklist` or `removal` value of a download remove is not one the route allows.";
    INVALID_REPLACEMENT = "invalid_replacement", BAD_REQUEST, "The replacement profile of a delete is the deleted profile itself, or does not exist.";
    INVALID_REPORT = "invalid_report", BAD_REQUEST, "The report names neither a request nor a job.";
    INVALID_RULE_FILE = "invalid_rule_file", BAD_REQUEST, "The file of custom formats, quality profiles or quality definitions cannot be imported. `details.reason` says why.";
    INVALID_SCHEDULE = "invalid_schedule", BAD_REQUEST, "The schedule is not a valid interval or cron pattern.";
    INVALID_SETTING = "invalid_setting", BAD_REQUEST, "The settings request is invalid.";
    DOTTED_SETTING_NAME = "dotted_setting_name", BAD_REQUEST, "A setting is named by its environment variable (`KOWNIP_*`), not by its dotted `admin.settings.*` name.";
    INVALID_SIZE_LIMITS = "invalid_size_limits", BAD_REQUEST, "The size limits are invalid.";
    INVALID_STEP = "invalid_step", BAD_REQUEST, "The step is not one of the allowed values.";
    INVALID_TIME = "invalid_time", BAD_REQUEST, "A time is not an RFC 3339 time, or a needed time window is missing.";
    INVALID_TITLE = "invalid_title", BAD_REQUEST, "The title is too long.";
    INVALID_VALUE = "invalid_value", BAD_REQUEST, "A setting value is invalid.";
    INVALID_WINDOW = "invalid_window", BAD_REQUEST, "The time window is not a positive duration.";
    UNKNOWN_FORMAT = "unknown_format", BAD_REQUEST, "A score names a custom format that does not exist.";
    // 409
    ALREADY_RUNNING = "already_running", CONFLICT, "The same job is already running.";
    CLIENT_HAS_DEPENDENTS = "client_has_dependents", CONFLICT, "Library files stream from the download client; choose `dependents=keep` or `dependents=redownload`. `details` has the counts.";
    CLIENT_IN_USE = "client_in_use", CONFLICT, "Indexers or open requests send their downloads to the download client, or the change takes away the protocol they need. `details` lists them.";
    DOWNLOAD_CLIENT_NAME_TAKEN = "download_client_name_taken", CONFLICT, "Another download client has that name.";
    EMAIL_TAKEN = "email_taken", CONFLICT, "Another user has this email address.";
    FORMAT_IN_NAMING = "format_in_naming", CONFLICT, "A naming pattern names the custom format: it cannot be deleted, or renamed to a name a pattern cannot hold. `details.patterns` lists the patterns.";
    FORMAT_NAME_TAKEN = "format_name_taken", CONFLICT, "Another custom format has that name.";
    GRAB_CLOSED = "grab_closed", CONFLICT, "The download is over; only an open download can be removed, paused or resumed.";
    GRAB_EXISTS = "grab_exists", CONFLICT, "The release is already being downloaded; `details.grab_id` names the grab.";
    HELD_RELEASE_GONE = "held_release_gone", CONFLICT, "Nothing that waited can be downloaded any more: the release is gone, or the title no longer needs it.";
    HISTORY_NOT_FAILABLE ="history_not_failable", CONFLICT, "Only a grabbed or imported history row of a download can be marked failed.";
    INDEXER_LIMIT_REACHED = "indexer_limit_reached", CONFLICT, "The indexer's grab limit is used up, or it said its download limit is reached; `details.until` says when it frees up.";
    INDEXER_NAME_TAKEN = "indexer_name_taken", CONFLICT, "Another indexer has that name.";
    JOB_INACTIVE = "job_inactive", CONFLICT, "The task's job was canceled or failed.";
    LAST_ADMIN = "last_admin", CONFLICT, "The change would leave no enabled administrator who can sign in.";
    NO_DOWNLOAD_CLIENT = "no_download_client", CONFLICT, "No enabled download client takes the release's protocol, or none the title's tags allow.";
    NO_PROFILE = "no_profile", CONFLICT, "No quality profile exists to judge releases.";
    NOT_BUILTIN_CLIENT = "not_builtin_client", CONFLICT, "The download client is an external one, not a built-in downloader.";
    NOT_FAILED = "not_failed", CONFLICT, "The task is not failed.";
    NOT_IN_LIBRARY = "not_in_library", CONFLICT, "No library holds the title.";
    NOT_OUTSIDE_JOB = "not_outside_job", CONFLICT, "The job is one of kownip's own downloads; it is removed with its grab.";
    NOT_PAUSABLE = "not_pausable", CONFLICT, "Only a built-in download client in `download` mode can pause.";
    NOT_PAUSED = "not_paused", CONFLICT, "The job is not paused.";
    NOT_RUNNABLE = "not_runnable", CONFLICT, "The schedule has no \"Run now\".";
    NOT_RUNNING = "not_running", CONFLICT, "The job is no longer active.";
    PAUSE_UNSUPPORTED = "pause_unsupported", CONFLICT, "The download client cannot pause or resume the download, or it was deleted.";
    PROFILE_IN_USE = "profile_in_use", CONFLICT, "Titles, requests, libraries or the server default use the profile; delete it with `replacement` set to another profile. `details` has the counts.";
    PROFILE_NAME_TAKEN = "profile_name_taken", CONFLICT, "Another profile has that name.";
    SIGN_IN_LOCKOUT = "sign_in_lockout", CONFLICT, "After the change of the sign-in settings the caller, or every administrator, could not sign in. `details.fix` says what to do first and `details.key` names the setting.";
    TORRENT_CLIENT_EXISTS = "torrent_client_exists", CONFLICT, "A built-in torrent client already exists; there can be only one.";
    USERNAME_TAKEN = "username_taken", CONFLICT, "Another user has that username.";
    // 429
    ISSUES_FULL = "issues_full", TOO_MANY_REQUESTS, "The issue list is full until an admin resolves or deletes issues.";
    // 502
    DOWNLOAD_CLIENT_ERROR = "download_client_error", BAD_GATEWAY, "The download client failed or could not be reached.";
    INDEXER_ERROR = "indexer_error", BAD_GATEWAY, "The indexer failed or could not be reached.";
}
