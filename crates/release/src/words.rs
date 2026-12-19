//! The known words of release names: one `match` per table, on the lower-case
//! text of one token or of two or three tokens joined. A `match` on string
//! literals compiles to length and byte comparisons; nothing backtracks.

use super::quality::{Modifier, Source};
use super::token::{sep, Lower, Token};

/// What a known word says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tag {
    Resolution(u16),
    /// `4K`, `UHD`: 2160p unless a number says otherwise.
    UhdHint,
    Source(Source),
    /// A source word that is also a rip of a disc (BDRip, BRRip).
    RipSource(Source),
    Modifier(Modifier),
    /// A Blu-ray full-disc word that also names the source.
    BlurayDisk,
    /// A source and a resolution in one word (`BD1080p`, `WEB720p`).
    SourceResolution(Source, u16),
    /// An encoder word (x264, x265): the video was re-encoded.
    Encoder(&'static str),
    /// A codec format word (AVC, HEVC, VC-1, MPEG-2): no encoder implied.
    Codec(&'static str),
    BitDepth(u8),
    Hdr(&'static str),
    Audio(&'static str),
    Channels(&'static str),
    Service(&'static str),
    Language(&'static str),
    /// `Original`: the original language of the title.
    Original,
    /// `DL`, which says something only in a German release.
    GermanDual,
    /// `ML`, the same.
    GermanMulti,
    /// Several audio languages (`MULTi`).
    Multi,
    /// Two audio languages (`Dual-Audio`).
    Dual,
    Edition,
    Proper,
    Repack,
    /// `REPACK2`: a repack with an explicit version.
    RepackN(u8),
    /// Upper-case `REAL`.
    Real,
    /// `v2`, `v3`...
    Version(u8),
    HardSub,
    /// A word that marks the end of the title and says nothing else
    /// (`Hybrid`, `iNTERNAL`, `60fps`, `Upscaled`).
    Other,
}

/// How sure a word is a tag. A strong word ends the title wherever it is; a
/// weak one counts only after the title has ended, because it is also a
/// common title word (`French`, `Max`, `Extended`, `Complete`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Strength {
    Strong,
    Weak,
}

use Strength::{Strong, Weak};

/// Every language name the parser gives (`Parsed::languages`), in the order
/// of the word list. A file's languages are stored as these names.
pub const LANGUAGES: &[&str] = &[
    "English",
    "French",
    "German",
    "Spanish",
    "Spanish (Latino)",
    "Italian",
    "Japanese",
    "Korean",
    "Chinese",
    "Russian",
    "Portuguese",
    "Portuguese (Brazil)",
    "Dutch",
    "Swedish",
    "Norwegian",
    "Danish",
    "Finnish",
    "Polish",
    "Hindi",
    "Tamil",
    "Telugu",
    "Malayalam",
    "Turkish",
    "Arabic",
    "Hebrew",
    "Greek",
    "Czech",
    "Hungarian",
    "Thai",
    "Vietnamese",
    "Ukrainian",
    "Romanian",
    "Icelandic",
];

/// A classified word and how many tokens it used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Word {
    pub tag: Tag,
    pub strength: Strength,
    pub len: usize,
}

fn word(tag: Tag, strength: Strength, len: usize) -> Option<Word> {
    Some(Word { tag, strength, len })
}

/// True when the tokens `i..i+n` are joined by tight separators (dot, dash
/// or underscore, no space or bracket), so they can form one compound word.
fn tight(toks: &[Token<'_>], i: usize, n: usize) -> bool {
    toks[i + 1..i + n]
        .iter()
        .all(|t| t.sep != 0 && t.sep & (sep::SPACE | sep::OPEN | sep::CLOSE | sep::OTHER) == 0)
}

/// Classifies the word at `toks[i]`, trying three- and two-token compounds
/// first. `None` for a plain word.
pub(crate) fn classify(toks: &[Token<'_>], i: usize) -> Option<Word> {
    for n in [3usize, 2] {
        // Every compound is made of short pieces; skip the join otherwise.
        if i + n <= toks.len()
            && toks[i..i + n].iter().all(|t| t.text.len() <= 9)
            && tight(toks, i, n)
        {
            let mut buf = [""; 3];
            for (k, t) in toks[i..i + n].iter().enumerate() {
                buf[k] = t.text;
            }
            let parts = &buf[..n];
            if let Some(l) = Lower::join(parts) {
                if let Some(w) = compound(l.as_str(), parts, n) {
                    return Some(w);
                }
            }
        }
    }
    let t = toks[i].text;
    let l = Lower::join(&[t])?;
    single(l.as_str(), t)
}

/// Words written as two or three tokens.
fn compound(l: &str, parts: &[&str], n: usize) -> Option<Word> {
    let tag = match l {
        "webdl" | "webdlrip" => (Tag::Source(Source::WebDl), Strong),
        "webrip" | "webhdrip" => (Tag::Source(Source::WebRip), Strong),
        "bluray" | "bluraydisc" => (Tag::Source(Source::Bluray), Strong),
        "bdrip" | "brrip" | "blurayrip" => (Tag::RipSource(Source::Bluray), Strong),
        "dvdrip" | "dvdmux" => (Tag::Source(Source::Dvd), Strong),
        "dvdr" | "dvd5" | "dvd9" => (Tag::Modifier(Modifier::DvdR), Strong),
        "brdisk" | "bddisk" | "fullbluray" | "completebluray" | "completeuhdbluray" => {
            (Tag::BlurayDisk, Strong)
        }
        "rawhd" => (Tag::Modifier(Modifier::RawHd), Strong),
        "hdtv" | "hdtvrip" => (Tag::Source(Source::Hdtv), Strong),
        "h264" | "h265" | "x264" | "x265" if n == 2 => {
            let e = if l.ends_with("264") { "h264" } else { "h265" };
            if l.starts_with('x') {
                (Tag::Encoder(e), Strong)
            } else {
                (Tag::Codec(e), Strong)
            }
        }
        "vc1" => (Tag::Codec("vc1"), Strong),
        "mpeg2" => (Tag::Codec("mpeg2"), Strong),
        "10bit" | "10bits" => (Tag::BitDepth(10), Strong),
        "8bit" | "8bits" => (Tag::BitDepth(8), Strong),
        "12bit" => (Tag::BitDepth(12), Strong),
        "dtshdma" | "dtshd" | "dtsma" => (Tag::Audio("dts-hd"), Strong),
        "dtsx" => (Tag::Audio("dts-x"), Strong),
        "dtses" => (Tag::Audio("dts-es"), Strong),
        "dtshdhra" | "dtshra" => (Tag::Audio("dts-hd"), Strong),
        "truehd" => (Tag::Audio("truehd"), Strong),
        "eac3" | "ddp" | "dd+" => (Tag::Audio("eac3"), Strong),
        "dolbyvision" => (Tag::Hdr("dv"), Strong),
        "hdr10plus" | "hdr10+" => (Tag::Hdr("hdr10+"), Strong),
        "dualaudio" => (Tag::Dual, Strong),
        "aiupscale" | "aiupscaled" | "upscaled" => (Tag::Other, Strong),
        "directorscut" | "directorsedition" | "specialedition" | "collectorsedition"
        | "finalcut" | "openmatte" | "theatricalcut" | "extendedcut" | "extendededition"
        | "4kremaster" | "4kremastered" | "ultimatecut" | "ultimateedition" | "unratedcut"
        | "imaxedition" | "anniversaryedition" => (Tag::Edition, Strong),
        "ptbr" => (Tag::Language("Portuguese (Brazil)"), Weak),
        "esla" | "eslat" => (Tag::Language("Spanish (Latino)"), Weak),
        "webhd" => (Tag::Source(Source::WebDl), Strong),
        "hddvd" => (Tag::Source(Source::Dvd), Strong),
        "nf" | "amzn" => return None,
        _ => return channels(l, parts, n),
    };
    word(tag.0, tag.1, n)
}

/// `DDP5.1`, `AAC2.0`, `DD+7.1`, `5.1`, `TrueHD.7.1`: an audio word with
/// its channel count split by a dot.
fn channels(l: &str, parts: &[&str], n: usize) -> Option<Word> {
    let last = parts[n - 1];
    if last.len() != 1 || !last.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    let head = &l[..l.len() - 1];
    let ch = match l.as_bytes()[l.len() - 2..] {
        [b'5', b'1'] => "5.1",
        [b'7', b'1'] => "7.1",
        [b'2', b'0'] => "2.0",
        [b'1', b'0'] => "1.0",
        [b'6', b'1'] => "6.1",
        [b'2', b'1'] => "2.1",
        [b'5', b'0'] => "5.0",
        _ => return None,
    };
    let codec = &head[..head.len() - 1];
    let audio = match codec {
        "" => return word(Tag::Channels(ch), Strong, n),
        "dd" | "ac3" => "ac3",
        "ddp" | "dd+" | "eac3" => "eac3",
        "aac" => "aac",
        "dts" => "dts",
        "dtshd" | "dtshdma" | "dtsma" => "dts-hd",
        "truehd" => "truehd",
        "flac" => "flac",
        "opus" => "opus",
        "lpcm" | "pcm" => "pcm",
        "atmos" | "ddpatmos" => "atmos",
        _ => return None,
    };
    word(Tag::Audio(audio), Strong, n)
}

/// Single-token words. `orig` is the token in its own case.
fn single(l: &str, orig: &str) -> Option<Word> {
    use Tag::*;
    let (tag, strength) =
        match l {
            // Resolution.
            "2160p" | "2160i" | "3840x2160" | "4096x2160" => (Resolution(2160), Strong),
            // `UHD.BluRay.1080p` is a 1080p encode of a UHD disc: a number wins.
            "4k" | "uhd" | "ultrahd" => (UhdHint, Strong),
            "1080p" | "1080i" | "1920x1080" | "fhd" | "1440x1080" | "1920x800" => {
                (Resolution(1080), Strong)
            }
            "720p" | "720i" | "1280x720" | "960x720" => (Resolution(720), Strong),
            "576p" | "576i" => (Resolution(576), Strong),
            "540p" | "480p" | "480i" | "848x480" | "640x480" | "720x480" | "854x480" => {
                (Resolution(480), Strong)
            }
            "360p" => (Resolution(360), Strong),
            // Source.
            "bluray" | "blu-ray" | "bdremux" | "uhdbluray" | "bdiso" | "bluray1080p"
            | "bluray720p" | "bluray2160p" => (Source(super::Source::Bluray), Strong),
            "bd" => (Source(super::Source::Bluray), Weak),
            "bdrip" | "brrip" | "bdmux" | "bdrip1080p" | "bdrip720p" => {
                (RipSource(super::Source::Bluray), Strong)
            }
            "webdl" | "web" | "webdlrip" | "amazonhd" | "ituneshd" => {
                (Source(super::Source::WebDl), Strong)
            }
            "webrip" | "webcap" | "webmux" => (Source(super::Source::WebRip), Strong),
            "hdtv" | "hdtvrip" | "uhdtv" | "hdrip" | "ahdtv" | "hdtv720p" | "hdtv1080p" => {
                (Source(super::Source::Hdtv), Strong)
            }
            "pdtv" | "sdtv" | "dsr" | "dsrip" | "tvrip" | "dthrip" | "dvbrip" | "satrip"
            | "ppvrip" | "dtvrip" => (Source(super::Source::Sdtv), Strong),
            "dvdrip" | "dvd" | "ntsc" | "pal" | "secam" | "dvdmux" | "xvidvd" => {
                (Source(super::Source::Dvd), Strong)
            }
            "dvdr" | "dvd5" | "dvd9" | "dvdiso" => (Modifier(super::Modifier::DvdR), Strong),
            "cam" | "camrip" => (Source(super::Source::Cam), Weak),
            "hdcam" => (Source(super::Source::Cam), Strong),
            "ts" | "tsrip" | "telesync" | "pdvd" | "predvdrip" => {
                (Source(super::Source::Telesync), Weak)
            }
            "hdts" | "hdtsrip" => (Source(super::Source::Telesync), Strong),
            "tc" | "telecine" | "hdtc" => (Source(super::Source::Telecine), Weak),
            "scr" | "screener" | "dvdscr" | "dvdscreener" | "bdscr" | "webscreener" => {
                (Source(super::Source::Screener), Weak)
            }
            "workprint" => (Source(super::Source::Workprint), Weak),
            "r5" | "r6" => (Source(super::Source::Regional), Weak),
            // Modifiers.
            "remux" | "bdremux1080p" => (Modifier(super::Modifier::Remux), Strong),
            "bdmv" | "bd25" | "bd50" | "bd66" | "bd100" | "brdisk" => (BlurayDisk, Strong),
            "rawhd" | "raw-hd" => (Modifier(super::Modifier::RawHd), Strong),
            // Video codecs.
            "x264" | "h264" => {
                if l.starts_with('x') {
                    (Encoder("h264"), Strong)
                } else {
                    (Codec("h264"), Strong)
                }
            }
            "x265" | "h265" => {
                if l.starts_with('x') {
                    (Encoder("h265"), Strong)
                } else {
                    (Codec("h265"), Strong)
                }
            }
            "avc" | "mpeg4" => (Codec("h264"), Strong),
            "hevc" | "hevc10" => (Codec("h265"), Strong),
            "xvid" | "divx" => (Encoder("xvid"), Strong),
            "av1" => (Codec("av1"), Strong),
            "vp9" => (Codec("vp9"), Strong),
            "vc1" | "vc-1" => (Codec("vc1"), Strong),
            "mpeg2" | "mpeg-2" => (Codec("mpeg2"), Strong),
            "hi10p" | "hi10" | "10bit" | "10bits" | "10-bit" => (BitDepth(10), Strong),
            "8bit" | "8-bit" => (BitDepth(8), Strong),
            // HDR.
            "hdr" | "hdr10" => (Hdr("hdr10"), Strong),
            "hdr10+" | "hdr10plus" => (Hdr("hdr10+"), Strong),
            "dv" | "dovi" | "dolbyvision" => (Hdr("dv"), Strong),
            "hlg" => (Hdr("hlg"), Strong),
            "sdr" => (Other, Strong),
            // Audio.
            "aac" | "he-aac" | "aac2" | "aac5" => (Audio("aac"), Strong),
            "ac3" | "dd" | "dd2" | "dd5" | "dd7" => (Audio("ac3"), Strong),
            "eac3" | "ddp" | "dd+" | "ddp2" | "ddp5" | "ddp7" | "dd+2" | "dd+5" | "dd+7"
            | "ddpa" => (Audio("eac3"), Strong),
            "dts" | "dts5" => (Audio("dts"), Strong),
            "dtshd" | "dts-hd" | "dtsma" => (Audio("dts-hd"), Strong),
            "dtsx" | "dts-x" => (Audio("dts-x"), Strong),
            "truehd" | "truehd7" | "truehd5" => (Audio("truehd"), Strong),
            "atmos" => (Audio("atmos"), Strong),
            "flac" | "flac2" | "flac5" => (Audio("flac"), Strong),
            "opus" | "opus2" | "opus5" => (Audio("opus"), Weak),
            "mp3" => (Audio("mp3"), Strong),
            "lpcm" | "pcm" | "lpcm2" | "pcm2" => (Audio("pcm"), Strong),
            "2ch" | "6ch" | "8ch" => (
                Channels(if l == "2ch" {
                    "2.0"
                } else if l == "6ch" {
                    "5.1"
                } else {
                    "7.1"
                }),
                Strong,
            ),
            // Streaming services.
            "amzn" | "amazon" => (Service("AMZN"), Weak),
            "nf" | "netflix" => (Service("NF"), Weak),
            "dsnp" | "dsny" | "disney+" | "disneyplus" => (Service("DSNP"), Weak),
            "atvp" | "atv" | "appletv+" => (Service("ATVP"), Weak),
            "hmax" | "max" | "hbo" | "hbomax" => (Service("MAX"), Weak),
            "hulu" => (Service("HULU"), Weak),
            "pcok" | "peacock" => (Service("PCOK"), Weak),
            "pmtp" | "paramount+" => (Service("PMTP"), Weak),
            "cr" | "crunchyroll" | "crunchy" => (Service("CR"), Weak),
            "hidive" | "hidi" => (Service("HIDIVE"), Weak),
            "funi" | "funimation" => (Service("FUNI"), Weak),
            "stan" => (Service("STAN"), Weak),
            "crav" | "crave" => (Service("CRAV"), Weak),
            "ip" | "iplayer" => (Service("iP"), Weak),
            "itv" | "itvx" => (Service("ITV"), Weak),
            "all4" => (Service("ALL4"), Weak),
            "my5" => (Service("MY5"), Weak),
            "sho" => (Service("SHO"), Weak),
            "red" => (Service("RED"), Weak),
            "roku" => (Service("ROKU"), Weak),
            "vudu" => (Service("VUDU"), Weak),
            "mubi" => (Service("MUBI"), Weak),
            "viu" => (Service("VIU"), Weak),
            "b-global" | "bglobal" => (Service("BGLOBAL"), Weak),
            "it" | "itunes" if orig != "It" && orig != "it" => (Service("iT"), Weak),
            "aubc" | "abc" => (Service("ABC"), Weak),
            "nbc" => (Service("NBC"), Weak),
            "cbs" => (Service("CBS"), Weak),
            "amc" | "amc+" => (Service("AMC"), Weak),
            "starz" => (Service("STARZ"), Weak),
            "now" => (Service("NOW"), Weak),
            "sky" | "skyshowtime" => (Service("SKY"), Weak),
            "tvnz" => (Service("TVNZ"), Weak),
            "sbs" => (Service("SBS"), Weak),
            "cc" => (Service("CC"), Weak),
            "dscp" => (Service("DSCP"), Weak),
            "aptn" | "cbc" | "gem" => (Service("CBC"), Weak),
            "tving" => (Service("TVING"), Weak),
            "wavve" => (Service("WAVVE"), Weak),
            "iq" | "iqiyi" => (Service("iQ"), Weak),
            "kcw" | "kocowa" => (Service("KOCOWA"), Weak),
            // Languages. Full names are weak: they are also title words.
            "english" | "eng" => (Language("English"), Weak),
            "french" | "fre" | "fra" | "vff" | "vfq" | "vfi" | "vf2" | "vf" => {
                (Language("French"), Weak)
            }
            "truefrench" | "vostfr" => (Language("French"), Strong),
            "german" | "ger" | "deu" | "deutsch" => (Language("German"), Weak),
            "spanish" | "spa" | "esp" | "castellano" | "espanol" => (Language("Spanish"), Weak),
            "latino" | "lat" => (Language("Spanish (Latino)"), Weak),
            "italian" | "ita" | "italiano" => (Language("Italian"), Weak),
            "japanese" | "jpn" | "jap" | "jp" => (Language("Japanese"), Weak),
            "korean" | "kor" => (Language("Korean"), Weak),
            "chinese" | "chi" | "chs" | "cht" | "mandarin" | "cantonese" | "zho" => {
                (Language("Chinese"), Weak)
            }
            "russian" | "rus" => (Language("Russian"), Weak),
            "portuguese" | "por" => (Language("Portuguese"), Weak),
            "dutch" | "nld" | "flemish" => (Language("Dutch"), Weak),
            "swedish" | "swe" => (Language("Swedish"), Weak),
            "norwegian" | "nor" => (Language("Norwegian"), Weak),
            "danish" | "dan" => (Language("Danish"), Weak),
            "finnish" | "fin" => (Language("Finnish"), Weak),
            "polish" | "pol" | "pldub" => (Language("Polish"), Weak),
            "hindi" | "hin" => (Language("Hindi"), Weak),
            "tamil" | "tam" => (Language("Tamil"), Weak),
            "telugu" | "tel" => (Language("Telugu"), Weak),
            "malayalam" => (Language("Malayalam"), Weak),
            "turkish" | "tur" => (Language("Turkish"), Weak),
            "arabic" | "ara" => (Language("Arabic"), Weak),
            "hebrew" | "heb" => (Language("Hebrew"), Weak),
            "greek" | "gre" => (Language("Greek"), Weak),
            "czech" | "cze" | "ces" => (Language("Czech"), Weak),
            "hungarian" | "hun" => (Language("Hungarian"), Weak),
            "thai" => (Language("Thai"), Weak),
            "vietnamese" | "vie" => (Language("Vietnamese"), Weak),
            "ukrainian" | "ukr" => (Language("Ukrainian"), Weak),
            "romanian" | "rom" | "ron" => (Language("Romanian"), Weak),
            "icelandic" | "ice" => (Language("Icelandic"), Weak),
            "original" | "orig" => (Original, Weak),
            "dl" => (GermanDual, Weak),
            "ml" => (GermanMulti, Weak),
            "nordic" => (Other, Weak),
            "multi" | "multi-audio" | "multiaudio" => (Multi, Strong),
            "dual" | "dual-audio" | "dualaudio" => (Dual, Weak),
            "dubbed" | "dub" => (Other, Weak),
            // Editions.
            "extended" | "uncut" | "unrated" | "remastered" | "imax" | "criterion"
            | "theatrical" | "uncensored" | "restored" | "despecialized" | "redux" | "ultimate"
            | "anniversary" => (Edition, Weak),
            // Revisions.
            "proper" => (Proper, Strong),
            "repack" | "rerip" => (Repack, Strong),
            "repack2" | "rerip2" => (RepackN(3), Strong),
            "repack3" | "rerip3" => (RepackN(4), Strong),
            "real" if orig == "REAL" => (Real, Weak),
            // Hardcoded subtitles.
            "hc" | "hardsub" | "hardsubs" | "hardcoded" | "hcsub" | "hcsubs" | "korsub"
            | "korsubs" => (HardSub, Weak),
            // Words that end the title and say nothing else.
            "hybrid" | "internal" | "limited" | "retail" | "readnfo" | "nfofix" | "dirfix"
            | "syncfix" | "subfix" | "60fps" | "50fps" | "48fps" | "120fps" | "upscaled"
            | "upscale" | "ws" | "widescreen" | "fullscreen" | "subbed" | "msubs" | "esub"
            | "esubs" | "multisub" | "multisubs" | "multi-sub" | "softsub" | "softsubs"
            | "batch" | "hq" | "ddc" | "festival" | "dc" => (Other, Weak),
            _ => return version(l, orig).or_else(|| source_resolution(l)),
        };
    word(tag, strength, 1)
}

/// `BD1080p`, `WEB720p`, `HDTV1080p`, `BluRay2160p`.
fn source_resolution(l: &str) -> Option<Word> {
    let (head, res) = [
        ("2160p", 2160),
        ("1080p", 1080),
        ("720p", 720),
        ("576p", 576),
        ("480p", 480),
    ]
    .iter()
    .find_map(|(suf, r)| l.strip_suffix(suf).map(|h| (h, *r)))?;
    let src = match head {
        "bd" | "bluray" | "bdrip" | "brrip" => Source::Bluray,
        "web" | "webdl" | "web-dl" => Source::WebDl,
        "webrip" => Source::WebRip,
        "hdtv" => Source::Hdtv,
        _ => return None,
    };
    word(Tag::SourceResolution(src, res), Strength::Strong, 1)
}

/// `v2` to `v9`.
fn version(l: &str, orig: &str) -> Option<Word> {
    let b = l.as_bytes();
    // Lower case only: `V2` in a movie name is not a revision.
    if b.len() == 2 && orig.starts_with('v') && (b'2'..=b'9').contains(&b[1]) {
        return word(Tag::Version(b[1] - b'0'), Strength::Weak, 1);
    }
    None
}
