//! `guess_kind`: what a folder of video looks like, shows or movies. A shows
//! guess must rest on what the scan accepts as episodes, never on shape: the
//! Collection incident, where a pile of clips was a Series library and the scan
//! dropped every file.

use crate::folderimport::{guess_kind, CONFIDENCE_HIGH, CONFIDENCE_LOW};
use crate::{KIND_MOVIES, KIND_SHOWS};

/// A folder tree of empty files; a path ending in `/` is an empty folder.
fn tree(paths: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for path in paths {
        let full = dir.path().join(path);
        if path.ends_with('/') {
            std::fs::create_dir_all(full).unwrap();
            continue;
        }
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::File::create(full).unwrap();
    }
    dir
}

/// (kind, confidence) of the folder `sub` of `dir`, or of `dir` itself.
fn guess(dir: &tempfile::TempDir, sub: &str) -> (String, String) {
    let path = dir.path().join(sub);
    let g = guess_kind(&path.to_string_lossy());
    (g.kind, g.confidence)
}

/// The Collection library of the incident, by its real layout.
fn collection() -> Vec<&'static str> {
    vec![
        "CAV/14 clip one/14 clip one.mp4",
        "CAV/26 clip two/26 clip two.mp4",
        "CAV/6 clip three/6 clip three.mp4",
        "CAV/HongKongDoll_Red Rose.mp4/HongKongDoll_Red Rose.mp4",
        "CAV/Beach day 2K/Beach day 2K.mp4",
        "Genjutsu/02.10.2025_WEBDL_Yurievij_Lucy Mochi_1080p.mp4",
        "Genjutsu/20.10.2025_WEBDL_Yurievij_Lucy Mochi_720p.mp4",
        "Genjutsu/Ashe Maree Collection/Jenga Stream/ashe_maree_130114_0730_myfreecams.mp4",
        "Genjutsu/Ashe Maree Collection/Jenga Stream/ashe_maree_130114_0815_myfreecams.mp4",
        "Hentai/a.mp4",
        "Hentai/b.mp4",
        "Hentai/c.mp4",
        "Hentai/d.mp4",
        "Hentai/Eroge! H Mo Game/Eroge! H mo Game mo Kaihatsu Zanmai - Episode 1.mp4",
        "Hentai/Eroge! H Mo Game/Eroge! H mo Game mo Kaihatsu Zanmai - Episode 2.mp4",
        "JAV/Title A/Title A.mp4",
        "JAV/Title B/Title B.mp4",
        "JAV/Title C/Title C.mp4",
        "KAV/Purpose of Reunion (2015).mp4",
        "KAV/Vacance.2013.DVDRip.x264.AC3-TTSeo.mkv",
        "KAV/Another Film 2018.1080p.KOR.HDRip.H264.AAC-H2O.mp4",
        "KAV/The Third 2016.1080P.HD.H264.mkv",
    ]
}

#[test]
fn a_pile_of_clips_is_not_a_shows_library() {
    let dir = tree(&collection());
    // Each folder of the incident, as its own library.
    for sub in ["CAV", "JAV", "Genjutsu", "KAV", "Hentai"] {
        assert_eq!(guess(&dir, sub).0, KIND_MOVIES, "{sub}");
    }
    // Nothing without a year or an episode name earns more than low; a date
    // stamp is no year.
    for sub in ["CAV", "JAV", "Genjutsu"] {
        assert_eq!(guess(&dir, sub).1, CONFIDENCE_LOW, "{sub}");
    }
    // Films with a year each are a movies library, sure of it.
    assert_eq!(
        guess(&dir, "KAV"),
        (KIND_MOVIES.into(), CONFIDENCE_HIGH.into())
    );
    // The whole of it: shows only by the one real show, never at high confidence.
    let whole = guess(&dir, "");
    assert_eq!(whole.0, KIND_MOVIES);
    assert_ne!(whole.1, CONFIDENCE_HIGH);
}

#[test]
fn folders_with_season_folders_or_episode_names_are_shows() {
    let cases: [(&str, Vec<&str>); 6] = [
        ("one show", vec!["Show (2020)/Season 01/Show - S01E01.mkv"]),
        (
            "a TV root of flat shows",
            vec![
                "TV/Alpha/Alpha.S01E01.mkv",
                "TV/Alpha/Alpha.S01E02.mkv",
                "TV/Beta/Beta.S01E01.mkv",
                "TV/Beta/Beta.S01E02.mkv",
                "TV/Gamma/Gamma.S02E01.mkv",
                "TV/Gamma/Gamma.S02E02.mkv",
            ],
        ),
        (
            "an anime root of numbered shows",
            vec![
                "A/Frieren/[Grp] Frieren - 01 [1080p].mkv",
                "A/Frieren/[Grp] Frieren - 02 [1080p].mkv",
                "A/Frieren/[Grp] Frieren - 03 [1080p].mkv",
                "A/Frieren/[Grp] Frieren - 04 [1080p].mkv",
                "A/Spy/[Grp] Spy x Family - 01 [1080p].mkv",
                "A/Spy/[Grp] Spy x Family - 02 [1080p].mkv",
                "A/Spy/[Grp] Spy x Family - 03 [1080p].mkv",
                "A/Spy/[Grp] Spy x Family - 04 [1080p].mkv",
                "A/Dun/[Grp] Dungeon Meshi - 01 [1080p].mkv",
                "A/Dun/[Grp] Dungeon Meshi - 02 [1080p].mkv",
                "A/Dun/[Grp] Dungeon Meshi - 03 [1080p].mkv",
            ],
        ),
        (
            "shows in parts, no season folders",
            vec![
                "Z/Arc 1/Show - 01.mkv",
                "Z/Arc 1/Show - 02.mkv",
                "Z/Arc 1/Show - 03.mkv",
                "Y/Arc 1/Other - 01.mkv",
                "Y/Arc 1/Other - 02.mkv",
                "Y/Arc 1/Other - 03.mkv",
                "X/Arc 1/Third - 01.mkv",
                "X/Arc 1/Third - 02.mkv",
                "X/Arc 1/Third - 03.mkv",
            ],
        ),
        (
            "episode words",
            vec![
                "Hen/Hen - Episode 1.mp4",
                "Hen/Hen - Episode 2.mp4",
                "Hen/Hen - Episode 3.mp4",
            ],
        ),
        (
            "underscored names",
            vec![
                "Show_Name_S01E01_720p.mkv",
                "Show_Name_S01E02_720p.mkv",
                "Show_Name_S01E03_720p.mkv",
            ],
        ),
    ];
    for (what, paths) in cases {
        let dir = tree(&paths);
        let (kind, confidence) = guess(&dir, "");
        assert_eq!(kind, KIND_SHOWS, "{what}");
        assert_ne!(confidence, CONFIDENCE_LOW, "{what}");
    }
}

#[test]
fn films_stay_films() {
    let cases: [(&str, Vec<&str>); 3] = [
        (
            "a folder per film",
            vec![
                "Heat (1995)/Heat (1995).mkv",
                "Alien (1979)/Alien (1979).mkv",
                "Jaws (1975)/Jaws (1975).mkv",
            ],
        ),
        (
            "a box set among films",
            vec![
                "Marvel/Iron Man (2008)/Iron Man (2008).mkv",
                "Marvel/Thor (2011)/Thor (2011).mkv",
                "Marvel/Hulk (2008)/Hulk (2008).mkv",
                "Heat (1995)/Heat (1995).mkv",
                "Alien (1979)/Alien (1979).mkv",
            ],
        ),
        (
            "numbered sequels with years",
            vec![
                "Ocean's 11 (2001).mkv",
                "Ocean's 12 (2004).mkv",
                "Ocean's 13 (2007).mkv",
            ],
        ),
    ];
    for (what, paths) in cases {
        let dir = tree(&paths);
        assert_eq!(guess(&dir, "").0, KIND_MOVIES, "{what}");
    }
}

#[test]
fn six_unrelated_clips_are_movies_at_low_confidence() {
    let dir = tree(&["a.mp4", "b.mp4", "c.mp4", "d.mp4", "e.mp4", "f.mp4"]);
    assert_eq!(guess(&dir, ""), (KIND_MOVIES.into(), CONFIDENCE_LOW.into()));
}
