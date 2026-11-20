//! Radarr movie file and folder names (R-FNB:105-203, 269-342).

use super::clean::{
    blank, clean_file_name_default, clean_folder_name, clean_title, clean_title_the_radarr,
    replace_reserved_device_names, title_first_character, title_the_radarr,
};
use super::media::radarr_language;
use super::pattern::{
    finish_segment, replace_tokens, split_segments, token_matches, truncate, Flavour, Tok,
};
use super::tokens::{custom_format_token, edition_token, mediainfo_token, quality_token};
use super::{Config, FileInfo, MovieInfo};

impl Config {
    /// The movie file's base name (no extension) from [`Config::movie_file`].
    /// Sub-folders in the format are joined with `/`; empty ones are dropped.
    /// An empty format gives `""` (Radarr throws).
    pub fn movie_file_name(&self, m: &MovieInfo, f: &FileInfo) -> String {
        let pattern = self.movie_file.as_str();
        let multiple = token_matches(pattern, Flavour::Radarr).len() > 1;
        let resolve = |t: &Tok| Some(movie_token(self, m, Some((f, multiple)), t));
        let mut parts = Vec::new();
        for seg in split_segments(pattern) {
            let c = replace_tokens(seg, Flavour::Radarr, self, false, &resolve);
            let c = finish_segment(c.trim());
            if !blank(&c) {
                parts.push(c);
            }
        }
        parts.join("/")
    }

    /// The movie folder from [`Config::movie_folder`]: movie, Release Year and
    /// id tokens only. Sub-folders are joined with `/`; empty ones dropped.
    pub fn movie_folder_name(&self, m: &MovieInfo) -> String {
        let resolve = |t: &Tok| Some(movie_token(self, m, None, t));
        let mut parts = Vec::new();
        for seg in split_segments(&self.movie_folder) {
            let c = replace_tokens(seg, Flavour::Radarr, self, false, &resolve);
            let c = clean_folder_name(&c).replace("{ellipsis}", "...");
            let c = replace_reserved_device_names(&c);
            if !blank(&c) {
                parts.push(c);
            }
        }
        parts.join("/")
    }
}

/// `GetLanguageTitle` (R-FNB:285-310): the first code in `DE|FR` that names a
/// language picks that translation, else the movie title.
fn language_title<'a>(m: &'a MovieInfo, codes: Option<&str>) -> &'a str {
    if let Some(codes) = codes {
        for code in codes.split('|') {
            let Some(lang) = radarr_language(code) else {
                continue;
            };
            return m
                .translations
                .iter()
                .find(|(c, _)| radarr_language(c) == Some(lang))
                .map_or(m.title.as_str(), |(_, t)| t.as_str());
        }
    }
    &m.title
}

/// One movie token. `file` is `None` for folders (only movie, year and id
/// tokens are registered there).
fn movie_token(cfg: &Config, m: &MovieInfo, file: Option<(&FileInfo, bool)>, t: &Tok) -> String {
    let custom = t.custom;
    let opt = |o: &Option<String>| o.clone().unwrap_or_default();
    match t.key.as_str() {
        "movietitle" => return truncate(language_title(m, custom), custom),
        "moviecleantitle" => return truncate(&clean_title(language_title(m, custom)), custom),
        "movietitlethe" => return truncate(&title_the_radarr(Some(&m.title)), custom),
        "moviecleantitlethe" => return truncate(&clean_title_the_radarr(Some(&m.title)), custom),
        "movietitlefirstcharacter" => {
            return title_first_character(&title_the_radarr(Some(language_title(m, custom))));
        }
        "movieoriginaltitle" => return truncate(&opt(&m.original_title), custom),
        "moviecleanoriginaltitle" => {
            return truncate(&clean_title(&opt(&m.original_title)), custom);
        }
        "moviecertification" => return opt(&m.certification),
        "moviecollection" => return truncate(&opt(&m.collection), custom),
        "moviecollectionthe" => {
            return truncate(&title_the_radarr(m.collection.as_deref()), custom);
        }
        "moviecleancollectionthe" => {
            return truncate(&clean_title_the_radarr(m.collection.as_deref()), custom);
        }
        "releaseyear" => {
            return match m.year {
                Some(y) if y > 0 => y.to_string(),
                _ => String::new(),
            };
        }
        "imdbid" => return opt(&m.imdb),
        "tmdbid" => return m.tmdb.unwrap_or(0).to_string(),
        _ => {}
    }
    let Some((f, multiple)) = file else {
        return String::new();
    };
    if let Some(v) = quality_token(&t.key, f.quality.as_ref(), false) {
        return v;
    }
    if let Some(v) = mediainfo_token(t, f, Flavour::Radarr) {
        return v;
    }
    if let Some(v) = custom_format_token(t, f) {
        return v;
    }
    match t.key.as_str() {
        "originaltitle" => original_title(f, multiple),
        "originalfilename" => original_filename(f, multiple),
        "releasegroup" => match f.release_group.as_deref() {
            Some(g) if !blank(g) => truncate(g, custom),
            _ => t.default_value(&cfg.movie_default_group),
        },
        "editiontags" => match f.edition.as_deref() {
            Some(e) if !blank(e) => truncate(&edition_token(e), custom),
            _ => String::new(),
        },
        // Radarr has no release hash and moss stores none.
        _ => String::new(),
    }
}

/// `GetOriginalTitle` (R-FNB:644-652).
fn original_title(f: &FileInfo, multiple: bool) -> String {
    match f.scene_name.as_deref() {
        Some(s) if !blank(s) => clean_file_name_default(s),
        _ => clean_file_name_default(&original_filename(f, multiple)),
    }
}

/// `GetOriginalFileName` (R-FNB:654-667): only when the pattern has one token.
fn original_filename(f: &FileInfo, multiple: bool) -> String {
    if multiple {
        return String::new();
    }
    f.original_filename.clone().unwrap_or_default()
}
