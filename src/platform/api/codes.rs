//! The registry of error codes. Every `error.code` the API sends is one
//! variant here, with its default status and a one-line meaning. The spec's
//! `ErrorCode` enum is generated from this list (see the tests).

use ::http::StatusCode;

macro_rules! codes {
    ($($variant:ident = $slug:literal, $status:ident, $meaning:literal;)*) => {
        /// A stable, machine-readable error code. Clients branch on its slug.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum ErrorCode {
            $(
                #[doc = $meaning]
                $variant,
            )*
        }

        impl ErrorCode {
            /// Every code, in registry order.
            pub const ALL: &'static [ErrorCode] = &[$(ErrorCode::$variant,)*];

            /// The slug sent as `error.code`.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(ErrorCode::$variant => $slug,)*
                }
            }

            /// The status this code is sent with.
            pub const fn status(self) -> StatusCode {
                match self {
                    $(ErrorCode::$variant => StatusCode::$status,)*
                }
            }

            /// What the code means, in one line.
            pub const fn meaning(self) -> &'static str {
                match self {
                    $(ErrorCode::$variant => $meaning,)*
                }
            }
        }
    };
}

codes! {
    // 400
    EmptyPatch = "empty_patch", BAD_REQUEST, "The patch sets no field.";
    InvalidAccess = "invalid_access", BAD_REQUEST, "A replace request left out a required list.";
    InvalidAfter = "invalid_after", BAD_REQUEST, "The `after` value is not a non-negative integer.";
    InvalidClient = "invalid_client", BAD_REQUEST, "A field of the client info is too long.";
    InvalidClientName = "invalid_client_name", BAD_REQUEST, "The client name is too long.";
    InvalidClientField = "invalid_client_field", BAD_REQUEST, "A client field is invalid; the message names it.";
    InvalidCollectionId = "invalid_collection_id", BAD_REQUEST, "The collection filter is too long.";
    InvalidCursor = "invalid_cursor", BAD_REQUEST, "The pagination cursor is malformed.";
    InvalidDependents = "invalid_dependents", BAD_REQUEST, "The `dependents` value is not one the route allows (`keep` or `redownload`; `remove` for a sign-in provider).";
    InvalidDownloadClient = "invalid_download_client", BAD_REQUEST, "The download client settings are invalid.";
    InvalidEmail = "invalid_email", BAD_REQUEST, "The email address is not valid.";
    InvalidFormat = "invalid_format", BAD_REQUEST, "The custom format is invalid.";
    InvalidGenre = "invalid_genre", BAD_REQUEST, "The genre filter is too long.";
    InvalidGrab = "invalid_grab", BAD_REQUEST, "The release to grab is invalid.";
    InvalidId = "invalid_id", BAD_REQUEST, "The id in the body does not match the path.";
    InvalidIndexer = "invalid_indexer", BAD_REQUEST, "The indexer settings are invalid.";
    InvalidItems = "invalid_items", BAD_REQUEST, "The import holds too few or too many folders.";
    InvalidJson = "invalid_json", BAD_REQUEST, "The JSON body is malformed or has unknown fields.";
    InvalidKind = "invalid_kind", BAD_REQUEST, "The kind is not one of the allowed values.";
    InvalidLastEventId = "invalid_last_event_id", BAD_REQUEST, "Last-Event-ID is not a non-negative integer.";
    InvalidLevel = "invalid_level", BAD_REQUEST, "The log level is not one of the allowed values.";
    InvalidLibraryId = "invalid_library_id", BAD_REQUEST, "The library filter is invalid.";
    InvalidLimit = "invalid_limit", BAD_REQUEST, "The page size is out of range.";
    InvalidMinItems = "invalid_min_items", BAD_REQUEST, "min_items is out of range.";
    InvalidName = "invalid_name", BAD_REQUEST, "The name is empty or too long.";
    InvalidNaming = "invalid_naming", BAD_REQUEST, "The naming settings break a rule; `details` lists every violation.";
    InvalidNote = "invalid_note", BAD_REQUEST, "The note is too long.";
    InvalidPasskeyName = "invalid_passkey_name", BAD_REQUEST, "The passkey name must be 1 to 64 characters.";
    InvalidPassword = "invalid_password", BAD_REQUEST, "The new password does not meet the rules.";
    InvalidPath = "invalid_path", BAD_REQUEST, "The path is missing or invalid.";
    InvalidPathMapping = "invalid_path_mapping", BAD_REQUEST, "The remote path mapping is invalid.";
    InvalidPosition = "invalid_position", BAD_REQUEST, "The position is out of range.";
    InvalidPreference = "invalid_preference", BAD_REQUEST, "The preference value is invalid.";
    InvalidPreferences = "invalid_preferences", BAD_REQUEST, "The preferences document is invalid.";
    InvalidPriority = "invalid_priority", BAD_REQUEST, "The priority is not one of the allowed values.";
    InvalidProfile = "invalid_profile", BAD_REQUEST, "The quality profile is invalid.";
    InvalidProviderField = "invalid_provider_field", BAD_REQUEST, "A sign-in provider field is invalid; `details.field` names it and the message says why.";
    InvalidQuality = "invalid_quality", BAD_REQUEST, "The quality definition is invalid.";
    InvalidQuery = "invalid_query", BAD_REQUEST, "The search query is invalid.";
    InvalidQueryString = "invalid_query_string", BAD_REQUEST, "The query string is malformed.";
    InvalidReason = "invalid_reason", BAD_REQUEST, "The reason is not one of the allowed values.";
    InvalidReleaseName = "invalid_release_name", BAD_REQUEST, "The release name is empty or too long.";
    InvalidReport = "invalid_report", BAD_REQUEST, "The report names neither a request nor a job.";
    InvalidRequest = "invalid_request", BAD_REQUEST, "The request for a title is invalid; `details.field` names the field.";
    InvalidRole = "invalid_role", BAD_REQUEST, "The role is invalid.";
    InvalidRootPath = "invalid_root_path", BAD_REQUEST, "The library root path is invalid.";
    InvalidScanInterval = "invalid_scan_interval", BAD_REQUEST, "The scan interval is out of range.";
    InvalidScanSchedule = "invalid_scan_schedule", BAD_REQUEST, "The library scan schedule is not a valid schedule.";
    InvalidSchedule = "invalid_schedule", BAD_REQUEST, "The schedule is not a valid interval or cron pattern.";
    InvalidSeason = "invalid_season", BAD_REQUEST, "The season is not a number.";
    InvalidSegments = "invalid_segments", BAD_REQUEST, "The segment request is invalid; `details.field` names the field.";
    InvalidSetting = "invalid_setting", BAD_REQUEST, "The settings request is invalid.";
    DottedSettingName = "dotted_setting_name", BAD_REQUEST, "A setting is named by its environment variable (`KOWNIP_*`), not by its dotted `admin.settings.*` name.";
    InvalidSizeLimits = "invalid_size_limits", BAD_REQUEST, "The size limits are invalid.";
    InvalidSort = "invalid_sort", BAD_REQUEST, "The sort order is not one of the allowed values.";
    InvalidState = "invalid_state", BAD_REQUEST, "The state filter is not one of the allowed values.";
    InvalidStep = "invalid_step", BAD_REQUEST, "The step is not one of the allowed values.";
    InvalidSubtitle = "invalid_subtitle", BAD_REQUEST, "The subtitle track is invalid.";
    InvalidTag = "invalid_tag", BAD_REQUEST, "The tag filter is too long.";
    InvalidTime = "invalid_time", BAD_REQUEST, "A time is not an RFC 3339 time, or a needed time window is missing.";
    InvalidTitle = "invalid_title", BAD_REQUEST, "The title is too long.";
    InvalidTtl = "invalid_ttl", BAD_REQUEST, "ttl_minutes must be 1 to 10080.";
    InvalidUser = "invalid_user", BAD_REQUEST, "A user field is invalid.";
    InvalidUsername = "invalid_username", BAD_REQUEST, "The username does not meet the rules.";
    InvalidValue = "invalid_value", BAD_REQUEST, "A setting value is invalid.";
    InvalidWidth = "invalid_width", BAD_REQUEST, "The image width `w` is not a positive integer.";
    InvalidWindow = "invalid_window", BAD_REQUEST, "The time window is not a positive duration.";
    InvalidYear = "invalid_year", BAD_REQUEST, "The year is not a four-digit year.";
    NotADirectory = "not_a_directory", BAD_REQUEST, "The path is not a directory.";
    PasskeyRejected = "passkey_rejected", BAD_REQUEST, "The authenticator response was not accepted.";
    TooManyShortcuts = "too_many_shortcuts", BAD_REQUEST, "The user keeps the most shortcuts allowed.";
    UnknownFormat = "unknown_format", BAD_REQUEST, "A score names a custom format that does not exist.";
    UnsafeRoot = "unsafe_root", BAD_REQUEST, "Files are not deleted from the top of a disk.";
    // 401
    InvalidCredentials = "invalid_credentials", UNAUTHORIZED, "The username or password is wrong.";
    InvalidLoginCode = "invalid_login_code", UNAUTHORIZED, "The login code is invalid, used or expired.";
    Unauthenticated = "unauthenticated", UNAUTHORIZED, "No valid session was sent.";
    // 403
    FilesNotWritable = "files_not_writable", FORBIDDEN, "The server cannot write to the library folder.";
    Forbidden = "forbidden", FORBIDDEN, "The operation needs an administrator.";
    DavNeedsHttps = "dav_needs_https", FORBIDDEN, "HTTPS is on and WebDAV was asked for on the plain HTTP port; use the https address.";
    ForbiddenOrigin = "forbidden_origin", FORBIDDEN, "A page of another site sent the request: a WebSocket, or a POST, PUT, PATCH or DELETE under /api/ without a bearer token.";
    MissingPermission = "missing_permission", FORBIDDEN, "The user lacks a permission the request needs; `details.permission` names it.";
    OnlineSearchDisabled = "online_search_disabled", FORBIDDEN, "Online search is turned off for users.";
    PasswordSigninOff = "password_signin_off", FORBIDDEN, "Password sign-in is off. Sign in with a passkey or a one-time code.";
    PermissionDenied = "permission_denied", FORBIDDEN, "The server may not read the path.";
    PublicUrlMismatch = "public_url_mismatch", FORBIDDEN, "Outside sign-ins start only from a page on KOWNIP_SERVER_PUBLIC_URL; `details.public_url` names it.";
    RecentSignInRequired = "recent_sign_in_required", FORBIDDEN, "The action (adding a passkey, creating a user, an access key or a login code, making a user an admin, setting a password, changing or verifying an email, changing a setting that controls access, adding or changing an app or its secrets, linking an outside account, changing a sign-in provider, approving or refusing a waiting account, unlinking a user's outside account) needs a sign-in in the last 10 minutes; confirm with POST /api/v1/auth/reauthenticate and retry.";
    // 404
    FileNotFound = "file_not_found", NOT_FOUND, "The file does not belong to the item.";
    NoPreference = "no_preference", NOT_FOUND, "Nothing is stored for the preference.";
    NoProgress = "no_progress", NOT_FOUND, "No progress is stored for the item.";
    NotFound = "not_found", NOT_FOUND, "The resource does not exist; `details` names it.";
    PathNotFound = "path_not_found", NOT_FOUND, "The directory does not exist.";
    UnknownPreference = "unknown_preference", NOT_FOUND, "No preference has that name.";
    // 408
    BodyTimeout = "body_timeout", REQUEST_TIMEOUT, "The request body did not arrive in time.";
    // 409
    AlreadyRunning = "already_running", CONFLICT, "The same job is already running.";
    AlreadySetUp = "already_set_up", CONFLICT, "An administrator already exists.";
    ClientHasDependents = "client_has_dependents", CONFLICT, "Library files stream from the download client; choose `dependents=keep` or `dependents=redownload`. `details` has the counts.";
    ClientIsPublic = "client_is_public", CONFLICT, "A public client has no secrets.";
    DetectionOff = "detection_off", CONFLICT, "Intro and credits detection is off, or ffmpeg is missing.";
    DownloadClientNameTaken = "download_client_name_taken", CONFLICT, "Another download client has that name.";
    EmailTaken = "email_taken", CONFLICT, "Another user has this email address.";
    ExportOff = "export_off", CONFLICT, "The .strm export is off; turn on KOWNIP_EXPORT_STRM_ENABLED first.";
    FormatNameTaken = "format_name_taken", CONFLICT, "Another custom format has that name.";
    GrabClosed = "grab_closed", CONFLICT, "The download is over; only an open download can be removed, paused or resumed.";
    GrabExists = "grab_exists", CONFLICT, "The release is already being downloaded; `details.grab_id` names the grab.";
    HistoryNotFailable = "history_not_failable", CONFLICT, "Only a grabbed or imported history row of a download can be marked failed.";
    IndexerLimitReached = "indexer_limit_reached", CONFLICT, "The indexer's grab limit is used up, or it said its download limit is reached; `details.until` says when it frees up.";
    IndexerNameTaken = "indexer_name_taken", CONFLICT, "Another indexer has that name.";
    IssuerHasLinks = "issuer_has_links", CONFLICT, "People have linked accounts from the issuer, so it cannot change; add a new provider instead.";
    IssuerTaken = "issuer_taken", CONFLICT, "Another sign-in provider uses the issuer.";
    JobInactive = "job_inactive", CONFLICT, "The task's job was canceled or failed.";
    LastAdmin = "last_admin", CONFLICT, "The change would leave no enabled administrator.";
    LastSignInMethod = "last_sign_in_method", CONFLICT, "The change would leave the account with no way to sign in.";
    FolderTaken = "folder_taken", CONFLICT, "The target folder already holds files that are not the title's.";
    LibraryBusy = "library_busy", CONFLICT, "A scan, metadata refresh or title move holds the library.";
    LibraryExists = "library_exists", CONFLICT, "Another library uses this root path.";
    NoDownloadClient = "no_download_client", CONFLICT, "No enabled download client takes the release's protocol, or none the title's tags allow.";
    NoProfile = "no_profile", CONFLICT, "No quality profile exists to judge releases.";
    NoPlayableFile = "no_playable_file", CONFLICT, "The item has no file to play.";
    NotFailed = "not_failed", CONFLICT, "The task is not failed.";
    NotInLibrary = "not_in_library", CONFLICT, "No library holds the title.";
    NotPaused = "not_paused", CONFLICT, "The job is not paused.";
    NotProbed = "not_probed", CONFLICT, "The file has not been probed.";
    NotRunnable = "not_runnable", CONFLICT, "The schedule starts no job; it is a listener such as the NFS export.";
    NotRunning = "not_running", CONFLICT, "The job is no longer active.";
    NotUsenetClient = "not_usenet_client", CONFLICT, "Fast start is only for the built-in Usenet client.";
    OidcUnavailable = "oidc_unavailable", CONFLICT, "Signing in to other apps needs KOWNIP_SERVER_PUBLIC_URL set to an https address.";
    PasskeyExists = "passkey_exists", CONFLICT, "The passkey is already registered.";
    PasskeysUnavailable = "passkeys_unavailable", CONFLICT, "Passkeys are off. They need KOWNIP_ACCOUNTS_SIGNIN_METHODS both or passkey and KOWNIP_SERVER_PUBLIC_URL set to an https address with a host name.";
    PauseUnsupported = "pause_unsupported", CONFLICT, "The download client cannot pause or resume the download, or it was deleted.";
    PathMappingTaken = "path_mapping_taken", CONFLICT, "Another mapping has that host and remote folder.";
    ProfileNameTaken = "profile_name_taken", CONFLICT, "Another profile has that name.";
    ProviderHasDependents = "provider_has_dependents", CONFLICT, "People can sign in only with this provider; `details.count` says how many. Retry with `?dependents=remove`.";
    ProviderLabelTaken = "provider_label_taken", CONFLICT, "Another sign-in provider has the label.";
    PublicUrlRequired = "public_url_required", CONFLICT, "Outside sign-in needs KOWNIP_SERVER_PUBLIC_URL: the provider sends people back to it.";
    RequestExists = "request_exists", CONFLICT, "The film already has an open request in that library; `details.request_id` names it.";
    RequestState = "request_state", CONFLICT, "The request is not in a state that allows this.";
    RoleNameTaken = "role_name_taken", CONFLICT, "Another role has that name.";
    RoleRestrictsClient = "role_restricts_client", CONFLICT, "The role is the last one an app lets sign in; remove it from the app first.";
    ReauthenticationRequired = "reauthentication_required", CONFLICT, "The app asked the user to sign in again; sign in and retry.";
    SigninProviderOff = "signin_provider_off", CONFLICT, "The sign-in provider is turned off.";
    TooManySecrets = "too_many_secrets", CONFLICT, "The client keeps the most secrets allowed.";
    UsernameTaken = "username_taken", CONFLICT, "Another user has that username.";
    UserInRoom = "user_in_room", CONFLICT, "The user is already in a Lounge Room.";
    // 413
    BodyTooLarge = "body_too_large", PAYLOAD_TOO_LARGE, "The request body is too large.";
    // 415
    UnsupportedMediaType = "unsupported_media_type", UNSUPPORTED_MEDIA_TYPE, "The request body is not sent as application/json.";
    // 422
    BadName = "bad_name", UNPROCESSABLE_ENTITY, "The Lounge Room name is invalid.";
    CannotPlay = "cannot_play", UNPROCESSABLE_ENTITY, "No playback plan fits the file and client.";
    NoFile = "no_file", UNPROCESSABLE_ENTITY, "The item has no playable file for a Lounge Room.";
    ProbeFailed = "probe_failed", UNPROCESSABLE_ENTITY, "The file could not be probed.";
    // 429
    IssuesFull = "issues_full", TOO_MANY_REQUESTS, "The issue list is full until an admin resolves or deletes issues.";
    RateLimited = "rate_limited", TOO_MANY_REQUESTS, "Too many requests; wait for Retry-After.";
    TooManyAttempts = "too_many_attempts", TOO_MANY_REQUESTS, "Too many failed sign-ins; wait for Retry-After.";
    // 500
    FilesNotDeleted = "files_not_deleted", INTERNAL_SERVER_ERROR, "Some files could not be deleted from disk; the title is kept and `details.failed` lists them.";
    Internal = "internal", INTERNAL_SERVER_ERROR, "An internal error; the cause is in the server log.";
    // 501
    NotImplemented = "not_implemented", NOT_IMPLEMENTED, "The feature is not configured on this server.";
    // 502
    DownloadClientError = "download_client_error", BAD_GATEWAY, "The download client failed or could not be reached.";
    IndexerError = "indexer_error", BAD_GATEWAY, "The indexer failed or could not be reached.";
    ProviderError = "provider_error", BAD_GATEWAY, "No metadata provider answered.";
    SigninProviderUnreachable = "signin_provider_unreachable", BAD_GATEWAY, "The sign-in provider could not be used; `details.class` says why.";
    // 503
    NoProviders = "no_providers", SERVICE_UNAVAILABLE, "No metadata provider is configured.";
    Preparing = "preparing", SERVICE_UNAVAILABLE, "The file is being prepared for its first play; retry after Retry-After.";
    SigninBusy = "signin_busy", SERVICE_UNAVAILABLE, "Too many outside sign-ins are in progress; retry in a minute.";
    SourceUnavailable = "source_unavailable", SERVICE_UNAVAILABLE, "The file streams from a download source that is not available now; `details.reason` says why.";
    TranscodeBusy = "transcode_busy", SERVICE_UNAVAILABLE, "Transcoding is at capacity.";
    Unhealthy = "unhealthy", SERVICE_UNAVAILABLE, "The database is unreachable.";
}

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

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
