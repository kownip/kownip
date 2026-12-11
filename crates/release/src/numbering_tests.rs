//! Tests for numbering: a fake guide, names with absolute numbers, scene rules.

use super::*;

fn ep(season: u32, number: u32, absolute: Option<u32>) -> GuideEpisode {
    GuideEpisode {
        season,
        number,
        absolute,
    }
}

/// Two specials, then season 1 with 12 episodes and season 2 with 12. No
/// absolute numbers: the guide counts them.
fn plain_guide() -> Guide {
    let mut list = vec![ep(0, 1, None), ep(0, 2, None)];
    list.extend((1..=12).map(|n| ep(1, n, None)));
    list.extend((1..=12).map(|n| ep(2, n, None)));
    Guide::new(list)
}

fn place(r: &Resolution) -> Vec<(u32, u32)> {
    r.episodes.iter().map(|e| (e.season, e.number)).collect()
}

fn of(name: &str, guide: &Guide, scene: &[SceneRule]) -> Resolution {
    resolve(guide, scene, &parse(name).episodes)
}

#[test]
fn a_scene_rule_can_join_two_guide_seasons_back_to_one() {
    // The guide splits a cour in two seasons; the group numbers it as one.
    let g = plain_guide();
    let rules = [
        SceneRule {
            scene_season: 1,
            scene_from: 1,
            season: 1,
            from: 1,
            count: Some(12),
        },
        SceneRule {
            scene_season: 1,
            scene_from: 13,
            season: 2,
            from: 1,
            count: Some(12),
        },
    ];
    assert_eq!(
        place(&of("The.Show.S01E13.1080p.WEB-DL.H.264-GRP", &g, &rules)),
        vec![(2, 1)]
    );
    assert_eq!(
        place(&of("The.Show.S01E12.1080p.WEB-DL.H.264-GRP", &g, &rules)),
        vec![(1, 12)]
    );
    // A pack of the scene season is both guide seasons.
    let r = of("The.Show.S01.1080p.BluRay.x264-GRP", &g, &rules);
    assert_eq!(r.episodes.len(), 24);
    assert_eq!((r.episodes[0].season, r.episodes[23].season), (1, 2));
}
