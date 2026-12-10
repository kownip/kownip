//! The XML of the WebDAV server: the `207 Multi-Status` body of a PROPFIND,
//! the `propfind-finite-depth` error body, and the check of a PROPFIND
//! request body.

use std::fmt::Write as _;

use super::Props;
use crate::export::bytes;

/// The media type of every XML body the server sends.
pub const CONTENT_TYPE: &str = "application/xml; charset=utf-8";

/// The 403 body for a PROPFIND of depth infinity (RFC 4918 9.1).
pub const FINITE_DEPTH: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
     <D:error xmlns:D=\"DAV:\"><D:propfind-finite-depth/></D:error>\n";

/// Why a PROPFIND body is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodyError {
    /// Not well-formed XML (or it uses a DTD, which is not accepted).
    Malformed(String),
    /// Well-formed, but not a `DAV:propfind` element.
    NotPropfind,
}

/// Checks a PROPFIND request body. An empty body (or only white space) asks
/// for every property (RFC 4918 9.1). Otherwise it must be a well-formed
/// `<D:propfind>`; what it asks for (`allprop`, `prop`, `propname`) is not
/// read, since the server always answers its fixed property set.
pub fn check_propfind(body: &[u8]) -> Result<(), BodyError> {
    let Ok(text) = std::str::from_utf8(body) else {
        return Err(BodyError::Malformed("not UTF-8".to_string()));
    };
    if text.trim().is_empty() {
        return Ok(());
    }
    // A DTD is refused by the parser's defaults, so no entity expands.
    let document =
        roxmltree::Document::parse(text).map_err(|e| BodyError::Malformed(e.to_string()))?;
    let root = document.root_element();
    if root.tag_name().namespace() != Some("DAV:") || root.tag_name().name() != "propfind" {
        return Err(BodyError::NotPropfind);
    }
    Ok(())
}

/// The multistatus body listing `entries`, one `<D:response>` each.
pub fn multistatus(entries: &[Props]) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<D:multistatus xmlns:D=\"DAV:\">\n",
    );
    for entry in entries {
        response(&mut out, entry);
    }
    out.push_str("</D:multistatus>\n");
    out
}

/// One `<D:response>` with a single `200 OK` propstat.
fn response(out: &mut String, entry: &Props) {
    let _ = write!(
        out,
        "<D:response><D:href>{}</D:href><D:propstat><D:prop>",
        escape(&href(&entry.path, entry.collection))
    );
    let _ = write!(
        out,
        "<D:displayname>{}</D:displayname>",
        escape(entry.display_name())
    );
    if entry.collection {
        out.push_str("<D:resourcetype><D:collection/></D:resourcetype>");
    } else {
        out.push_str("<D:resourcetype/>");
    }
    if let Some(size) = entry.size {
        let _ = write!(out, "<D:getcontentlength>{size}</D:getcontentlength>");
    }
    if let Some(content_type) = entry.content_type {
        let _ = write!(
            out,
            "<D:getcontenttype>{}</D:getcontenttype>",
            escape(content_type)
        );
    }
    if let Some(modified) = entry.modified {
        if let Some(date) = bytes::http_date(modified) {
            let _ = write!(out, "<D:getlastmodified>{date}</D:getlastmodified>");
        }
        if let Some(date) = rfc3339(modified) {
            let _ = write!(out, "<D:creationdate>{date}</D:creationdate>");
        }
    }
    if let Some(etag) = &entry.etag {
        let _ = write!(out, "<D:getetag>{}</D:getetag>", escape(etag));
    }
    out.push_str("</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>\n");
}

/// The href of `path` (segments under `/dav/`): each segment escaped on its
/// own, so a `/`, `#`, `%` or space in a name stays part of it, and a
/// trailing `/` for a collection.
pub fn href(path: &[String], collection: bool) -> String {
    let mut out = String::from(super::PREFIX);
    for (i, segment) in path.iter().enumerate() {
        if i > 0 {
            out.push('/');
        }
        out.push_str(&bytes::segment(segment));
    }
    if collection && !path.is_empty() {
        out.push('/');
    }
    out
}

/// `at` as an RFC 3339 time in UTC (`2025-01-02T03:04:05Z`), or `None` for
/// the not-set time.
fn rfc3339(at: moss_platform::timestamp::Timestamp) -> Option<String> {
    if at.is_zero() {
        return None;
    }
    let date = chrono::DateTime::<chrono::Utc>::from_timestamp(at.0.div_euclid(1000), 0)?;
    Some(date.format("%Y-%m-%dT%H:%M:%SZ").to_string())
}

/// `text` escaped for XML character data and attribute values. A character
/// XML 1.0 cannot carry at all (a control character other than tab and line
/// ends, U+FFFE, U+FFFF) becomes U+FFFD; hrefs are percent-escaped, so they
/// keep the exact name.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if c < ' ' || c == '\u{FFFE}' || c == '\u{FFFF}' => out.push('\u{FFFD}'),
            c => out.push(c),
        }
    }
    out
}
