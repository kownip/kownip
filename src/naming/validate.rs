//! Format validation when the settings are saved (`FileNameValidation.cs`
//! and `FileNameValidationService.cs` in both apps, spec §5).

use std::sync::LazyLock;

use regex::Regex;

use super::clean::{blank, BAD_CHARS};
use super::pattern::{
    find_with_separators, ABSOLUTE_CORE, AIR_DATE_RE, EPISODE_RE, SEASON_EPISODE_CORE, SEASON_RE,
};
use super::{
    parse_tokens_in, ColonFormat, Config, EpisodeInfo, FileInfo, FormatKind, Limits, MediaFacts,
    MovieInfo, QualityName, SeriesInfo, SeriesKind,
};

/// One failed rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// The [`Config`] field (`standard_episode`, `movie_folder`, `colon`...).
    pub field: &'static str,
    /// The apps' message.
    pub message: String,
}

/// `SeriesTitleRegex` (S-FNB:69).
static SERIES_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\{Series[- ._](Clean)?Title(The)?(Without)?(Year)?(?::[0-9-]+)?\}").unwrap()
});
/// `SeasonFolderRegex` (S-FNV).
static SEASON_FOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\{season(\:\d+)?\}").unwrap());
/// `OriginalTokenRegex` (both apps).
static ORIGINAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\{original[- ._](?:title|filename)\}").unwrap());
/// `MovieTitleRegex` (R-FNB:46).
static MOVIE_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\{Movie[- ._](?:Clean)?(?:OriginalTitle|Title(?:The)?)(?::[a-z0-9|-]+)?\}")
        .unwrap()
});
/// `ReleaseYearRegex` (R-FNB:44).
static RELEASE_YEAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\{[-{ ._\[(]*Release[- ._]Year[-} ._)\]]*\}").unwrap());
/// `DeprecatedMovieFolderTokensRegex` (R-FNV:12).
static DEPRECATED_FOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\{[- ._\[\(]?(?:Original[- ._](?:Title|Filename)|Release[- ._]Group|Edition[- ._]Tags",
        r"|Quality[- ._](?:Full|Title|Proper|Real)|MediaInfo[- ._](?:Video|VideoCodec|VideoBitDepth",
        r"|Audio|AudioCodec|AudioChannels|AudioLanguages|AudioLanguagesAll|SubtitleLanguages",
        r"|SubtitleLanguagesAll|3D|Simple|Full|VideoDynamicRange|VideoDynamicRangeType))[- ._\]\)]?\}",
    ))
    .unwrap()
});
/// `DiskScanService` excluded folder and file patterns (S:72-74).
static EXCLUDED: LazyLock<[Regex; 3]> = LazyLock::new(|| {
    [
        Regex::new(r"(?i)(?:\\|/|^)(?:@eadir|\.@__thumb|plex versions|\.[^\\/]+)(?:\\|/)").unwrap(),
        Regex::new(concat!(
            r"(?i)(?:\\|/|^)(?:extras|extrafanart|behind the scenes|deleted scenes|featurettes",
            r"|interviews|other|scenes|samples|shorts|trailers|theme[-_. ]music|backdrops)(?:\\|/)",
        ))
        .unwrap(),
        Regex::new(
            r"(?i)-(trailer|other|behindthescenes|deleted|featurette|interview|scene|short)\.[^.]+$",
        )
        .unwrap(),
    ]
});

const SAMPLE_ERROR: &str = "Produces invalid file names";

impl Config {
    /// Checks every format with the apps' rules and messages. Empty means
    /// valid. The sample-name check runs only when the other rules pass, as
    /// in the apps (their request validator answers first).
    ///
    /// Beyond the apps: a token no handler knows is reported as
    /// `Unknown token {…}`. Both apps silently render it as `""`; moss
    /// refuses it at save time instead (our design, `docs/file-naming.md`).
    pub fn validate(&self) -> Vec<Violation> {
        let mut out = Vec::new();
        let mut push =
            |field: &'static str, message: String| out.push(Violation { field, message });
        let formats: [(&'static str, &'static str, &str, FormatKind); 8] = [
            (
                "standard_episode",
                "Standard Episode Format",
                &self.standard_episode,
                FormatKind::EpisodeFile,
            ),
            (
                "daily_episode",
                "Daily Episode Format",
                &self.daily_episode,
                FormatKind::EpisodeFile,
            ),
            (
                "anime_episode",
                "Anime Episode Format",
                &self.anime_episode,
                FormatKind::EpisodeFile,
            ),
            (
                "series_folder",
                "Series Folder Format",
                &self.series_folder,
                FormatKind::SeriesFolder,
            ),
            (
                "season_folder",
                "Season Folder Format",
                &self.season_folder,
                FormatKind::SeasonFolder,
            ),
            (
                "specials_folder",
                "Specials Folder Format",
                &self.specials_folder,
                FormatKind::SeasonFolder,
            ),
            (
                "movie_file",
                "Standard Movie Format",
                &self.movie_file,
                FormatKind::MovieFile,
            ),
            (
                "movie_folder",
                "Movie Folder Format",
                &self.movie_folder,
                FormatKind::MovieFolder,
            ),
        ];
        for (field, label, value, kind) in formats {
            if blank(value) {
                push(field, format!("'{label}' must not be empty."));
            }
            if value.contains('\0') {
                push(field, "Contains illegal characters: \0".to_string());
            }
            for message in format_rule(field, value) {
                push(field, message);
            }
            if let Ok(refs) = parse_tokens_in(value, kind) {
                for r in refs.iter().filter(|r| r.canonical.is_none()) {
                    push(field, format!("Unknown token {}", r.text));
                }
            }
        }
        if let ColonFormat::Custom(custom) = &self.colon {
            let mut bad: Vec<&str> = BAD_CHARS
                .iter()
                .copied()
                .filter(|b| custom.contains(b))
                .collect();
            if custom.contains(':') {
                bad.push(":");
            }
            if !bad.is_empty() {
                push(
                    "colon",
                    format!("Contains illegal characters: {}", bad.concat()),
                );
            }
            if custom.contains('\0') {
                push("colon", "Contains illegal characters: \0".to_string());
            }
        }
        if out.is_empty() {
            out.extend(self.sample_violations());
        }
        out
    }

    fn sample_violations(&self) -> Vec<Violation> {
        let mut out: Vec<Violation> = Vec::new();
        let mut fail = |field: &'static str| {
            if !out.iter().any(|v| v.field == field) {
                out.push(Violation {
                    field,
                    message: SAMPLE_ERROR.to_string(),
                });
            }
        };
        let samples = Samples::new();
        let limits = Limits::default();
        let build = |s: &SeriesInfo, eps: &[EpisodeInfo], f: &FileInfo| {
            self.episode_file_name(s, eps, f, 0, &limits)
                .unwrap_or_default()
        };
        let single = &samples.episodes[..1];
        let multi = &samples.episodes[..];
        for (eps, file) in [(single, &samples.single_file), (multi, &samples.multi_file)] {
            if !season_episode_ok(&parse(&build(&samples.standard, eps, file)), eps) {
                fail("standard_episode");
            }
        }
        let daily = parse(&build(&samples.daily, single, &samples.daily_file));
        let daily_ok = match daily.episodes.air_date {
            Some(d) => d == (2013, 10, 30),
            None => season_episode_ok(&daily, single),
        };
        if !daily_ok {
            fail("daily_episode");
        }
        for (eps, file) in [
            (single, &samples.anime_file),
            (multi, &samples.anime_multi_file),
        ] {
            let p = parse(&build(&samples.anime, eps, file));
            let ok = match p.episodes.absolute.first() {
                Some(a) => Some(*a) == eps[0].absolute,
                None => season_episode_ok(&p, eps),
            };
            if !ok {
                fail("anime_episode");
            }
        }
        let movie = self.movie_file_name(&samples.movie, &samples.movie_file);
        if blank(&movie) || crate::release::parse(&movie).title.is_empty() {
            fail("movie_file");
        }
        out
    }
}

/// The format-specific rules and their messages, for those that fail.
fn format_rule(field: &str, v: &str) -> Vec<String> {
    let season_episode = !find_with_separators(&SEASON_EPISODE_CORE, v).is_empty()
        || (SEASON_RE.is_match(v) && EPISODE_RE.is_match(v));
    let original = ORIGINAL.is_match(v);
    let (ok, message) = match field {
        "standard_episode" => (
            season_episode || original,
            "Must contain season and episode numbers OR Original Title",
        ),
        "daily_episode" => (
            season_episode || AIR_DATE_RE.is_match(v) || original,
            "Must contain Air Date OR Season and Episode OR Original Title",
        ),
        "anime_episode" => (
            season_episode || ABSOLUTE_CORE.is_match(v) || original,
            "Must contain Absolute Episode number OR Season and Episode OR Original Title",
        ),
        "series_folder" => (SERIES_TITLE.is_match(v), "Must contain series title"),
        "season_folder" => (SEASON_FOLDER.is_match(v), "Must contain season number"),
        "specials_folder" => {
            if blank(v) {
                return Vec::new();
            }
            let sub = format!("{v}/");
            let hits: Vec<String> = EXCLUDED
                .iter()
                .flat_map(|re| {
                    re.find_iter(&sub)
                        .map(|m| m.as_str().trim_end_matches('/').to_string())
                })
                .collect();
            if hits.is_empty() {
                return Vec::new();
            }
            return vec![format!(
                "Matches excluded subfolder pattern: {}",
                hits.concat()
            )];
        }
        "movie_file" => (
            (MOVIE_TITLE.is_match(v) && RELEASE_YEAR.is_match(v) && !original) || original,
            "Must contain either movie title and release year OR Original Title/Filename",
        ),
        "movie_folder" => {
            let deprecated: Vec<&str> =
                DEPRECATED_FOLDER.find_iter(v).map(|m| m.as_str()).collect();
            let mut out = Vec::new();
            if !deprecated.is_empty() {
                out.push(format!(
                    "Must not contain deprecated tokens derived from file properties: {}",
                    deprecated.join(", ")
                ));
            }
            if !MOVIE_TITLE.is_match(v) {
                out.push("Must contain movie title".to_string());
            }
            return out;
        }
        _ => (true, ""),
    };
    if ok {
        Vec::new()
    } else {
        vec![message.to_string()]
    }
}

/// Parses a sample name; a name with sub-folders is read from its last part,
/// else from the whole path (Sonarr `ParsePath`, roughly).
fn parse(name: &str) -> crate::release::Parsed {
    let last = name.rsplit('/').next().unwrap_or(name);
    let p = crate::release::parse(last);
    if p.episodes.is_empty() && name.contains('/') {
        return crate::release::parse(&name.replace('/', " "));
    }
    p
}

/// `ValidateSeasonAndEpisodeNumbers`.
fn season_episode_ok(p: &crate::release::Parsed, eps: &[EpisodeInfo]) -> bool {
    let mut parsed = p.episodes.episodes.clone();
    parsed.sort_unstable();
    let mut want: Vec<u32> = eps.iter().map(|e| e.number).collect();
    want.sort_unstable();
    p.episodes.seasons.contains(&eps[0].season) && parsed == want
}

/// `FileNameSampleService` data (both apps).
struct Samples {
    standard: SeriesInfo,
    daily: SeriesInfo,
    anime: SeriesInfo,
    episodes: Vec<EpisodeInfo>,
    single_file: FileInfo,
    multi_file: FileInfo,
    daily_file: FileInfo,
    anime_file: FileInfo,
    anime_multi_file: FileInfo,
    movie: MovieInfo,
    movie_file: FileInfo,
}

impl Samples {
    fn new() -> Self {
        let series = |kind| SeriesInfo {
            title: "The Series Title's!".into(),
            year: Some(2010),
            imdb: Some("tt12345".into()),
            tvdb: Some(12345),
            tvmaze: Some(54321),
            tmdb: Some(11223),
            kind,
        };
        let ep = |n: u32, air: Option<&str>| EpisodeInfo {
            season: 1,
            number: n,
            absolute: Some(n),
            air_date: air.map(String::from),
            title: format!("Episode Title ({n})"),
        };
        let media = |audio: &str, subs: [&str; 2]| MediaFacts {
            video_codec: Some("AVC".into()),
            bit_depth: Some(10),
            hdr_format: Some("HLG".into()),
            audio_codec: Some("dts".into()),
            audio_channels: Some(6),
            audio_languages: vec![audio.into()],
            subtitle_languages: subs.iter().map(|s| s.to_string()).collect(),
            ..MediaFacts::default()
        };
        let quality = |title: &str| QualityName {
            title: title.into(),
            version: 2,
            real: 0,
            anime: false,
        };
        let file = |scene: &str, group: &str, m: MediaFacts, q: &str| FileInfo {
            quality: Some(quality(q)),
            release_group: Some(group.into()),
            scene_name: Some(scene.into()),
            original_filename: Some(scene.into()),
            media: Some(m),
            custom_formats: vec!["Surround Sound".into(), "x264".into()],
            extension: String::new(),
            ..FileInfo::default()
        };
        let std_media = || media("ger", ["eng", "ger"]);
        let anime_media = || media("jpn", ["jpn", "eng"]);
        Self {
            standard: series(SeriesKind::Standard),
            daily: series(SeriesKind::Daily),
            anime: series(SeriesKind::Anime),
            episodes: vec![ep(1, Some("2013-10-30")), ep(2, None), ep(3, None)],
            single_file: file(
                "The.Series.Title's!.S01E01.1080p.WEBDL.x264-EVOLVE",
                "RlsGrp",
                std_media(),
                "WEBDL-1080p",
            ),
            multi_file: file(
                "The.Series.Title's!.S01E01-E03.1080p.WEBDL.x264-EVOLVE",
                "RlsGrp",
                std_media(),
                "WEBDL-1080p",
            ),
            daily_file: file(
                "The.Series.Title's!.2013.10.30.1080p.WEBDL.x264-EVOLVE",
                "RlsGrp",
                std_media(),
                "WEBDL-1080p",
            ),
            anime_file: file(
                "[RlsGroup] The Series Title's! - 001 [1080P]",
                "RlsGrp",
                anime_media(),
                "WEBDL-1080p",
            ),
            anime_multi_file: file(
                "[RlsGroup] The Series Title's! - 001 - 103 [1080p]",
                "RlsGrp",
                anime_media(),
                "WEBDL-1080p",
            ),
            movie: MovieInfo {
                title: "The Movie: Title".into(),
                original_title: Some("The Original Movie Title".into()),
                year: Some(2010),
                imdb: Some("tt0066921".into()),
                tmdb: Some(345691),
                collection: Some("The Movie Collection".into()),
                certification: Some("R".into()),
                translations: Vec::new(),
            },
            movie_file: FileInfo {
                edition: Some("Ultimate extended edition".into()),
                ..file(
                    "The.Movie.Title.2010.1080p.BluRay.DTS.x264-EVOLVE",
                    "EVOLVE",
                    std_media(),
                    "Bluray-1080p",
                )
            },
        }
    }
}
