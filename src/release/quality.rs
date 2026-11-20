//! The quality of a release: source, resolution and modifier, and the fixed
//! list of named qualities they combine into.

use std::fmt;

/// Where the video came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Source {
    /// No source word in the name.
    #[default]
    Unknown,
    /// Filmed in a cinema.
    Cam,
    /// Filmed in a cinema with a direct audio feed.
    Telesync,
    /// Copied from a film print.
    Telecine,
    /// An unfinished cut.
    Workprint,
    /// A screener copy (DVD or Blu-ray screener).
    Screener,
    /// A regional (R5) release.
    Regional,
    /// A standard-definition TV capture (PDTV, SDTV, DSR, TVRip).
    Sdtv,
    /// An HD TV capture.
    Hdtv,
    /// A DVD, or a rip of one.
    Dvd,
    /// A file downloaded from a streaming service, not re-encoded.
    WebDl,
    /// A capture or re-encode of a stream.
    WebRip,
    /// A Blu-ray, or a rip of one.
    Bluray,
}

/// A qualifier that changes which named quality a source gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Modifier {
    /// None.
    #[default]
    None,
    /// The disc's video and audio, not re-encoded.
    Remux,
    /// A full disc image (BDMV, ISO).
    BrDisk,
    /// A full DVD image.
    DvdR,
    /// A raw HD transport stream.
    RawHd,
}

/// One of the fixed named qualities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[allow(missing_docs)]
pub enum Quality {
    #[default]
    Unknown,
    Workprint,
    Cam,
    Telesync,
    Telecine,
    Regional,
    DvdScr,
    Sdtv,
    Dvd,
    DvdR,
    WebDl480p,
    WebRip480p,
    Bluray480p,
    Bluray576p,
    Hdtv720p,
    WebDl720p,
    WebRip720p,
    Bluray720p,
    Hdtv1080p,
    WebDl1080p,
    WebRip1080p,
    Bluray1080p,
    Remux1080p,
    Hdtv2160p,
    WebDl2160p,
    WebRip2160p,
    Bluray2160p,
    Remux2160p,
    BrDisk,
    RawHd,
}

impl Quality {
    /// The display name, for example `WEBDL-1080p`.
    pub fn name(self) -> &'static str {
        use Quality::*;
        match self {
            Unknown => "Unknown",
            Workprint => "WORKPRINT",
            Cam => "CAM",
            Telesync => "TELESYNC",
            Telecine => "TELECINE",
            Regional => "REGIONAL",
            DvdScr => "DVDSCR",
            Sdtv => "SDTV",
            Dvd => "DVD",
            DvdR => "DVD-R",
            WebDl480p => "WEBDL-480p",
            WebRip480p => "WEBRip-480p",
            Bluray480p => "Bluray-480p",
            Bluray576p => "Bluray-576p",
            Hdtv720p => "HDTV-720p",
            WebDl720p => "WEBDL-720p",
            WebRip720p => "WEBRip-720p",
            Bluray720p => "Bluray-720p",
            Hdtv1080p => "HDTV-1080p",
            WebDl1080p => "WEBDL-1080p",
            WebRip1080p => "WEBRip-1080p",
            Bluray1080p => "Bluray-1080p",
            Remux1080p => "Remux-1080p",
            Hdtv2160p => "HDTV-2160p",
            WebDl2160p => "WEBDL-2160p",
            WebRip2160p => "WEBRip-2160p",
            Bluray2160p => "Bluray-2160p",
            Remux2160p => "Remux-2160p",
            BrDisk => "BR-DISK",
            RawHd => "Raw-HD",
        }
    }
}

impl fmt::Display for Quality {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What the name says about quality, before it is turned into a [`Quality`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Evidence {
    pub source: Source,
    pub resolution: Option<u16>,
    pub modifier: Modifier,
    /// An x264 or x265 (or other encoder) word: the video was re-encoded.
    pub encoded: bool,
    /// A disc codec word (AVC, HEVC, VC-1, MPEG-2) with no encoder word.
    pub disc_codec: bool,
    /// A rip word (BDRip, BRRip): an encode of a disc, never a full disc.
    pub rip: bool,
    /// Any video codec word.
    pub any_codec: bool,
    /// The resolution came from `4K` or `UHD`, not a number.
    pub uhd_hint: bool,
}

/// The named quality the evidence gives. The rules: the resolution picks the
/// tier inside a source; a Remux is a Blu-ray at 1080p or 2160p (a 720p
/// "remux" is a Blu-ray 720p); a source with no resolution takes a fixed
/// default; a resolution with no source counts as HDTV (or SDTV below 720p).
pub(crate) fn quality(e: &Evidence) -> Quality {
    use Quality::*;
    let r = e.resolution;
    match e.modifier {
        Modifier::BrDisk => return BrDisk,
        Modifier::RawHd => return RawHd,
        Modifier::DvdR if matches!(e.source, Source::Dvd | Source::Unknown) => return DvdR,
        _ => {}
    }
    let remux = e.modifier == Modifier::Remux;
    match e.source {
        Source::Bluray | Source::Unknown if remux => match r {
            Some(2160) => Remux2160p,
            Some(720) => Bluray720p,
            Some(x) if x < 720 => Bluray480p,
            _ => Remux1080p,
        },
        Source::Bluray => {
            match r {
                Some(2160) => Bluray2160p,
                Some(1080) => Bluray1080p,
                Some(720) => Bluray720p,
                Some(576) => Bluray576p,
                Some(_) => Bluray480p,
                // A BDRip with no resolution is usually a standard-definition encode.
                None if e.rip => Bluray480p,
                None => Bluray720p,
            }
        }
        Source::WebDl => match r {
            Some(2160) => WebDl2160p,
            Some(1080) => WebDl1080p,
            Some(720) => WebDl720p,
            _ => WebDl480p,
        },
        Source::WebRip => match r {
            Some(2160) => WebRip2160p,
            Some(1080) => WebRip1080p,
            Some(720) => WebRip720p,
            _ => WebRip480p,
        },
        Source::Hdtv => match r {
            Some(2160) => Hdtv2160p,
            Some(1080) => Hdtv1080p,
            Some(720) => Hdtv720p,
            _ => Sdtv,
        },
        Source::Sdtv => match r {
            Some(2160) => Hdtv2160p,
            Some(1080) => Hdtv1080p,
            Some(720) => Hdtv720p,
            _ => Sdtv,
        },
        Source::Dvd => Dvd,
        Source::Cam => Cam,
        Source::Telesync => Telesync,
        Source::Telecine => Telecine,
        Source::Workprint => Workprint,
        Source::Screener => DvdScr,
        Source::Regional => Regional,
        Source::Unknown => match r {
            Some(2160) => Hdtv2160p,
            Some(1080) => Hdtv1080p,
            Some(720) => Hdtv720p,
            Some(_) => Sdtv,
            None if e.any_codec => Sdtv,
            None => Unknown,
        },
    }
}

/// A guess from the file extension when the name says nothing about quality.
pub(crate) fn from_extension(ext: Option<&str>) -> Quality {
    match ext {
        Some("mkv" | "mp4" | "m4v" | "mov" | "wmv" | "webm") => Quality::Hdtv720p,
        Some("avi" | "divx" | "xvid" | "mpg" | "mpeg" | "ogm" | "rmvb" | "flv") => Quality::Sdtv,
        Some("m2ts") => Quality::Bluray720p,
        Some("iso" | "vob" | "img") => Quality::Dvd,
        _ => Quality::Unknown,
    }
}
