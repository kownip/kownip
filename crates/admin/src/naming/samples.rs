//! Built-in sample data for the test route, so the settings screen can show
//! names before any title exists. The values follow what Sonarr and Radarr
//! use for their own previews.

use serde::Serialize;

use moss_release::naming::{
    Config, EpisodeInfo, FileInfo, Limits, MediaFacts, MovieInfo, QualityName, SeriesInfo,
    SeriesKind,
};

/// The names a config makes. A field is absent when nothing made it.
#[derive(Debug, Default, Serialize)]
pub(super) struct Names {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie_file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie_folder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode_file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series_folder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub season_folder: Option<String>,
}

fn media() -> MediaFacts {
    MediaFacts {
        video_codec: Some("h264".into()),
        bit_depth: Some(8),
        hdr_format: None,
        audio_codec: Some("dts".into()),
        audio_profile: Some("DTS-HD MA".into()),
        audio_channels: Some(6),
        audio_languages: vec!["eng".into()],
        subtitle_languages: vec!["eng".into(), "spa".into()],
        ..MediaFacts::default()
    }
}

/// The five names for the built-in movie, series and episode.
pub(super) fn names(config: &Config, limits: &Limits) -> Names {
    let movie = MovieInfo {
        title: "The Movie Title".into(),
        original_title: Some("The Movie Title".into()),
        year: Some(2010),
        imdb: Some("tt0066921".into()),
        tmdb: Some(345),
        collection: Some("The Movie Collection".into()),
        certification: Some("R".into()),
        translations: Vec::new(),
    };
    let movie_file = FileInfo {
        quality: Some(QualityName {
            title: "Bluray-1080p".into(),
            version: 2,
            real: 0,
            anime: false,
        }),
        release_group: Some("RlsGrp".into()),
        scene_name: Some("The.Movie.Title.2010.1080p.BluRay.DTS.x264-RlsGrp".into()),
        original_filename: Some("The.Movie.Title.2010.1080p.BluRay.DTS.x264-RlsGrp".into()),
        edition: Some("Ultimate Extended Edition".into()),
        media: Some(media()),
        custom_formats: vec!["iNTERNAL".into()],
        extension: ".mkv".into(),
        is_new: false,
    };
    let series = SeriesInfo {
        title: "The Series Title! (2010)".into(),
        year: Some(2010),
        imdb: Some("tt0000001".into()),
        tvdb: Some(12345),
        tvmaze: Some(54321),
        tmdb: Some(11223),
        kind: SeriesKind::Standard,
    };
    let episode = EpisodeInfo {
        season: 1,
        number: 1,
        absolute: Some(100),
        air_date: Some("2013-10-30".into()),
        title: "Episode Title (1)".into(),
    };
    let episode_file = FileInfo {
        quality: Some(QualityName {
            title: "HDTV-720p".into(),
            version: 2,
            real: 0,
            anime: false,
        }),
        release_group: Some("RlsGrp".into()),
        scene_name: Some("The.Series.Title.S01E01.720p.HDTV.x264-RlsGrp".into()),
        original_filename: Some("The.Series.Title.S01E01.720p.HDTV.x264-RlsGrp".into()),
        media: Some(media()),
        custom_formats: vec!["iNTERNAL".into()],
        extension: ".mkv".into(),
        ..FileInfo::default()
    };
    Names {
        movie_file: Some(config.movie_file_name(&movie, &movie_file)),
        movie_folder: Some(config.movie_folder_name(&movie)),
        episode_file: config
            .episode_file_name(
                &series,
                std::slice::from_ref(&episode),
                &episode_file,
                0,
                limits,
            )
            .ok(),
        series_folder: Some(config.series_folder_name(&series)),
        season_folder: Some(config.season_folder_name(&series, episode.season, None)),
    }
}
