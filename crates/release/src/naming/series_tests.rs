//! Sonarr series-token, folder, truncation and MediaInfo cases (TitleThe*,
//! CleanTitle*, TitleYear*, SeriesYear, SeriesTitleFirstCharacter, Id,
//! ColonReplacement, ReplaceCharacter, ReservedDeviceName,
//! TruncatedSeriesTitle, TruncatedEpisodeTitles, TruncatedReleaseGroup,
//! GetSeriesFolder, GetSeasonFolder, BuildFilePath and the MediaInfo cases
//! of FileNameBuilderFixture).

use super::episode_tests::{build, ep, file, south_park, std_cfg};
use super::*;

fn titled(format: &str, title: &str, year: u16) -> String {
    let s = SeriesInfo {
        title: title.into(),
        year: Some(year),
        ..south_park()
    };
    build(
        &std_cfg(format),
        &s,
        &[ep(15, 6, Some(100), "City Sushi")],
        &file(),
    )
}

#[test]
fn year_variant_tables() {
    let cases: [(&str, &str, u16, &str); 30] = [
        (
            "{Series CleanTitleTheWithoutYear}",
            "The Mist",
            2018,
            "Mist, The",
        ),
        (
            "{Series CleanTitleTheWithoutYear}",
            "The Rat Pack (A&E)",
            1999,
            "Rat Pack, The AandE",
        ),
        (
            "{Series CleanTitleTheWithoutYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            2016,
            "Climax I Almost Got Away With It, The",
        ),
        ("{Series CleanTitleTheWithoutYear}", "A", 2017, "A"),
        (
            "{Series CleanTitleTheWithoutYear}",
            "The Alienist",
            0,
            "Alienist, The",
        ),
        (
            "{Series CleanTitleTheYear}",
            "The Mist",
            2018,
            "Mist, The 2018",
        ),
        (
            "{Series CleanTitleTheYear}",
            "The Rat Pack (A&E)",
            1999,
            "Rat Pack, The AandE 1999",
        ),
        (
            "{Series CleanTitleTheYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            2016,
            "Climax I Almost Got Away With It, The 2016",
        ),
        (
            "{Series CleanTitleTheYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            0,
            "Climax I Almost Got Away With It, The 2016",
        ),
        (
            "{Series CleanTitleTheYear}",
            "The Climax: I (Almost) Got Away With It",
            0,
            "Climax I Almost Got Away With It, The",
        ),
        ("{Series CleanTitleTheYear}", "A", 2017, "A 2017"),
        ("{Series TitleTheYear}", "The Alienist", 0, "Alienist, The"),
        (
            "{Series CleanTitleWithoutYear}",
            "The Mist",
            2018,
            "The Mist",
        ),
        (
            "{Series CleanTitleWithoutYear}",
            "The Rat Pack (A&E)",
            1999,
            "The Rat Pack AandE",
        ),
        (
            "{Series CleanTitleWithoutYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            2016,
            "The Climax I Almost Got Away With It",
        ),
        (
            "{Series CleanTitleWithoutYear}",
            "The Series Title's (2016)",
            2016,
            "The Series Titles",
        ),
        (
            "{Series CleanTitleWithoutYear}",
            "The Series Title's",
            2016,
            "The Series Title's",
        ),
        (
            "{Series CleanTitleWithoutYear}",
            "The Alienist",
            0,
            "The Alienist",
        ),
        ("{Series CleanTitleYear}", "The Mist", 2018, "The Mist 2018"),
        (
            "{Series CleanTitleYear}",
            "The Rat Pack (A&E)",
            1999,
            "The Rat Pack AandE 1999",
        ),
        (
            "{Series CleanTitleYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            2016,
            "The Climax I Almost Got Away With It 2016",
        ),
        (
            "{Series CleanTitleYear}",
            "The Series Title's",
            2016,
            "The Series Titles 2016",
        ),
        ("{Series CleanTitleYear}", "The Alienist", 0, "The Alienist"),
        (
            "{Series TitleTheWithoutYear}",
            "The Mist",
            2018,
            "Mist, The",
        ),
        (
            "{Series TitleTheWithoutYear}",
            "The Rat Pack (A&E)",
            1999,
            "Rat Pack, The (A&E)",
        ),
        (
            "{Series TitleTheWithoutYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            2016,
            "Climax - I (Almost) Got Away With It, The",
        ),
        ("{Series TitleTheWithoutYear}", "A", 2017, "A"),
        (
            "{Series TitleTheYear}",
            "The Mist",
            2018,
            "Mist, The (2018)",
        ),
        (
            "{Series TitleTheYear}",
            "The Rat Pack (A&E)",
            1999,
            "Rat Pack, The (A&E) (1999)",
        ),
        ("{Series TitleTheYear}", "A", 2017, "A (2017)"),
    ];
    for (format, title, year, want) in cases {
        assert_eq!(titled(format, title, year), want, "{format} {title}");
    }
    let more: [(&str, &str, u16, &str); 8] = [
        (
            "{Series TitleTheYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            2016,
            "Climax - I (Almost) Got Away With It, The (2016)",
        ),
        ("{Series TitleWithoutYear}", "The Mist", 2018, "The Mist"),
        (
            "{Series TitleWithoutYear}",
            "The Rat Pack (A&E)",
            1999,
            "The Rat Pack (A&E)",
        ),
        (
            "{Series TitleWithoutYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            2016,
            "The Climax - I (Almost) Got Away With It",
        ),
        (
            "{Series TitleWithoutYear}",
            "The Alienist",
            0,
            "The Alienist",
        ),
        ("{Series TitleYear}", "The Mist", 2018, "The Mist (2018)"),
        (
            "{Series TitleYear}",
            "The Rat Pack (A&E)",
            1999,
            "The Rat Pack (A&E) (1999)",
        ),
        (
            "{Series TitleYear}",
            "The Climax: I (Almost) Got Away With It (2016)",
            2016,
            "The Climax - I (Almost) Got Away With It (2016)",
        ),
    ];
    for (format, title, year, want) in more {
        assert_eq!(titled(format, title, year), want, "{format} {title}");
    }
    assert_eq!(
        titled("{Series TitleYear}", "The Alienist", 0),
        "The Alienist"
    );
    assert_eq!(
        titled("{Series TitleTheWithoutYear}", "The Alienist", 0),
        "Alienist, The"
    );
}
