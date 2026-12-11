use super::not_found;
use crate::error::Result;
pub const MAX_ATTACHMENT_BYTES: i64 = 64 << 20;
pub const DEFAULT_ATTACHMENT_MIME: &str = "application/octet-stream";
pub fn check_attachment_size(size: i64) -> Result<()> {
    if !(0..=MAX_ATTACHMENT_BYTES).contains(&size) {
        return Err(not_found(format!(
            "attachment payload of {size} bytes is not served (limit {MAX_ATTACHMENT_BYTES})"
        )));
    }
    Ok(())
}
pub fn attachment_mime(mime: &str) -> &str {
    if mime.is_empty() {
        DEFAULT_ATTACHMENT_MIME
    } else {
        mime
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn size_and_mime() {
        assert_eq!(attachment_mime("font/ttf"), "font/ttf");
        assert_eq!(attachment_mime(""), DEFAULT_ATTACHMENT_MIME);
        for n in [0, 1, MAX_ATTACHMENT_BYTES] {
            assert!(check_attachment_size(n).is_ok());
        }
        for n in [-1, MAX_ATTACHMENT_BYTES + 1] {
            assert_eq!(
                super::super::status_code(&check_attachment_size(n).unwrap_err()),
                404
            );
        }
    }
}
