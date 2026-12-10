//! Sonarr episode file, series folder and season folder names
//! (S-FNB:137-308, 459-1165).

use std::sync::LazyLock;

use regex::Regex;

use super::clean::{
    blank, byte_count, clean_file_name_default, clean_folder_name, clean_title, clean_title_the,
    clean_title_the_year, replace_reserved_device_names, title_first_character, title_the,
    title_without_year, title_year, truncate_bytes,
};
use super::pattern::{
    find_with_separators, finish_segment, format_number, max_len, replace_number_token,
    replace_tokens, simplify, split_segments, truncate, Flavour, Tok, ABSOLUTE_CORE, AIR_DATE_RE,
    EPISODE_RE, SEASON_EPISODE_CORE, SEASON_RE,
};
use super::tokens::{custom_format_token, mediainfo_token, quality_token};
use super::{
    Config, EpisodeInfo, FileInfo, Limits, MultiEpisodeStyle, NameError, SeriesInfo, SeriesKind,
};

/// `MultiPartCleanupRegex` (S-FNB:79).
static MULTI_PART: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:\:?\s?(?:\(\d+\)|(Part|Pt\.?)\s?\d+))$").unwrap());

/// The two passes of the episode title (S-FNB:198, 213).
#[derive(Clone, Copy)]
enum TitleMode {
    /// First pass: keep `{Episode Title}` for later.
    Keep,
    /// Second pass: render it within this many bytes.
    Budget(i64),
}

impl Config {
    /// The episode file's base name (no extension).
    ///
    /// `season_path_bytes` is the byte length of the folder the file goes in
    /// (series path plus season folder); the path budget is
    /// `max_path - season_path_bytes - 1` as in `BuildFilePath`. Pass 0 to get
    /// `BuildFileName`'s budget (`max_path`). Sub-folders in the format are
    /// joined with `/`. Episodes may come unsorted.
    pub fn episode_file_name(
        &self,
        s: &SeriesInfo,
        eps: &[EpisodeInfo],
        f: &FileInfo,
        season_path_bytes: usize,
        limits: &Limits,
    ) -> Result<String, NameError> {
        if eps.is_empty() {
            return Err(NameError::NoEpisodes);
        }
        match s.kind {
            SeriesKind::Standard if blank(&self.standard_episode) => {
                return Err(NameError::EmptyFormat("Standard"));
            }
            SeriesKind::Daily if blank(&self.daily_episode) => {
                return Err(NameError::EmptyFormat("Daily"));
            }
            SeriesKind::Anime if blank(&self.anime_episode) => {
                return Err(NameError::EmptyFormat("Anime"));
            }
            _ => {}
        }
        let mut eps = eps.to_vec();
        eps.sort_by_key(|e| (e.season, e.number));
        let pattern = self.episode_format_for(s, &eps);
        let max_path = if season_path_bytes == 0 {
            limits.max_path as i64
        } else {
            limits.max_path as i64 - season_path_bytes as i64 - 1
        };
        let segments = split_segments(pattern);
        let mut components = Vec::with_capacity(segments.len());
        for (i, seg) in segments.iter().enumerate() {
            let has_identifier = pattern_has_episode_identifier(seg);
            let mut extra = Vec::new();
            let seg = add_season_episode_tokens(seg, &mut extra, &eps, self.multi_episode);
            let seg = add_absolute_tokens(&seg, &mut extra, s, &eps, self.multi_episode);
            let seg = seg.replace("...", "{{ellipsis}}");
            let ctx = EpisodeCtx {
                cfg: self,
                s,
                eps: &eps,
                f,
                extra: &extra,
                fallback: !has_identifier || f.is_new,
            };
            let keep = |t: &Tok| ctx.resolve(t, TitleMode::Keep);
            let first = replace_tokens(&seg, Flavour::Sonarr, self, true, &keep);
            let first = first.trim();
            let mut max_segment = (limits.max_name as i64).min(max_path);
            if i == segments.len() - 1 {
                max_segment -= byte_count(&f.extension);
            }
            let budget = max_segment - length_without_episode_title(first, self);
            let full = |t: &Tok| ctx.resolve(t, TitleMode::Budget(budget));
            let second = replace_tokens(first, Flavour::Sonarr, self, false, &full);
            components.push(finish_segment(second.trim()));
        }
        Ok(components.join("/"))
    }

    /// The series folder from [`Config::series_folder`] (S-FNB:264-283).
    pub fn series_folder_name(&self, s: &SeriesInfo) -> String {
        let resolve = |t: &Tok| {
            Some(
                series_token(t, s)
                    .or_else(|| id_token(&t.key, s))
                    .unwrap_or_default(),
            )
        };
        let name = replace_tokens(&self.series_folder, Flavour::Sonarr, self, false, &resolve);
        let name = replace_reserved_device_names(&clean_folder_name(&name));
        name.replace("{ellipsis}", "...")
    }

    /// The season folder (S-FNB:285-308); season 0 uses
    /// [`Config::specials_folder`]. `CleanFileName` with the default settings
    /// is applied last, as `BuildSeasonPath` does before joining it to a path.
    pub fn season_folder_name(&self, s: &SeriesInfo, season: u32, title: Option<&str>) -> String {
        let resolve = |t: &Tok| {
            let v = series_token(t, s).or_else(|| id_token(&t.key, s));
            Some(v.unwrap_or_else(|| match t.key.as_str() {
                "season" => format_number(season, t.custom),
                "seasontitle" => match title {
                    Some(x) if !blank(x) => truncate(x, t.custom),
                    _ => String::new(),
                },
                "seasoncleantitle" => match title {
                    Some(x) if !blank(x) => truncate(&clean_title(x), t.custom),
                    _ => String::new(),
                },
                _ => String::new(),
            }))
        };
        let format = if season == 0 {
            &self.specials_folder
        } else {
            &self.season_folder
        };
        let name = replace_tokens(format, Flavour::Sonarr, self, false, &resolve);
        let name = clean_folder_name(&name);
        let name = replace_reserved_device_names(name.trim_matches([' ', '.', '-', '_']));
        clean_file_name_default(&name.replace("{ellipsis}", "..."))
    }

    /// `RequiresAbsoluteEpisodeNumber`: the anime format has `{absolute}`.
    pub fn requires_absolute_episode_number(&self) -> bool {
        ABSOLUTE_CORE.is_match(&self.anime_episode)
    }

    /// `RequiresEpisodeTitle` for a series and its episodes.
    pub fn requires_episode_title(&self, s: &SeriesInfo, eps: &[EpisodeInfo]) -> bool {
        let pattern = match s.kind {
            SeriesKind::Daily => &self.daily_episode,
            SeriesKind::Anime if eps.iter().all(|e| e.absolute.is_some()) => &self.anime_episode,
            _ => &self.standard_episode,
        };
        super::pattern::token_matches(pattern, Flavour::Sonarr)
            .iter()
            .filter_map(|c| c.name("token"))
            .any(|t| {
                matches!(
                    simplify(t.as_str()).as_str(),
                    "episodetitle" | "episodecleantitle"
                )
            })
    }

    /// Format selection (S-FNB:164-178); `eps` sorted and not empty.
    pub(crate) fn episode_format_for(&self, s: &SeriesInfo, eps: &[EpisodeInfo]) -> &str {
        let mut pattern = self.standard_episode.as_str();
        if s.kind == SeriesKind::Daily && eps[0].season > 0 {
            pattern = &self.daily_episode;
        }
        if s.kind == SeriesKind::Anime
            && (eps.iter().all(|e| e.absolute.is_some())
                || !self.requires_absolute_episode_number())
        {
            pattern = &self.anime_episode;
        }
        pattern
    }
}

/// Token handlers of one episode-file segment.
struct EpisodeCtx<'a> {
    cfg: &'a Config,
    s: &'a SeriesInfo,
    eps: &'a [EpisodeInfo],
    f: &'a FileInfo,
    /// The `{Season EpisodeN}` and `{Absolute PatternN}` values.
    extra: &'a [(String, String)],
    /// Original Title/Filename may fall back to the current name.
    fallback: bool,
}

impl EpisodeCtx<'_> {
    fn resolve(&self, t: &Tok, mode: TitleMode) -> Option<String> {
        if let Some((_, v)) = self.extra.iter().find(|(k, _)| *k == t.key) {
            return Some(v.clone());
        }
        let key = t.key.as_str();
        if matches!(key, "episodetitle" | "episodecleantitle") {
            let TitleMode::Budget(budget) = mode else {
                return None;
            };
            let titles = episode_titles(self.eps);
            return Some(if key == "episodetitle" {
                episode_title(&titles, "+", budget, t.custom)
            } else {
                let clean: Vec<String> = titles.iter().map(|x| clean_title(x)).collect();
                episode_title(&clean, "and", budget, t.custom)
            });
        }
        if let Some(v) = series_token(t, self.s).or_else(|| id_token(key, self.s)) {
            return Some(v);
        }
        let (first, last) = (&self.eps[0], &self.eps[self.eps.len() - 1]);
        let f = self.f;
        let anime = self.s.kind == SeriesKind::Anime || f.quality.as_ref().is_some_and(|q| q.anime);
        let v = match key {
            "season" => format_number(first.season, t.custom),
            "episode" if self.eps.len() > 1 => format!(
                "{}-{}",
                format_number(first.number, t.custom),
                format_number(last.number, t.custom)
            ),
            "episode" => format_number(first.number, t.custom),
            "airdate" => match first.air_date.as_deref() {
                Some(d) if !blank(d) => d.replace('-', " "),
                _ => "Unknown".to_string(),
            },
            "originaltitle" => match f.scene_name.as_deref() {
                Some(sc) if !blank(sc) => clean_file_name_default(sc),
                _ => clean_file_name_default(&self.original_filename()),
            },
            "originalfilename" => self.original_filename(),
            "releasegroup" => match f.release_group.as_deref() {
                Some(g) if !blank(g) => truncate(g, t.custom),
                _ => t.default_value(&self.cfg.episode_default_group),
            },
            // moss stores no release hash.
            "releasehash" => String::new(),
            _ => quality_token(key, f.quality.as_ref(), anime)
                .or_else(|| mediainfo_token(t, f, Flavour::Sonarr))
                .or_else(|| custom_format_token(t, f))
                .unwrap_or_default(),
        };
        Some(v)
    }

    /// `GetOriginalFileName` (S-FNB:1140-1153).
    fn original_filename(&self) -> String {
        if !self.fallback {
            return String::new();
        }
        self.f.original_filename.clone().unwrap_or_default()
    }
}

/// Series tokens (S-FNB:459-475).
fn series_token(t: &Tok, s: &SeriesInfo) -> Option<String> {
    let title = s.title.as_str();
    let year = i64::from(s.year.unwrap_or(0));
    let v = match t.key.as_str() {
        "seriestitle" => title.to_string(),
        "seriescleantitle" => clean_title(title),
        "seriestitleyear" => title_year(title, year),
        "seriescleantitleyear" => clean_title(&title_year(title, year)),
        "seriestitlewithoutyear" => title_without_year(title),
        "seriescleantitlewithoutyear" => clean_title(&title_without_year(title)),
        "seriestitlethe" => title_the(title),
        "seriescleantitlethe" => clean_title_the(title),
        "seriestitletheyear" => title_year(&title_the(title), year),
        "seriescleantitletheyear" => clean_title_the_year(title, year),
        "seriestitlethewithoutyear" => title_without_year(&title_the(title)),
        "seriescleantitlethewithoutyear" => clean_title_the(&title_without_year(title)),
        "seriestitlefirstcharacter" => title_first_character(&title_the(title)),
        "seriesyear" => return Some(year.to_string()),
        _ => return None,
    };
    Some(truncate(&v, t.custom))
}

/// Id tokens (S-FNB:730-736).
fn id_token(key: &str, s: &SeriesInfo) -> Option<String> {
    let positive = |v: Option<u32>| {
        v.filter(|n| *n > 0)
            .map(|n| n.to_string())
            .unwrap_or_default()
    };
    Some(match key {
        "imdbid" => s.imdb.clone().unwrap_or_default(),
        "tvdbid" => s.tvdb.unwrap_or(0).to_string(),
        "tvmazeid" => positive(s.tvmaze),
        "tmdbid" => positive(s.tmdb),
        _ => return None,
    })
}

/// `GetPatternHasEpisodeIdentifier` (S-FNB:1007-1028).
fn pattern_has_episode_identifier(pattern: &str) -> bool {
    SEASON_EPISODE_CORE.is_match(pattern)
        || ABSOLUTE_CORE.is_match(pattern)
        || AIR_DATE_RE.is_match(pattern)
}

/// `FormatNumberTokens` / `FormatAbsoluteNumberTokens` (S-FNB:929-955).
fn format_numbers(
    base: &str,
    repeat: &str,
    eps: &[&EpisodeInfo],
    number: &Regex,
    value: fn(&EpisodeInfo) -> u32,
) -> String {
    let mut out = String::new();
    for (i, ep) in eps.iter().enumerate() {
        let p = if i == 0 { base } else { repeat };
        let replaced = number.replace_all(p, |c: &regex::Captures| {
            replace_number_token(&c[0], value(ep))
        });
        out.push_str(&replaced);
    }
    let season = eps[0].season;
    SEASON_RE
        .replace_all(&out, |c: &regex::Captures| {
            replace_number_token(&c[0], season)
        })
        .into_owned()
}

/// First and last episode only, for the range styles.
fn first_last(eps: &[EpisodeInfo]) -> Vec<&EpisodeInfo> {
    let mut v = vec![&eps[0]];
    if eps.len() > 1 {
        v.push(&eps[eps.len() - 1]);
    }
    v
}

/// `AddSeasonEpisodeNumberingTokens` (S-FNB:477-538).
fn add_season_episode_tokens(
    pattern: &str,
    extra: &mut Vec<(String, String)>,
    eps: &[EpisodeInfo],
    style: MultiEpisodeStyle,
) -> String {
    let mut formats: Vec<(String, String, String, String)> = Vec::new();
    for m in find_with_separators(&SEASON_EPISODE_CORE, pattern) {
        let se = m.core[0].to_string();
        if formats.iter().any(|f| f.0 == se) {
            continue;
        }
        formats.push((
            se,
            m.core["es"].to_string(),
            m.core["ep"].to_string(),
            m.separator.to_string(),
        ));
    }
    let all: Vec<&EpisodeInfo> = eps.iter().collect();
    let range = first_last(eps);
    let mut out = pattern.to_string();
    for (index, (se, es, ep, sep)) in formats.iter().enumerate() {
        let number = |base: &str, repeat: &str, list: &[&EpisodeInfo]| {
            format_numbers(base, repeat, list, &EPISODE_RE, |e| e.number)
        };
        let value = match style {
            MultiEpisodeStyle::Duplicate => number(se, &format!("{sep}{se}"), &all),
            MultiEpisodeStyle::Repeat => number(se, &format!("{es}{ep}"), &all),
            MultiEpisodeStyle::Scene => number(se, &format!("-{es}{ep}"), &all),
            MultiEpisodeStyle::Range => number(se, &format!("-{ep}"), &range),
            MultiEpisodeStyle::PrefixedRange => number(se, &format!("-{es}{ep}"), &range),
            MultiEpisodeStyle::Extend => number(se, &format!("-{ep}"), &all),
        };
        let token = format!("{{Season Episode{}}}", index + 1);
        out = out.replace(se.as_str(), &token);
        extra.push((simplify(&token), value));
    }
    out
}

/// `AddAbsoluteNumberingTokens` (S-FNB:540-601).
fn add_absolute_tokens(
    pattern: &str,
    extra: &mut Vec<(String, String)>,
    s: &SeriesInfo,
    eps: &[EpisodeInfo],
    style: MultiEpisodeStyle,
) -> String {
    let mut formats: Vec<(String, String)> = Vec::new();
    for m in find_with_separators(&ABSOLUTE_CORE, pattern) {
        let abs = m.core[0].to_string();
        if formats.iter().any(|f| f.0 == abs) {
            continue;
        }
        let sep = if blank(m.separator) { "-" } else { m.separator };
        formats.push((abs, sep.to_string()));
    }
    let usable = s.kind == SeriesKind::Anime && eps.iter().all(|e| e.absolute.is_some());
    let all: Vec<&EpisodeInfo> = eps.iter().collect();
    let range = first_last(eps);
    let mut out = pattern.to_string();
    let mut index = 1;
    for (abs, sep) in &formats {
        if !usable {
            out = out.replace(abs.as_str(), "");
            continue;
        }
        let number = |repeat: &str, list: &[&EpisodeInfo]| {
            format_numbers(abs, repeat, list, &ABSOLUTE_CORE, |e| {
                e.absolute.unwrap_or(0)
            })
        };
        let value = match style {
            MultiEpisodeStyle::Duplicate => number(&format!("{sep}{abs}"), &all),
            MultiEpisodeStyle::Repeat => {
                let t = sep.trim();
                let rs = if t.is_empty() { " " } else { t };
                number(&format!("{rs}{abs}"), &all)
            }
            MultiEpisodeStyle::Range | MultiEpisodeStyle::PrefixedRange => {
                number(&format!("-{abs}"), &range)
            }
            MultiEpisodeStyle::Scene | MultiEpisodeStyle::Extend => {
                number(&format!("-{abs}"), &all)
            }
        };
        let token = format!("{{Absolute Pattern{index}}}");
        index += 1;
        out = out.replace(abs.as_str(), &token);
        extra.push((simplify(&token), value));
    }
    out
}

/// `GetEpisodeTitles` (S-FNB:1030-1053).
fn episode_titles(eps: &[EpisodeInfo]) -> Vec<String> {
    let trim = |t: &str| t.trim_end_matches([' ', '.', '?']).to_string();
    if eps.len() == 1 {
        return vec![trim(&eps[0].title)];
    }
    let mut titles: Vec<String> = Vec::new();
    for e in eps {
        let t = MULTI_PART.replace(&trim(&e.title), "").trim().to_string();
        if !titles.contains(&t) {
            titles.push(t);
        }
    }
    if titles.iter().all(|t| blank(t)) {
        titles.clear();
        for e in eps {
            let t = trim(&e.title);
            if !titles.contains(&t) {
                titles.push(t);
            }
        }
    }
    titles
}

/// `GetEpisodeTitle` (S-FNB:1055-1097): fit the joined titles into `max`
/// bytes, else first...last, first..., first, or first cut short.
fn episode_title(titles: &[String], separator: &str, max: i64, modifier: Option<&str>) -> String {
    let cap = max_len(modifier);
    let max = if cap > 0 { max.min(cap) } else { max };
    let joined = titles.join(&format!(" {} ", separator.trim()));
    if byte_count(&joined) <= max {
        return joined;
    }
    let first = &titles[0];
    let first_len = byte_count(first);
    if titles.len() >= 2 {
        let last = &titles[titles.len() - 1];
        if first_len + byte_count(last) + 3 <= max {
            return format!("{}{{ellipsis}}{}", first.trim_end_matches([' ', '.']), last);
        }
    }
    if titles.len() > 1 && first_len + 3 <= max {
        return format!("{}{{ellipsis}}", first.trim_end_matches([' ', '.']));
    }
    if titles.len() == 1 && first_len <= max {
        return first.clone();
    }
    let cut = truncate_bytes(first, max - 3);
    format!("{}{{ellipsis}}", cut.trim_end_matches([' ', '.']))
}

/// `GetLengthWithoutEpisodeTitle` (S-FNB:1155-1165).
fn length_without_episode_title(pattern: &str, cfg: &Config) -> i64 {
    let resolve = |t: &Tok| {
        Some(match t.key.as_str() {
            "ellipsis" => "...".to_string(),
            _ => String::new(),
        })
    };
    byte_count(&replace_tokens(
        pattern,
        Flavour::Sonarr,
        cfg,
        false,
        &resolve,
    ))
}
