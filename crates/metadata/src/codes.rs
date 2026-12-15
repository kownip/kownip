//! The error codes of metadata (see `moss_platform::api::codes`).

moss_platform::error_codes! {
    // 400
    INVALID_SEGMENTS = "invalid_segments", BAD_REQUEST, "The segment request is invalid; `details.field` names the field.";
    // 409
    FRAMES_UNREADABLE = "frames_unreadable", CONFLICT, "The pictures of the file cannot be read: it has no video track, or ffmpeg failed.";
    DETECTION_OFF = "detection_off", CONFLICT, "Intro and credits detection is off, or ffmpeg is missing.";
    NOT_PROBED = "not_probed", CONFLICT, "The file has not been probed.";
}
