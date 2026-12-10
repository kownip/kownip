//! Error codes. Every `error.code` the API sends is one constant, declared by
//! `error_codes!` with its status and a one-line meaning. The spec's
//! `ErrorCode` enum is generated from them (moss's
//! `server/spec_error_codes_tests.rs`).

use std::fmt;

/// For `error_codes!`, so a crate that declares codes needs no `http`.
#[doc(hidden)]
pub use ::http::StatusCode;

/// A stable, machine-readable error code. Clients branch on its slug. Declared
/// only with `error_codes!`; a reference, so an error that carries one stays
/// small.
#[derive(Clone, Copy)]
pub struct ErrorCode(&'static Def);

/// What `error_codes!` declares of a code.
#[doc(hidden)]
pub struct Def {
    pub slug: &'static str,
    pub status: StatusCode,
    pub meaning: &'static str,
}

impl ErrorCode {
    /// For `error_codes!` only: a code made elsewhere is in no list, so the
    /// spec would not have it (a test in moss finds one).
    #[doc(hidden)]
    pub const fn from_macro(def: &'static Def) -> ErrorCode {
        ErrorCode(def)
    }

    /// The slug sent as `error.code`.
    pub const fn as_str(self) -> &'static str {
        self.0.slug
    }

    /// The status this code is sent with.
    pub const fn status(self) -> StatusCode {
        self.0.status
    }

    /// What the code means, in one line.
    pub const fn meaning(self) -> &'static str {
        self.0.meaning
    }
}

impl PartialEq for ErrorCode {
    fn eq(&self, other: &ErrorCode) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for ErrorCode {}

impl PartialEq<&str> for ErrorCode {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<str> for ErrorCode {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Debug for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Declares a crate's error codes, once, in its `codes` module: a constant for
/// each (its slug in upper case), and `ALL`, the list of them.
///
/// ```text
/// moss_platform::error_codes! {
///     INVALID_YEAR = "invalid_year", BAD_REQUEST, "The year is not a four-digit year.";
/// }
/// ```
#[macro_export]
macro_rules! error_codes {
    ($($name:ident = $slug:literal, $status:ident, $meaning:literal;)*) => {
        $(
            #[doc = $meaning]
            pub const $name: $crate::api::ErrorCode =
                $crate::api::ErrorCode::from_macro(&$crate::api::codes::Def {
                    slug: $slug,
                    status: $crate::api::codes::StatusCode::$status,
                    meaning: $meaning,
                });
        )*

        /// Every code declared here.
        pub const ALL: &[$crate::api::ErrorCode] = &[$($name,)*];
    };
}

error_codes! {
    // 400
    EMPTY_PATCH = "empty_patch", BAD_REQUEST, "The patch sets no field.";
    INVALID_ACCESS = "invalid_access", BAD_REQUEST, "A replace request left out a required list.";
    INVALID_AFTER = "invalid_after", BAD_REQUEST, "The `after` value is not a non-negative integer.";
    INVALID_CLIENT = "invalid_client", BAD_REQUEST, "A field of the client info is too long.";
    INVALID_CLIENT_NAME = "invalid_client_name", BAD_REQUEST, "The client name is too long.";
    INVALID_CLIENT_FIELD = "invalid_client_field", BAD_REQUEST, "A client field is invalid; the message names it.";
    INVALID_COLLECTION_ID = "invalid_collection_id", BAD_REQUEST, "The collection filter is too long.";
    INVALID_CURSOR = "invalid_cursor", BAD_REQUEST, "The pagination cursor is malformed.";
    INVALID_DEPENDENTS = "invalid_dependents", BAD_REQUEST, "The `dependents` value is not one the route allows (`keep` or `redownload`; `remove` for a sign-in provider).";
    INVALID_DOWNLOAD_CLIENT = "invalid_download_client", BAD_REQUEST, "The download client settings are invalid.";
    INVALID_EMAIL = "invalid_email", BAD_REQUEST, "The email address is not valid.";
    INVALID_FORMAT = "invalid_format", BAD_REQUEST, "The custom format is invalid.";
    INVALID_GENRE = "invalid_genre", BAD_REQUEST, "The genre filter is too long.";
    INVALID_GRAB = "invalid_grab", BAD_REQUEST, "The release to grab is invalid.";
    INVALID_ID = "invalid_id", BAD_REQUEST, "The id in the body does not match the path.";
    INVALID_INDEXER = "invalid_indexer", BAD_REQUEST, "The indexer settings are invalid.";
    INVALID_ITEMS = "invalid_items", BAD_REQUEST, "The import holds too few or too many folders.";
    INVALID_JSON = "invalid_json", BAD_REQUEST, "The JSON body is malformed or has unknown fields.";
    INVALID_KIND = "invalid_kind", BAD_REQUEST, "The kind is not one of the allowed values.";
    INVALID_LAST_EVENT_ID = "invalid_last_event_id", BAD_REQUEST, "Last-Event-ID is not a non-negative integer.";
    INVALID_LEVEL = "invalid_level", BAD_REQUEST, "The log level is not one of the allowed values.";
    INVALID_LIBRARY_ID = "invalid_library_id", BAD_REQUEST, "The library filter is invalid.";
    INVALID_LIMIT = "invalid_limit", BAD_REQUEST, "The page size is out of range.";
    INVALID_MIN_ITEMS = "invalid_min_items", BAD_REQUEST, "min_items is out of range.";
    INVALID_NAME = "invalid_name", BAD_REQUEST, "The name is empty or too long.";
    INVALID_NAMING = "invalid_naming", BAD_REQUEST, "The naming settings break a rule; `details` lists every violation.";
    INVALID_NOTE = "invalid_note", BAD_REQUEST, "The note is too long.";
    INVALID_PASSKEY_NAME = "invalid_passkey_name", BAD_REQUEST, "The passkey name must be 1 to 64 characters.";
    INVALID_PASSWORD = "invalid_password", BAD_REQUEST, "The new password does not meet the rules.";
    INVALID_PATH = "invalid_path", BAD_REQUEST, "The path is missing or invalid.";
    INVALID_PATH_MAPPING = "invalid_path_mapping", BAD_REQUEST, "The remote path mapping is invalid.";
    INVALID_POSITION = "invalid_position", BAD_REQUEST, "The position is out of range.";
    INVALID_PREFERENCE = "invalid_preference", BAD_REQUEST, "The preference value is invalid.";
    INVALID_PREFERENCES = "invalid_preferences", BAD_REQUEST, "The preferences document is invalid.";
    INVALID_PRIORITY = "invalid_priority", BAD_REQUEST, "The priority is not one of the allowed values.";
    INVALID_PROFILE = "invalid_profile", BAD_REQUEST, "The quality profile is invalid.";
    INVALID_PROVIDER_FIELD = "invalid_provider_field", BAD_REQUEST, "A sign-in provider field is invalid; `details.field` names it and the message says why.";
    INVALID_QUALITY = "invalid_quality", BAD_REQUEST, "The quality definition is invalid.";
    INVALID_QUERY = "invalid_query", BAD_REQUEST, "The search query is invalid.";
    INVALID_QUERY_STRING = "invalid_query_string", BAD_REQUEST, "The query string is malformed.";
    INVALID_REASON = "invalid_reason", BAD_REQUEST, "The reason is not one of the allowed values.";
    INVALID_RELEASE_NAME = "invalid_release_name", BAD_REQUEST, "The release name is empty or too long.";
    INVALID_REPORT = "invalid_report", BAD_REQUEST, "The report names neither a request nor a job.";
    INVALID_REQUEST = "invalid_request", BAD_REQUEST, "The request for a title is invalid; `details.field` names the field.";
    INVALID_ROLE = "invalid_role", BAD_REQUEST, "The role is invalid.";
    INVALID_ROOT_PATH = "invalid_root_path", BAD_REQUEST, "The library root path is invalid.";
    INVALID_SCAN_INTERVAL = "invalid_scan_interval", BAD_REQUEST, "The scan interval is out of range.";
    INVALID_SCAN_SCHEDULE = "invalid_scan_schedule", BAD_REQUEST, "The library scan schedule is not a valid schedule.";
    INVALID_SCHEDULE = "invalid_schedule", BAD_REQUEST, "The schedule is not a valid interval or cron pattern.";
    INVALID_SEASON = "invalid_season", BAD_REQUEST, "The season is not a number.";
    INVALID_SEGMENTS = "invalid_segments", BAD_REQUEST, "The segment request is invalid; `details.field` names the field.";
    INVALID_SETTING = "invalid_setting", BAD_REQUEST, "The settings request is invalid.";
    DOTTED_SETTING_NAME = "dotted_setting_name", BAD_REQUEST, "A setting is named by its environment variable (`KOWNIP_*`), not by its dotted `admin.settings.*` name.";
    INVALID_SIZE_LIMITS = "invalid_size_limits", BAD_REQUEST, "The size limits are invalid.";
    INVALID_SORT = "invalid_sort", BAD_REQUEST, "The sort order is not one of the allowed values.";
    INVALID_STATE = "invalid_state", BAD_REQUEST, "The state filter is not one of the allowed values.";
    INVALID_STEP = "invalid_step", BAD_REQUEST, "The step is not one of the allowed values.";
    INVALID_SUBTITLE = "invalid_subtitle", BAD_REQUEST, "The subtitle track is invalid.";
    INVALID_TAG = "invalid_tag", BAD_REQUEST, "The tag filter is too long.";
    INVALID_TIME = "invalid_time", BAD_REQUEST, "A time is not an RFC 3339 time, or a needed time window is missing.";
    INVALID_TITLE = "invalid_title", BAD_REQUEST, "The title is too long.";
    INVALID_TTL = "invalid_ttl", BAD_REQUEST, "ttl_minutes must be 1 to 10080.";
    INVALID_USER = "invalid_user", BAD_REQUEST, "A user field is invalid.";
    INVALID_USERNAME = "invalid_username", BAD_REQUEST, "The username does not meet the rules.";
    INVALID_VALUE = "invalid_value", BAD_REQUEST, "A setting value is invalid.";
    INVALID_WIDTH = "invalid_width", BAD_REQUEST, "The image width `w` is not a positive integer.";
    INVALID_WINDOW = "invalid_window", BAD_REQUEST, "The time window is not a positive duration.";
    INVALID_YEAR = "invalid_year", BAD_REQUEST, "The year is not a four-digit year.";
    NOT_A_DIRECTORY = "not_a_directory", BAD_REQUEST, "The path is not a directory.";
    PASSKEY_REJECTED = "passkey_rejected", BAD_REQUEST, "The authenticator response was not accepted.";
    TOO_MANY_SHORTCUTS = "too_many_shortcuts", BAD_REQUEST, "The user keeps the most shortcuts allowed.";
    UNKNOWN_FORMAT = "unknown_format", BAD_REQUEST, "A score names a custom format that does not exist.";
    UNSAFE_ROOT = "unsafe_root", BAD_REQUEST, "Files are not deleted from the top of a disk.";
    // 401
    INVALID_CREDENTIALS = "invalid_credentials", UNAUTHORIZED, "The username or password is wrong.";
    INVALID_LOGIN_CODE = "invalid_login_code", UNAUTHORIZED, "The login code is invalid, used or expired.";
    UNAUTHENTICATED = "unauthenticated", UNAUTHORIZED, "No valid session was sent.";
    // 403
    FILES_NOT_WRITABLE = "files_not_writable", FORBIDDEN, "The server cannot write to the library folder.";
    FORBIDDEN = "forbidden", FORBIDDEN, "The operation needs an administrator.";
    DAV_NEEDS_HTTPS = "dav_needs_https", FORBIDDEN, "HTTPS is on and WebDAV was asked for on the plain HTTP port; use the https address.";
    FORBIDDEN_ORIGIN = "forbidden_origin", FORBIDDEN, "A page of another site sent the request: a WebSocket, or a POST, PUT, PATCH or DELETE under /api/ without a bearer token.";
    MISSING_PERMISSION = "missing_permission", FORBIDDEN, "The user lacks a permission the request needs; `details.permission` names it.";
    ONLINE_SEARCH_DISABLED = "online_search_disabled", FORBIDDEN, "Online search is turned off for users.";
    PASSWORD_SIGNIN_OFF = "password_signin_off", FORBIDDEN, "Password sign-in is off. Sign in with a passkey or a one-time code.";
    PERMISSION_DENIED = "permission_denied", FORBIDDEN, "The server may not read the path.";
    PUBLIC_URL_MISMATCH = "public_url_mismatch", FORBIDDEN, "Outside sign-ins start only from a page on KOWNIP_SERVER_PUBLIC_URL; `details.public_url` names it.";
    RECENT_SIGN_IN_REQUIRED = "recent_sign_in_required", FORBIDDEN, "The action (adding a passkey, creating a user, an access key or a login code, making a user an admin, setting a password, changing or verifying an email, changing a setting that controls access, adding or changing an app or its secrets, linking an outside account, changing a sign-in provider, approving or refusing a waiting account, unlinking a user's outside account) needs a sign-in in the last 10 minutes; confirm with POST /api/v1/auth/reauthenticate and retry.";
    // 404
    FILE_NOT_FOUND = "file_not_found", NOT_FOUND, "The file does not belong to the item.";
    NO_PREFERENCE = "no_preference", NOT_FOUND, "Nothing is stored for the preference.";
    NO_PROGRESS = "no_progress", NOT_FOUND, "No progress is stored for the item.";
    NOT_FOUND = "not_found", NOT_FOUND, "The resource does not exist; `details` names it.";
    PATH_NOT_FOUND = "path_not_found", NOT_FOUND, "The directory does not exist.";
    UNKNOWN_PREFERENCE = "unknown_preference", NOT_FOUND, "No preference has that name.";
    // 408
    BODY_TIMEOUT = "body_timeout", REQUEST_TIMEOUT, "The request body did not arrive in time.";
    // 409
    ALREADY_RUNNING = "already_running", CONFLICT, "The same job is already running.";
    ALREADY_SET_UP = "already_set_up", CONFLICT, "An administrator already exists.";
    CLIENT_HAS_DEPENDENTS = "client_has_dependents", CONFLICT, "Library files stream from the download client; choose `dependents=keep` or `dependents=redownload`. `details` has the counts.";
    CLIENT_IS_PUBLIC = "client_is_public", CONFLICT, "A public client has no secrets.";
    DETECTION_OFF = "detection_off", CONFLICT, "Intro and credits detection is off, or ffmpeg is missing.";
    DOWNLOAD_CLIENT_NAME_TAKEN = "download_client_name_taken", CONFLICT, "Another download client has that name.";
    EMAIL_TAKEN = "email_taken", CONFLICT, "Another user has this email address.";
    EXPORT_OFF = "export_off", CONFLICT, "The .strm export is off; turn on KOWNIP_EXPORT_STRM_ENABLED first.";
    FORMAT_NAME_TAKEN = "format_name_taken", CONFLICT, "Another custom format has that name.";
    GRAB_CLOSED = "grab_closed", CONFLICT, "The download is over; only an open download can be removed, paused or resumed.";
    GRAB_EXISTS = "grab_exists", CONFLICT, "The release is already being downloaded; `details.grab_id` names the grab.";
    HISTORY_NOT_FAILABLE = "history_not_failable", CONFLICT, "Only a grabbed or imported history row of a download can be marked failed.";
    INDEXER_LIMIT_REACHED = "indexer_limit_reached", CONFLICT, "The indexer's grab limit is used up, or it said its download limit is reached; `details.until` says when it frees up.";
    INDEXER_NAME_TAKEN = "indexer_name_taken", CONFLICT, "Another indexer has that name.";
    ISSUER_HAS_LINKS = "issuer_has_links", CONFLICT, "People have linked accounts from the issuer, so it cannot change; add a new provider instead.";
    ISSUER_TAKEN = "issuer_taken", CONFLICT, "Another sign-in provider uses the issuer.";
    JOB_INACTIVE = "job_inactive", CONFLICT, "The task's job was canceled or failed.";
    LAST_ADMIN = "last_admin", CONFLICT, "The change would leave no enabled administrator.";
    LAST_SIGN_IN_METHOD = "last_sign_in_method", CONFLICT, "The change would leave the account with no way to sign in.";
    FOLDER_TAKEN = "folder_taken", CONFLICT, "The target folder already holds files that are not the title's.";
    LIBRARY_BUSY = "library_busy", CONFLICT, "A scan, metadata refresh or title move holds the library.";
    LIBRARY_EXISTS = "library_exists", CONFLICT, "Another library uses this root path.";
    NO_DOWNLOAD_CLIENT = "no_download_client", CONFLICT, "No enabled download client takes the release's protocol, or none the title's tags allow.";
    NO_PROFILE = "no_profile", CONFLICT, "No quality profile exists to judge releases.";
    NO_PLAYABLE_FILE = "no_playable_file", CONFLICT, "The item has no file to play.";
    NOT_FAILED = "not_failed", CONFLICT, "The task is not failed.";
    NOT_IN_LIBRARY = "not_in_library", CONFLICT, "No library holds the title.";
    NOT_PAUSED = "not_paused", CONFLICT, "The job is not paused.";
    NOT_PROBED = "not_probed", CONFLICT, "The file has not been probed.";
    NOT_RUNNABLE = "not_runnable", CONFLICT, "The schedule starts no job; it is a listener such as the NFS export.";
    NOT_RUNNING = "not_running", CONFLICT, "The job is no longer active.";
    NOT_USENET_CLIENT = "not_usenet_client", CONFLICT, "Fast start is only for the built-in Usenet client.";
    OIDC_UNAVAILABLE = "oidc_unavailable", CONFLICT, "Signing in to other apps needs KOWNIP_SERVER_PUBLIC_URL set to an https address.";
    PASSKEY_EXISTS = "passkey_exists", CONFLICT, "The passkey is already registered.";
    PASSKEYS_UNAVAILABLE = "passkeys_unavailable", CONFLICT, "Passkeys are off. They need KOWNIP_ACCOUNTS_SIGNIN_METHODS both or passkey and KOWNIP_SERVER_PUBLIC_URL set to an https address with a host name.";
    PAUSE_UNSUPPORTED = "pause_unsupported", CONFLICT, "The download client cannot pause or resume the download, or it was deleted.";
    PATH_MAPPING_TAKEN = "path_mapping_taken", CONFLICT, "Another mapping has that host and remote folder.";
    PROFILE_NAME_TAKEN = "profile_name_taken", CONFLICT, "Another profile has that name.";
    PROVIDER_HAS_DEPENDENTS = "provider_has_dependents", CONFLICT, "People can sign in only with this provider; `details.count` says how many. Retry with `?dependents=remove`.";
    PROVIDER_LABEL_TAKEN = "provider_label_taken", CONFLICT, "Another sign-in provider has the label.";
    PUBLIC_URL_REQUIRED = "public_url_required", CONFLICT, "Outside sign-in needs KOWNIP_SERVER_PUBLIC_URL: the provider sends people back to it.";
    REQUEST_EXISTS = "request_exists", CONFLICT, "The film already has an open request in that library; `details.request_id` names it.";
    REQUEST_STATE = "request_state", CONFLICT, "The request is not in a state that allows this.";
    ROLE_NAME_TAKEN = "role_name_taken", CONFLICT, "Another role has that name.";
    ROLE_RESTRICTS_CLIENT = "role_restricts_client", CONFLICT, "The role is the last one an app lets sign in; remove it from the app first.";
    REAUTHENTICATION_REQUIRED = "reauthentication_required", CONFLICT, "The app asked the user to sign in again; sign in and retry.";
    SIGNIN_PROVIDER_OFF = "signin_provider_off", CONFLICT, "The sign-in provider is turned off.";
    TOO_MANY_SECRETS = "too_many_secrets", CONFLICT, "The client keeps the most secrets allowed.";
    USERNAME_TAKEN = "username_taken", CONFLICT, "Another user has that username.";
    USER_IN_ROOM = "user_in_room", CONFLICT, "The user is already in a Lounge Room.";
    // 413
    BODY_TOO_LARGE = "body_too_large", PAYLOAD_TOO_LARGE, "The request body is too large.";
    // 415
    UNSUPPORTED_MEDIA_TYPE = "unsupported_media_type", UNSUPPORTED_MEDIA_TYPE, "The request body is not sent as application/json.";
    // 422
    BAD_NAME = "bad_name", UNPROCESSABLE_ENTITY, "The Lounge Room name is invalid.";
    CANNOT_PLAY = "cannot_play", UNPROCESSABLE_ENTITY, "No playback plan fits the file and client.";
    NO_FILE = "no_file", UNPROCESSABLE_ENTITY, "The item has no playable file for a Lounge Room.";
    PROBE_FAILED = "probe_failed", UNPROCESSABLE_ENTITY, "The file could not be probed.";
    // 429
    ISSUES_FULL = "issues_full", TOO_MANY_REQUESTS, "The issue list is full until an admin resolves or deletes issues.";
    RATE_LIMITED = "rate_limited", TOO_MANY_REQUESTS, "Too many requests; wait for Retry-After.";
    TOO_MANY_ATTEMPTS = "too_many_attempts", TOO_MANY_REQUESTS, "Too many failed sign-ins; wait for Retry-After.";
    // 500
    FILES_NOT_DELETED = "files_not_deleted", INTERNAL_SERVER_ERROR, "Some files could not be deleted from disk; the title is kept and `details.failed` lists them.";
    INTERNAL = "internal", INTERNAL_SERVER_ERROR, "An internal error; the cause is in the server log.";
    // 501
    NOT_IMPLEMENTED = "not_implemented", NOT_IMPLEMENTED, "The feature is not configured on this server.";
    // 502
    DOWNLOAD_CLIENT_ERROR = "download_client_error", BAD_GATEWAY, "The download client failed or could not be reached.";
    INDEXER_ERROR = "indexer_error", BAD_GATEWAY, "The indexer failed or could not be reached.";
    PROVIDER_ERROR = "provider_error", BAD_GATEWAY, "No metadata provider answered.";
    SIGNIN_PROVIDER_UNREACHABLE = "signin_provider_unreachable", BAD_GATEWAY, "The sign-in provider could not be used; `details.class` says why.";
    // 503
    NO_PROVIDERS = "no_providers", SERVICE_UNAVAILABLE, "No metadata provider is configured.";
    PREPARING = "preparing", SERVICE_UNAVAILABLE, "The file is being prepared for its first play; retry after Retry-After.";
    SIGNIN_BUSY = "signin_busy", SERVICE_UNAVAILABLE, "Too many outside sign-ins are in progress; retry in a minute.";
    SOURCE_UNAVAILABLE = "source_unavailable", SERVICE_UNAVAILABLE, "The file streams from a download source that is not available now; `details.reason` says why.";
    TRANSCODE_BUSY = "transcode_busy", SERVICE_UNAVAILABLE, "Transcoding is at capacity.";
    UNHEALTHY = "unhealthy", SERVICE_UNAVAILABLE, "The database is unreachable.";
}
