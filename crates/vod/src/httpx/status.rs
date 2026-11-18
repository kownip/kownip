use crate::{error::Error, source, verr};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusError {
    pub code: u16,
    pub retry_after: u32,
}

fn status_error(
    code: u16,
    message: impl Into<String>,
    retry_after: u32,
    cause: Option<&Error>,
) -> Error {
    let message = message.into();
    let status = StatusError { code, retry_after };
    match (code == 404, cause) {
        (true, Some(cause)) if !cause.is(&source::ERR_NOT_FOUND) => {
            let combined = Error::wrap_all(
                message.clone(),
                &[cause.clone(), source::ERR_NOT_FOUND.clone()],
            );
            Error::value_wrap(message, status, &combined)
        }
        (true, Some(cause)) => Error::value_wrap(message, status, cause),
        (true, None) => Error::value_wrap(message, status, &source::ERR_NOT_FOUND),
        (false, Some(cause)) => Error::value_wrap(message, status, cause),
        (false, None) => Error::value(message, status),
    }
}
pub fn bad_request(message: impl Into<String>) -> Error {
    status_error(400, message, 0, None)
}
pub fn not_found(message: impl Into<String>) -> Error {
    status_error(404, message, 0, None)
}
pub fn unsupported_format(message: impl Into<String>) -> Error {
    status_error(404, message, 0, Some(&verr::ERR_UNSUPPORTED_FORMAT))
}
pub fn unsupported_transcode(message: impl Into<String>) -> Error {
    unsupported_format(message)
}
pub fn unsupported_codec_error(code: u16, message: impl Into<String>) -> Error {
    status_error(code, message, 0, Some(&verr::ERR_UNSUPPORTED_CODEC))
}
pub fn retryable(code: u16, seconds: u32, message: impl Into<String>) -> Error {
    status_error(code, message, seconds, None)
}
pub fn bad_gateway(message: impl Into<String>) -> Error {
    status_error(502, message, 0, None)
}
pub fn not_implemented(message: impl Into<String>) -> Error {
    status_error(501, message, 0, None)
}
pub fn range_not_satisfiable() -> Error {
    status_error(416, "requested range not satisfiable", 0, None)
}
pub fn unavailable(message: impl Into<String>) -> Error {
    status_error(503, message, 0, None)
}
pub fn status_code(error: &Error) -> u16 {
    error.direct_value::<StatusError>().map_or(500, |e| e.code)
}
pub fn retry_after(error: &Error) -> u32 {
    error
        .downcast_ref::<StatusError>()
        .map_or(0, |e| e.retry_after)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn status_preserves_error_classes() {
        let missing = not_found("missing");
        assert_eq!(status_code(&missing), 404);
        assert!(missing.is(&source::ERR_NOT_FOUND));
        assert_eq!(missing.message(), "missing");
        let format = unsupported_format("failed to identify the file format");
        assert_eq!(status_code(&format), 404);
        assert!(format.is(&source::ERR_NOT_FOUND));
        assert!(format.is(&verr::ERR_UNSUPPORTED_FORMAT));
        for code in [400, 404] {
            let codec = unsupported_codec_error(code, "no matching streams were found");
            assert_eq!(status_code(&codec), code);
            assert!(codec.is(&verr::ERR_UNSUPPORTED_CODEC));
            assert_eq!(codec.is(&source::ERR_NOT_FOUND), code == 404);
        }
        let busy = retryable(503, 3, "busy");
        assert_eq!(status_code(&busy), 503);
        assert_eq!(retry_after(&busy), 3);
        assert_eq!(status_code(&Error::new("other")), 500);
    }
}
