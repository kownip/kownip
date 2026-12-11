//! Sonarr episode-file cases ported from `NzbDrone.Core.Test/OrganizerTests/
//! FileNameBuilderTests` (FileNameBuilderFixture, MultiEpisodeFixture,
//! AbsoluteEpisodeFormatFixture, OriginalTitleFixture, CustomFormatsFixture,
//! EpisodeTitleCollapseFixture, MultiEpisodeTitleFixture,
//! TruncatedEpisodeTitlesFixture, TruncatedReleaseGroupFixture).

use super::*;

pub(super) fn south_park() -> SeriesInfo {
    SeriesInfo {
        title: "South Park".into(),
        tvdb: Some(1),
        ..SeriesInfo::default()
    }
}

pub(super) fn ep(season: u32, number: u32, absolute: Option<u32>, title: &str) -> EpisodeInfo {
    EpisodeInfo {
        season,
        number,
        absolute,
        air_date: None,
        title: title.into(),
    }
}

pub(super) fn hdtv() -> QualityName {
    QualityName {
        title: "HDTV-720p".into(),
        version: 1,
        real: 0,
        anime: false,
    }
}

/// `new EpisodeFile { Quality = HDTV720p, ReleaseGroup = "SonarrTest" }`;
/// its `Id` is 0, so it counts as new.
pub(super) fn file() -> FileInfo {
    FileInfo {
        quality: Some(hdtv()),
        release_group: Some("SonarrTest".into()),
        is_new: true,
        ..FileInfo::default()
    }
}

pub(super) fn std_cfg(format: &str) -> Config {
    Config {
        standard_episode: format.into(),
        ..Config::default()
    }
}

pub(super) fn build(cfg: &Config, s: &SeriesInfo, eps: &[EpisodeInfo], f: &FileInfo) -> String {
    cfg.episode_file_name(s, eps, f, 0, &Limits::default())
        .unwrap()
}
