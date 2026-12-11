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
