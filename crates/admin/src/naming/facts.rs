//! Turns what moss stores about a file into the engine's inputs.
//!
//! moss keeps no release name, group or revision for a file, so those come
//! from parsing the file's current name; codecs, channels, HDR and languages
//! come from the probe's track rows.

use std::collections::HashMap;
use std::sync::Arc;

use moss_acquisition::quality::{original_language, scoring, BuiltFormats};
use moss_catalog::{Episode, Movie, Series, Track, VideoFile};
use moss_release::naming::{
    EpisodeInfo, FileInfo, MediaFacts, MovieInfo, QualityName, SeriesInfo, SeriesKind,
};
use moss_release::{parse, Candidate, Quality};

/// The file's name without its directory and extension.
pub(super) fn stem(rel_path: &str) -> &str {
    let name = rel_path.rsplit('/').next().unwrap_or(rel_path);
    match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    }
}

/// The extension with its dot (`.mkv`), or empty.
pub(super) fn extension(rel_path: &str) -> &str {
    let name = rel_path.rsplit('/').next().unwrap_or(rel_path);
    match name.rfind('.') {
        Some(dot) if dot > 0 => &name[dot..],
        _ => "",
    }
}

fn some(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn year(value: i64) -> Option<u16> {
    u16::try_from(value).ok().filter(|y| *y > 0)
}

fn id_number(ids: &std::collections::BTreeMap<String, String>, provider: &str) -> Option<u32> {
    ids.get(provider).and_then(|v| v.trim().parse().ok())
}

pub(super) fn movie_info(
    movie: &Movie,
    ids: &std::collections::BTreeMap<String, String>,
) -> MovieInfo {
    MovieInfo {
        title: movie.title.clone(),
        original_title: some(&movie.original_title),
        year: year(movie.year),
        imdb: ids.get("imdb").and_then(|v| some(v)),
        tmdb: id_number(ids, "tmdb"),
        collection: some(&movie.collection_name),
        certification: some(&movie.content_rating),
        translations: Vec::new(),
    }
}

pub(super) fn series_info(
    series: &Series,
    ids: &std::collections::BTreeMap<String, String>,
) -> SeriesInfo {
    SeriesInfo {
        title: series.title.clone(),
        year: year(series.year),
        imdb: ids.get("imdb").and_then(|v| some(v)),
        tvdb: id_number(ids, "tvdb"),
        tvmaze: id_number(ids, "tvmaze"),
        tmdb: id_number(ids, "tmdb"),
        // moss has no series type yet, so every show uses the standard format.
        kind: SeriesKind::Standard,
    }
}

pub(super) fn episode_info(season: i64, episode: &Episode) -> EpisodeInfo {
    EpisodeInfo {
        season: u32::try_from(season).unwrap_or(0),
        number: u32::try_from(episode.number).unwrap_or(0),
        absolute: u32::try_from(episode.absolute_number)
            .ok()
            .filter(|n| *n > 0),
        air_date: some(&episode.air_date),
        title: episode.title.clone(),
    }
}

/// The probe's facts about a file. `None` when it has no tracks (never
/// probed), so every MediaInfo token renders empty as the apps do.
pub(super) fn media_facts(tracks: &[Track], bit_depth: Option<u8>) -> Option<MediaFacts> {
    if tracks.is_empty() {
        return None;
    }
    let video = tracks.iter().find(|t| t.r#type == "video");
    let audio = tracks.iter().find(|t| t.r#type == "audio");
    let languages = |kind: &str| -> Vec<String> {
        tracks
            .iter()
            .filter(|t| t.r#type == kind)
            .map(|t| t.language.clone())
            .collect()
    };
    Some(MediaFacts {
        video_codec: video.and_then(|t| some(&t.codec)),
        video_codec_id: None,
        bit_depth,
        hdr_format: video.and_then(|t| some(&t.hdr_format)),
        multi_view: false,
        audio_codec: audio.and_then(|t| some(&t.codec)),
        audio_codec_id: None,
        audio_profile: audio.and_then(|t| some(&t.profile)),
        audio_channels: audio
            .and_then(|t| u8::try_from(t.channels).ok())
            .filter(|c| *c > 0),
        audio_languages: languages("audio"),
        subtitle_languages: languages("subtitle"),
    })
}

/// The names of the formats that go into the name of `file`: the ones with
/// "include in name" that its current name matches. `language` is the title's
/// original language, as the catalog has it.
pub(super) async fn format_names(
    file: &VideoFile,
    language: &str,
    formats: &Arc<BuiltFormats>,
) -> Vec<String> {
    if !formats.stored.iter().any(|f| f.format.include_in_name) {
        return Vec::new();
    }
    let formats = Arc::clone(formats);
    let set = formats
        .compiled
        .for_title(original_language(language).as_deref());
    let (path, size) = (file.rel_path.clone(), u64::try_from(file.size).ok());
    scoring(move || {
        let stem = stem(&path);
        let parsed = parse(stem);
        let matched = set.matching(&Candidate {
            size_bytes: size,
            ..Candidate::named(stem, &parsed)
        });
        formats
            .stored
            .iter()
            .filter(|f| f.format.include_in_name && matched.contains(&f.id.as_str()))
            .map(|f| f.format.name.clone())
            .collect()
    })
    .await
}

/// What the engine needs to name `file`, read from the file's current name,
/// its stored fields and its tracks.
pub(super) fn file_info(
    file: &VideoFile,
    tracks: &[Track],
    titles: &HashMap<Quality, String>,
    custom_formats: Vec<String>,
) -> FileInfo {
    let stem = stem(&file.rel_path);
    let parsed = parse(stem);
    // An unknown quality still has a title, as in Radarr (`Unknown`).
    let quality = Some(QualityName {
        title: titles
            .get(&parsed.quality)
            .cloned()
            .unwrap_or_else(|| parsed.quality.name().to_string()),
        version: parsed.revision.version,
        real: parsed.revision.real,
        anime: false,
    });
    FileInfo {
        quality,
        release_group: parsed.group.clone(),
        scene_name: None,
        original_filename: some(stem),
        edition: some(&file.edition).or_else(|| parsed.edition.clone()),
        media: media_facts(tracks, parsed.bit_depth),
        custom_formats,
        extension: extension(&file.rel_path).to_string(),
        is_new: false,
    }
}
