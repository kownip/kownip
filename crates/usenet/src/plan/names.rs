// Derived from InfiniDysk (MIT), https://github.com/infinidysk/infinidysk crates/queue/src/names.rs and crates/core/src/media.rs at ec0ec457. See LICENSES/infinidysk-MIT.txt.
//! File classification, media detection, blocklists, name scoring, sanitization,
//! and deobfuscation for the Usenet planner.

use std::collections::HashSet;

const VIDEO: &[&str] = &[
    "mkv", "mk3d", "mp4", "m4v", "avi", "ts", "m2ts", "mts", "wmv", "mov", "mpg", "mpeg", "webm",
    "vob", "iso", "flv", "ogm",
];

const AUDIO: &[&str] = &[
    "flac", "mp3", "m4a", "m4b", "aac", "ogg", "opus", "wav", "wma", "alac", "ape", "dsf", "dff",
    "mka", "mp2", "m4p", "mp4a", "oga", "vorbis", "wavpack", "wv", "aif", "aiff", "aifc",
];

const BOOK: &[&str] = &["epub", "kepub", "mobi", "azw", "azw3", "pdf"];

const ARCHIVE: &[&str] = &["rar", "7z", "zip"];

const SIDECAR: &[&str] = &[
    "srt", "sub", "idx", "ass", "ssa", "vtt", "sup", "smi", "nzb", "zip", "txt", "jpg", "jpeg",
    "png",
];

/// Default share of segments probed by STAT (`5%`).
pub const SAMPLE_PERCENT: u8 = 5;

/// Media worth health checks: video, audio, ebooks, archives and their volumes (`.r00`,
/// `.001`). Subtitles, NFOs, images and other sidecars are not.
#[must_use]
pub fn is_checkable(name: &str) -> bool {
    let volume = ext(name).is_some_and(|(_, e)| {
        let digits = e.trim_start_matches(['r', 'R']);
        e.len() == 3 && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    });
    volume
        || listed(name, VIDEO)
        || listed(name, AUDIO)
        || listed(name, BOOK)
        || listed(name, ARCHIVE)
}

/// What kind of playable media a file name represents.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum MediaKind {
    Video,
    Audio,
    Book,
}

/// How a file takes part in planning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Kind {
    Par2,
    /// RAR volume; `volume` is the zero-based position its name implies.
    Rar {
        set: String,
        volume: u32,
    },
    /// `.7z` or one of `.7z.001`, `.7z.002`, ...
    SevenZip {
        set: String,
        volume: u32,
    },
    /// Raw byte split of a video, `video.mkv.001`, ...
    Split {
        set: String,
        volume: u32,
    },
    Plain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum NameOrigin {
    Yenc = 1,
    Subject = 2,
    Par2 = 3,
}

const BLOCKED: &[&str] = &[
    "par2", "nfo", "sfv", "srr", "srs", "exe", "scr", "bat", "cmd", "com", "lnk", "url", "vbs",
    "ps1",
];

/// Files never worth importing: unpack leftovers.
const BLOCKED_GLOBS: &[&str] = &["*.unpack.*", "*unpack.mkv"];

/// Bytes in a path component: 255 less room for ` (n)` and suffixes.
pub(crate) const MAX_NAME: usize = 230;

const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn ext(name: &str) -> Option<(&str, &str)> {
    name.rsplit_once('.')
}

fn listed(name: &str, list: &[&str]) -> bool {
    ext(name).is_some_and(|(_, e)| list.iter().any(|v| e.eq_ignore_ascii_case(v)))
}

fn digits(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

pub(crate) fn is_video(name: &str) -> bool {
    listed(name, VIDEO)
}

pub(crate) fn media_kind(name: &str) -> Option<MediaKind> {
    [
        (VIDEO, MediaKind::Video),
        (AUDIO, MediaKind::Audio),
        (BOOK, MediaKind::Book),
    ]
    .into_iter()
    .find_map(|(list, kind)| listed(name, list).then_some(kind))
}

pub(crate) fn is_nzb(name: &str) -> bool {
    ext(name).is_some_and(|(_, e)| e.eq_ignore_ascii_case("nzb"))
}

pub(crate) fn classify(name: &str) -> Kind {
    let lower = name.to_ascii_lowercase();
    let Some((stem, extension)) = ext(&lower) else {
        return Kind::Plain;
    };
    if extension == "par2" {
        return Kind::Par2;
    }
    if extension == "rar" {
        if let Some((set, part)) = stem.rsplit_once(".part") {
            if let Some(n) = digits(part) {
                return Kind::Rar {
                    set: set.to_owned(),
                    volume: n.saturating_sub(1),
                };
            }
        }
        return Kind::Rar {
            set: stem.to_owned(),
            volume: 0,
        };
    }
    if let Some(letter @ b'r'..=b'z') = extension.bytes().next() {
        if extension.len() == 3 {
            if let Some(n) = digits(&extension[1..]) {
                return Kind::Rar {
                    set: stem.to_owned(),
                    volume: u32::from(letter - b'r') * 100 + n + 1,
                };
            }
        }
    }
    if extension == "7z" {
        return Kind::SevenZip {
            set: lower,
            volume: 0,
        };
    }
    if let Some(n) = digits(extension) {
        if stem.rsplit_once('.').is_some_and(|(_, e)| e == "7z") {
            return Kind::SevenZip {
                set: stem.to_owned(),
                volume: n.saturating_sub(1),
            };
        }
        if extension.len() == 3 && is_video(stem) {
            return Kind::Split {
                set: stem.to_owned(),
                volume: n,
            };
        }
    }
    Kind::Plain
}

/// Files never worth importing, plus those matching an `extra` glob.
pub(crate) fn is_blocked(name: &str, extra: &[String]) -> bool {
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or(name);
    ext(leaf).is_some_and(|(_, e)| BLOCKED.iter().any(|b| e.eq_ignore_ascii_case(b)))
        || BLOCKED_GLOBS.iter().any(|g| glob(g, leaf))
        || extra.iter().any(|g| glob(g, leaf))
}

/// Case-insensitive match of `name` against `pattern`, where `*` is any run of characters
/// and `?` one character.
pub(crate) fn glob(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (
        pattern.to_lowercase().chars().collect(),
        name.to_lowercase().chars().collect(),
    );
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ni));
            pi += 1;
        } else if let Some((sp, sn)) = star {
            pi = sp + 1;
            ni = sn + 1;
            star = Some((sp, sn + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// Whether a file stem has `sample` or `proof` as a word of its own.
pub(crate) fn is_sample(stem: &str) -> bool {
    stem.split(|c: char| !c.is_alphanumeric())
        .any(|w| w.eq_ignore_ascii_case("sample") || w.eq_ignore_ascii_case("proof"))
}

/// Whether a file stem (no extension) looks like random characters rather than a title,
/// using the same signals as SABnzbd's deobfuscation.
pub(crate) fn is_obfuscated(stem: &str) -> bool {
    let hex = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
    if stem.len() == 32 && stem.chars().all(hex) {
        return true;
    }
    if stem.len() >= 40 && stem.chars().all(|c| hex(c) || c == '.') {
        return true;
    }
    if stem.starts_with("abc.xyz") {
        return true;
    }
    let count = |f: fn(&char) -> bool| stem.chars().filter(f).count();
    let digits = count(char::is_ascii_digit);
    let upper = count(|c| c.is_uppercase());
    let lower = count(|c| c.is_lowercase());
    let gaps = count(|c| matches!(c, ' ' | '.' | '_'));
    let titled =
        stem.chars().next().is_some_and(char::is_uppercase) && lower > 2 && upper * 4 <= lower;
    !((upper >= 2 && lower >= 2 && gaps >= 1)
        || gaps >= 3
        || (upper + lower >= 4 && digits >= 4 && gaps >= 1)
        || titled)
}

/// One path component valid on Linux and Windows, or `None` when nothing usable is left.
pub(crate) fn sanitize(component: &str) -> Option<String> {
    let clean: String = component
        .chars()
        .map(|c| match c {
            '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\u{FFFE}' | '\u{FFFF}' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let mut clean = trim(&clean).to_owned();
    let stem = clean.split('.').next().unwrap_or_default();
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem)) {
        clean.insert(0, '_');
    }
    if clean.len() > MAX_NAME {
        let ext = clean
            .rfind('.')
            .map(|at| &clean[at..])
            .filter(|ext| ext.len() <= 16)
            .unwrap_or_default();
        let mut cut = MAX_NAME - ext.len();
        while !clean.is_char_boundary(cut) {
            cut -= 1;
        }
        clean = format!("{}{ext}", trim(&clean[..cut]));
    }
    (!clean.is_empty()).then_some(clean)
}

/// Windows drops trailing dots and spaces, so names never end in one.
fn trim(name: &str) -> &str {
    name.trim_start()
        .trim_end_matches(|c: char| c == '.' || c.is_whitespace())
}

pub(crate) fn path_of(name: &str) -> Vec<String> {
    name.split(['/', '\\']).filter_map(sanitize).collect()
}

fn has_known_type(leaf: &str) -> bool {
    classify(leaf) != Kind::Plain
        || media_kind(leaf).is_some()
        || is_blocked(leaf, &[])
        || listed(leaf, SIDECAR)
}

/// Scores candidate names from PAR2, NZB subject, and yEnc header:
/// video types win, known extensions beat untyped names, readable stems beat
/// obfuscated ones, and otherwise PAR2 > Subject > yEnc.
pub(crate) fn pick_name<'a>(
    par2: Option<&'a str>,
    subject: &'a str,
    yenc: Option<&'a str>,
) -> (&'a str, NameOrigin) {
    let candidates = [
        par2.map(|s| (NameOrigin::Par2, s)),
        Some((NameOrigin::Subject, subject)),
        yenc.map(|s| {
            let leaf = s.rsplit(['/', '\\']).next().unwrap_or(s);
            (NameOrigin::Yenc, leaf)
        }),
    ];
    candidates
        .into_iter()
        .flatten()
        .filter(|(_, raw)| !raw.trim().is_empty() && !path_of(raw).is_empty())
        .max_by_key(|&(origin, raw)| {
            let leaf = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
            let stem = leaf.rsplit_once('.').map_or(leaf, |(s, _)| s);
            (
                is_video(leaf),
                has_known_type(leaf),
                !is_obfuscated(stem),
                origin,
            )
        })
        .map(|(origin, raw)| (raw, origin))
        .unwrap_or((subject, NameOrigin::Subject))
}

/// Renames obfuscated videos, and files sharing their stem such as subtitles, after the
/// nearest folder with a readable name, or the release name.
pub(crate) fn deobfuscate(paths: &mut [Vec<String>], release: &str) {
    let fallback = sanitize(release).unwrap_or_else(|| "release".to_owned());
    let mut renames: Vec<(Vec<String>, String, String)> = Vec::new();
    for path in paths.iter() {
        let Some((file, dirs)) = path.split_last() else {
            continue;
        };
        let Some((stem, _)) = file.rsplit_once('.') else {
            continue;
        };
        if is_video(file) && is_obfuscated(stem) {
            let name = dirs
                .iter()
                .rev()
                .find(|d| !is_obfuscated(d))
                .map_or(fallback.as_str(), String::as_str);
            renames.push((dirs.to_vec(), format!("{stem}."), name.to_owned()));
        }
    }
    for path in paths {
        let Some((file, dirs)) = path.split_last_mut() else {
            continue;
        };
        for (dir, prefix, name) in &renames {
            if dir == dirs && file.starts_with(prefix.as_str()) {
                *file = format!("{name}.{}", &file[prefix.len()..]);
                break;
            }
        }
    }
}

/// Gives case-insensitive duplicate paths a ` (n)` suffix before the extension.
pub(crate) fn dedup_paths(paths: &mut [Vec<String>]) {
    let mut taken = HashSet::new();
    for path in paths {
        let Some(base) = path.last().cloned() else {
            continue;
        };
        let mut n = 1;
        while !taken.insert(path.join("/").to_lowercase()) {
            n += 1;
            let renamed = match base.rsplit_once('.') {
                Some((stem, ext)) if !stem.is_empty() => format!("{stem} ({n}).{ext}"),
                _ => format!("{base} ({n})"),
            };
            if let Some(file) = path.last_mut() {
                *file = renamed;
            }
        }
    }
}

/// Indices to probe out of `n`: `head` first, `tail` last, the rest evenly spaced; all of
/// them when `count >= n`.
pub(crate) fn spread(n: usize, head: usize, tail: usize, count: usize) -> Vec<usize> {
    if count >= n {
        return (0..n).collect();
    }
    let mut picks: Vec<usize> = (0..head.min(n)).chain(n.saturating_sub(tail)..n).collect();
    let middle = count.saturating_sub(picks.len());
    let span = n.saturating_sub(head + tail);
    picks.extend((0..middle).map(|k| head + (2 * k + 1) * span / (2 * middle)));
    picks.sort_unstable();
    picks.dedup();
    picks
}

/// A health sample of `n` segments: `percent` %, at least 5, first 3 and last 2.
pub(crate) fn sample(n: usize, percent: u8) -> Vec<usize> {
    if percent >= 100 {
        return (0..n).collect();
    }
    spread(n, 3, 2, (n * usize::from(percent) / 100).max(5))
}
