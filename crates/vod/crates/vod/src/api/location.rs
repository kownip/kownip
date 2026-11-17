//! Location (stage 5b, docs/api.md §4/§6).
//!
//! The stream selection travels in the URL, so Location is a pure string
//! builder: the media server can sign the returned path and the manifest it
//! names carries exactly that selection. The path has no leading slash and no
//! mount prefix; the caller prepends its own origin and mount.
//!
//! The token vocabulary is the handler's own:
//!
//! ```text
//! hls+mpegts  hls/<id>/master[-v<V>][-a<A>| -da<A>].m3u8
//! hls+fmp4    hlsfmp4/<id>/master...
//! dash+*      dash/<id>/manifest...mpd
//! ```
use super::capability::{check_audio_transcode_target, check_transcode_target};
use super::types::*;
use crate::capability;
use crate::error::{Error, Result};
use crate::verr;

/// PathEscape escapes a string as one URL path segment, byte for byte like
/// Go's `url.PathEscape`.
pub fn path_escape(id: &str) -> String {
    path_escape_bytes(id.as_bytes())
}

/// [`path_escape`] over raw ID bytes. Go escapes an invalid UTF-8 byte as
/// `%NN`, so a non-UTF-8 item ID yields the same path here.
pub fn path_escape_bytes(id: &[u8]) -> String {
    let mut out = String::with_capacity(id.len());
    for &b in id {
        let keep = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~')
            || matches!(b, b'$' | b'&' | b'+' | b':' | b'=' | b'@');
        if keep {
            out.push(b as char);
        } else {
            out.push('%');
            out.push_str(&format!("{b:02X}"));
        }
    }
    out
}

/// Location returns the relative path of the manifest for id and t, e.g.
/// "hls/9f3a/master-v1-a2.m3u8". The ID is escaped as one path segment; `id`
/// may be any bytes (a non-UTF-8 Unix name).
pub fn location(id: impl AsRef<[u8]>, target: &Target) -> Result<String> {
    if !capability::valid(&target.protocol, &target.packager) {
        return Err(Error::wrap(
            format!(
                "{}: {}+{} target",
                verr::ERR_UNSUPPORTED_FORMAT.message(),
                target.protocol,
                target.packager
            ),
            &verr::ERR_UNSUPPORTED_FORMAT,
        ));
    }
    for (name, n) in [
        ("video", target.video),
        ("audio", target.audio),
        ("subtitle", target.subtitle),
    ] {
        if n < 0 {
            return Err(Error::new(format!("vod: negative {name} track number {n}")));
        }
    }
    if target.transcode.is_some() {
        if target.audio_transcode.is_some() {
            return Err(Error::new(
                "vod: a target cannot set both Transcode and AudioTranscode",
            ));
        }
        check_transcode_target(target)?;
    }
    if target.audio_transcode.is_some() {
        check_audio_transcode_target(target)?;
    }
    let (dir, mut name, ext) = match target.protocol.as_str() {
        PROTOCOL_HLS => {
            let dir = if target.packager == PACKAGER_FMP4 {
                "hlsfmp4"
            } else {
                "hls"
            };
            (dir, "master".to_string(), ".m3u8")
        }
        PROTOCOL_DASH => ("dash", "manifest".to_string(), ".mpd"),
        _ => ("", String::new(), ""),
    };

    if target.video > 0 {
        name.push_str(&format!("-v{}", target.video));
    }
    if target.audio > 0 {
        if target.only_selected || target.transcode.is_some() || target.audio_transcode.is_some() {
            name.push_str(&format!("-a{}", target.audio));
        } else {
            name.push_str(&format!("-da{}", target.audio));
        }
    }
    if target.subtitle > 0 {
        // OnlySelected narrows the manifest with t<N>; otherwise the track stays
        // listed and dt<N> makes it the default (task B1b).
        if target.only_selected || target.audio_transcode.is_some() {
            name.push_str(&format!("-t{}", target.subtitle));
        } else {
            name.push_str(&format!("-dt{}", target.subtitle));
        }
    }
    if let Some(spec) = &target.transcode {
        name.push('-');
        name.push_str(&spec.to_spec().token());
    }
    if let Some(spec) = &target.audio_transcode {
        name.push('-');
        name.push_str(&spec.to_spec().audio_token());
    }
    Ok(format!(
        "{dir}/{}/{name}{ext}",
        path_escape_bytes(id.as_ref())
    ))
}
