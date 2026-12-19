//! The error codes of the catalog (see `moss_platform::api::codes`).

moss_platform::error_codes! {
    // 400
    EMPTY_PATCH = "empty_patch", BAD_REQUEST, "The patch sets no field.";
    INVALID_COLLECTION_ID = "invalid_collection_id", BAD_REQUEST, "The collection filter is too long.";
    INVALID_DATE = "invalid_date", BAD_REQUEST, "A date is missing or is not a calendar date (YYYY-MM-DD), or the last date is before the first or too far after it.";
    INVALID_GENRE = "invalid_genre", BAD_REQUEST, "The genre filter is too long.";
    INVALID_ID = "invalid_id", BAD_REQUEST, "The id in the body does not match the path.";
    INVALID_ITEMS = "invalid_items", BAD_REQUEST, "The import holds too few or too many folders.";
    INVALID_LIBRARY_ID = "invalid_library_id", BAD_REQUEST, "The library filter is invalid.";
    INVALID_MIN_ITEMS = "invalid_min_items", BAD_REQUEST, "min_items is out of range.";
    INVALID_OFFSET = "invalid_offset", BAD_REQUEST, "The offset is not a whole number of 0 or more, or came with a cursor.";
    INVALID_PATH = "invalid_path", BAD_REQUEST, "The path is missing or invalid.";
    INVALID_POSITION = "invalid_position", BAD_REQUEST, "The position is out of range.";
    INVALID_ROOT_PATH = "invalid_root_path", BAD_REQUEST, "The library root path is invalid.";
    INVALID_SCAN_INTERVAL = "invalid_scan_interval", BAD_REQUEST, "The scan interval is out of range.";
    INVALID_SCAN_SCHEDULE = "invalid_scan_schedule", BAD_REQUEST, "The library scan schedule is not a valid schedule.";
    INVALID_SEASON = "invalid_season", BAD_REQUEST, "The season is not a number.";
    INVALID_SORT = "invalid_sort", BAD_REQUEST, "The sort order is not one of the allowed values.";
    INVALID_TAG = "invalid_tag", BAD_REQUEST, "The tag filter is too long.";
    INVALID_WIDTH = "invalid_width", BAD_REQUEST, "The image width `w` is not a positive integer.";
    INVALID_YEAR = "invalid_year", BAD_REQUEST, "The year is not a four-digit year.";
    NOT_A_DIRECTORY = "not_a_directory", BAD_REQUEST, "The path is not a directory.";
    TOO_MANY_SHORTCUTS = "too_many_shortcuts", BAD_REQUEST, "The user keeps the most shortcuts allowed.";
    UNSAFE_ROOT = "unsafe_root", BAD_REQUEST, "Files are not deleted from the top of a disk.";
    // 403
    FILES_NOT_WRITABLE = "files_not_writable", FORBIDDEN, "The server cannot write to the library folder.";
    PERMISSION_DENIED = "permission_denied", FORBIDDEN, "The server may not read the path.";
    // 404
    PATH_NOT_FOUND = "path_not_found", NOT_FOUND, "The directory does not exist.";
    // 409
    LIBRARY_BUSY = "library_busy", CONFLICT, "A scan, metadata refresh or title move holds the library.";
    LIBRARY_EXISTS = "library_exists", CONFLICT, "Another library uses this root path.";
    // 500
    FILES_NOT_DELETED = "files_not_deleted", INTERNAL_SERVER_ERROR, "Some files could not be deleted from disk; the title is kept and `details.failed` lists them.";
}
