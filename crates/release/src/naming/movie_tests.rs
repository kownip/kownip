//! Radarr cases ported from `NzbDrone.Core.Test/OrganizerTests` (FileNameBuilderFixture,
//! EditionTagsFixture, IdFixture, OriginalTitleFixture, CustomFormatsFixture,
//! CleanTitle*, TitleThe, CollectionThe, CleanCollectionThe, ColonReplacement,
//! MovieTitleFirstCharacter, ReservedDeviceName, TruncatedMovieTitle,
//! TruncatedReleaseGroup, GetMovieFolderFixture).

use super::*;

pub(super) fn movie() -> MovieInfo {
    MovieInfo {
        title: "South Park".into(),
        original_title: Some("South of the Park".into()),
        translations: vec![
            ("de".into(), "German South Park".into()),
            ("fr".into(), "French South Park".into()),
        ],
        tmdb: Some(1),
        ..MovieInfo::default()
    }
}

pub(super) fn file() -> FileInfo {
    FileInfo {
        quality: Some(QualityName {
            title: "HDTV-720p".into(),
            version: 1,
            real: 0,
            anime: false,
        }),
        release_group: Some("RadarrTest".into()),
        ..FileInfo::default()
    }
}

pub(super) fn cfg(format: &str) -> Config {
    Config {
        movie_file: format.into(),
        ..Config::default()
    }
}

pub(super) fn name(format: &str, m: &MovieInfo, f: &FileInfo) -> String {
    cfg(format).movie_file_name(m, f)
}

pub(super) fn folder(format: &str, m: &MovieInfo) -> String {
    Config {
        movie_folder: format.into(),
        ..Config::default()
    }
    .movie_folder_name(m)
}

#[test]
fn simple_patterns() {
    let mut proper = file();
    proper.quality.as_mut().unwrap().version = 2;
    let mut real = file();
    real.quality.as_mut().unwrap().real = 1;
    let cases = [
        ("{Movie Title}", file(), "South Park"),
        ("{Movie_Title}", file(), "South_Park"),
        ("{Movie.Title}", file(), "South.Park"),
        ("{Movie-Title}", file(), "South-Park"),
        ("{MOVIE TITLE}", file(), "SOUTH PARK"),
        ("{mOvIe-tItLE}", file(), "South-Park"),
        ("{movie title}", file(), "south park"),
        ("{Movie Title:FR}", file(), "French South Park"),
        ("{Movie Title:JP}", file(), "South Park"),
        ("{Movie Title:JA}", file(), "South Park"),
        ("{Movie Title:JP|FR}", file(), "French South Park"),
        ("{Movie Title:JP|CN}", file(), "South Park"),
        ("{Movie Title:ger}", file(), "German South Park"),
        ("{Movie CleanTitle:DE}", file(), "German South Park"),
        ("{Movie OriginalTitle}", file(), "South of the Park"),
        ("{Movie CleanOriginalTitle}", file(), "South of the Park"),
        ("{Movie Collection}", file(), ""),
        ("{Quality Title}", file(), "HDTV-720p"),
        ("{Quality Proper}", proper.clone(), "Proper"),
        ("{Quality Real}", real.clone(), "REAL"),
        (
            "{Movie Title} [{Quality Title}]",
            file(),
            "South Park [HDTV-720p]",
        ),
        ("{Release Group}", file(), "RadarrTest"),
        (
            "{Movie.Title}.{_Quality.Title_}",
            file(),
            "South.Park._HDTV-720p",
        ),
        ("{Quality Title} {Quality Proper}", file(), "HDTV-720p"),
        (
            "{Movie Title} [{Quality Title}] {[Quality Proper]}",
            proper.clone(),
            "South Park [HDTV-720p] [Proper]",
        ),
        (
            "{Movie Title} [{Quality Title}] {[Quality Proper]}",
            file(),
            "South Park [HDTV-720p]",
        ),
        (
            "{Movie Title} [{Quality Full}]",
            file(),
            "South Park [HDTV-720p]",
        ),
        (
            "{Movie Title} [{Quality Full}]",
            proper,
            "South Park [HDTV-720p Proper]",
        ),
        (
            "{Movie Title} [{Quality Full}]",
            real,
            "South Park [HDTV-720p REAL]",
        ),
        ("{Movie Title}{-Release Hash}", file(), "South Park"),
        (
            "{Movie Title}\\\\{Quality Title}",
            file(),
            "South Park/HDTV-720p",
        ),
        ("{Movie Collection}/{Movie Title}", file(), "South Park"),
        ("{Nope}", file(), ""),
    ];
    for (format, f, want) in cases {
        assert_eq!(name(format, &movie(), &f), want, "{format}");
    }
}
