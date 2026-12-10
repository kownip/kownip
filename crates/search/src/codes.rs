//! The error codes of search (see `moss_platform::api::codes`).

moss_platform::error_codes! {
    // 403
    ONLINE_SEARCH_DISABLED = "online_search_disabled", FORBIDDEN, "Online search is turned off for users.";
    // 502
    PROVIDER_ERROR = "provider_error", BAD_GATEWAY, "No metadata provider answered.";
    // 503
    NO_PROVIDERS = "no_providers", SERVICE_UNAVAILABLE, "No metadata provider is configured.";
}
