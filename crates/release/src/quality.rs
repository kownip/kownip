//! The quality of a release: source, resolution and modifier, and the fixed
//! list of named qualities they combine into.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::size::SizeLimits;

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

impl Source {
    /// The stable text key, as stored in a custom format.
    pub fn key(self) -> &'static str {
        match self {
            Source::Unknown => "unknown",
            Source::Cam => "cam",
            Source::Telesync => "telesync",
            Source::Telecine => "telecine",
            Source::Workprint => "workprint",
            Source::Screener => "screener",
            Source::Regional => "regional",
            Source::Sdtv => "sdtv",
            Source::Hdtv => "hdtv",
            Source::Dvd => "dvd",
            Source::WebDl => "web-dl",
            Source::WebRip => "webrip",
            Source::Bluray => "bluray",
        }
    }

    /// Every source.
    pub const ALL: [Source; 13] = [
        Source::Unknown,
        Source::Cam,
        Source::Telesync,
        Source::Telecine,
        Source::Workprint,
        Source::Screener,
        Source::Regional,
        Source::Sdtv,
        Source::Hdtv,
        Source::Dvd,
        Source::WebDl,
        Source::WebRip,
        Source::Bluray,
    ];

    /// The source with this key.
    pub fn from_key(key: &str) -> Option<Source> {
        Source::ALL.into_iter().find(|s| s.key() == key)
    }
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

impl Modifier {
    /// The stable text key, as stored in a custom format.
    pub fn key(self) -> &'static str {
        match self {
            Modifier::None => "none",
            Modifier::Remux => "remux",
            Modifier::BrDisk => "br-disk",
            Modifier::DvdR => "dvd-r",
            Modifier::RawHd => "raw-hd",
        }
    }

    /// Every modifier.
    pub const ALL: [Modifier; 5] = [
        Modifier::None,
        Modifier::Remux,
        Modifier::BrDisk,
        Modifier::DvdR,
        Modifier::RawHd,
    ];

    /// The modifier with this key.
    pub fn from_key(key: &str) -> Option<Modifier> {
        Modifier::ALL.into_iter().find(|m| m.key() == key)
    }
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
        self.row().name
    }
}

impl fmt::Display for Quality {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One row of the fixed quality list.
struct Row {
    quality: Quality,
    /// The stable text key: lower case, used in stored profiles and the API.
    key: &'static str,
    name: &'static str,
    /// Default size limits in MB per minute: minimum, preferred, maximum.
    /// `0` for a preferred size or a maximum means none.
    size: (f64, f64, f64),
}

macro_rules! rows {
    ($(($q:ident, $key:literal, $name:literal, $min:literal, $pref:literal, $max:literal)),* $(,)?) => {
        /// The fixed quality list, worst first. The order is the default rank.
        const TABLE: [Row; 30] = [
            $(Row { quality: Quality::$q, key: $key, name: $name, size: ($min, $pref, $max) }),*
        ];
    };
}

rows![
    (Unknown, "unknown", "Unknown", 0., 0., 0.),
    (Workprint, "workprint", "WORKPRINT", 0., 0., 0.),
    (Cam, "cam", "CAM", 0., 0., 0.),
    (Telesync, "telesync", "TELESYNC", 0., 0., 0.),
    (Telecine, "telecine", "TELECINE", 0., 0., 0.),
    (Regional, "regional", "REGIONAL", 0., 0., 0.),
    (DvdScr, "dvdscr", "DVDSCR", 0., 0., 0.),
    (Sdtv, "sdtv", "SDTV", 2., 10., 40.),
    (Dvd, "dvd", "DVD", 2., 15., 60.),
    (DvdR, "dvd-r", "DVD-R", 5., 0., 0.),
    (WebDl480p, "webdl-480p", "WEBDL-480p", 2., 10., 40.),
    (WebRip480p, "webrip-480p", "WEBRip-480p", 2., 10., 40.),
    (Bluray480p, "bluray-480p", "Bluray-480p", 2., 15., 60.),
    (Bluray576p, "bluray-576p", "Bluray-576p", 3., 20., 80.),
    (Hdtv720p, "hdtv-720p", "HDTV-720p", 3., 15., 60.),
    (WebDl720p, "webdl-720p", "WEBDL-720p", 3., 15., 60.),
    (WebRip720p, "webrip-720p", "WEBRip-720p", 3., 15., 60.),
    (Bluray720p, "bluray-720p", "Bluray-720p", 4., 25., 100.),
    (Hdtv1080p, "hdtv-1080p", "HDTV-1080p", 4., 25., 100.),
    (WebDl1080p, "webdl-1080p", "WEBDL-1080p", 4., 30., 120.),
    (WebRip1080p, "webrip-1080p", "WEBRip-1080p", 4., 30., 120.),
    (Bluray1080p, "bluray-1080p", "Bluray-1080p", 8., 40., 150.),
    (Remux1080p, "remux-1080p", "Remux-1080p", 20., 100., 0.),
    (Hdtv2160p, "hdtv-2160p", "HDTV-2160p", 10., 60., 250.),
    (WebDl2160p, "webdl-2160p", "WEBDL-2160p", 15., 80., 350.),
    (WebRip2160p, "webrip-2160p", "WEBRip-2160p", 15., 80., 350.),
    (Bluray2160p, "bluray-2160p", "Bluray-2160p", 20., 100., 400.),
    (Remux2160p, "remux-2160p", "Remux-2160p", 50., 250., 0.),
    (BrDisk, "br-disk", "BR-DISK", 0., 0., 0.),
    (RawHd, "raw-hd", "Raw-HD", 0., 0., 0.),
];

impl Quality {
    /// Every quality, worst first.
    pub fn all() -> impl Iterator<Item = Quality> {
        TABLE.iter().map(|r| r.quality)
    }

    fn row(self) -> &'static Row {
        // The table is in enum order, so the discriminant is the index.
        &TABLE[self as usize]
    }

    /// The stable text key, for example `webdl-1080p`.
    pub fn key(self) -> &'static str {
        self.row().key
    }

    /// The quality with this key.
    pub fn from_key(key: &str) -> Option<Quality> {
        TABLE.iter().find(|r| r.key == key).map(|r| r.quality)
    }

    /// The display name of the quality key `key` (`WEBDL-1080p` for
    /// `webdl-1080p`), for answers that carry a key. People who are not
    /// administrators cannot read the quality list, so the name travels
    /// with the key. `None` for a key moss does not know.
    pub fn name_of_key(key: &str) -> Option<&'static str> {
        Quality::from_key(key).map(Quality::name)
    }

    /// The built-in size limits, in MB per minute of runtime.
    pub fn default_limits(self) -> SizeLimits {
        let (min, preferred, max) = self.row().size;
        SizeLimits {
            min,
            preferred: (preferred > 0.0).then_some(preferred),
            max: (max > 0.0).then_some(max),
        }
    }
}

impl Serialize for Quality {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.key())
    }
}

impl<'de> Deserialize<'de> for Quality {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Quality, D::Error> {
        let key = String::deserialize(d)?;
        Quality::from_key(&key)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown quality `{key}`")))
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
    /// `DL`: German and the original language, in a German release.
    pub german_dual: bool,
    /// `ML`: German, English and the original language, in a German release.
    pub german_multi: bool,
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
