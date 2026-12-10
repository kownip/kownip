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
fn the_guide_counts_absolute_numbers_and_skips_specials() {
    let g = plain_guide();
    assert_eq!(g.len(), 26);
    let r = of("[Group] The Show - 13 [1080p]", &g, &[]);
    assert_eq!(place(&r), vec![(2, 1)]);
    assert_eq!(r.episodes[0].absolute, Some(13));
    assert!(r.is_complete());
    // The last absolute number is the last episode of season 2.
    assert_eq!(
        place(&of("[Group] The Show - 24 [1080p]", &g, &[])),
        vec![(2, 12)]
    );
}

#[test]
fn an_absolute_range_crosses_seasons() {
    let g = plain_guide();
    let r = of("[Group] The Show - 11-14 [1080p]", &g, &[]);
    assert_eq!(place(&r), vec![(1, 11), (1, 12), (2, 1), (2, 2)]);
    assert!(r.is_complete());
}

#[test]
fn an_absolute_number_past_the_guide_is_missing() {
    let g = plain_guide();
    let r = of("[Group] The Show - 25 [1080p]", &g, &[]);
    assert!(r.episodes.is_empty());
    assert_eq!(r.missing, vec![Missing::Absolute(25)]);
    assert!(!r.is_complete());
    // A range that runs out: the found part is kept, the rest is missing.
    let r = of("[Group] The Show - 23-26 [1080p]", &g, &[]);
    assert_eq!(place(&r), vec![(2, 11), (2, 12)]);
    assert_eq!(
        r.missing,
        vec![Missing::Absolute(25), Missing::Absolute(26)]
    );
}

#[test]
fn numbers_from_the_provider_are_used_as_given_gaps_included() {
    // Season 2 starts at 14: absolute 13 is a recap the guide does not list.
    let mut list: Vec<GuideEpisode> = (1..=12).map(|n| ep(1, n, Some(n))).collect();
    list.extend((1..=12).map(|n| ep(2, n, Some(13 + n))));
    list.push(ep(0, 1, Some(13)));
    let g = Guide::new(list);
    let r = of("[Group] The Show - 14 [1080p]", &g, &[]);
    assert_eq!(place(&r), vec![(2, 1)]);
    // 13 is the special: the provider numbered it.
    assert_eq!(
        place(&of("[Group] The Show - 13 [1080p]", &g, &[])),
        vec![(0, 1)]
    );
    // A guide that gives numbers for season 0 only still counts the rest.
    let g = Guide::new([ep(0, 1, Some(7)), ep(1, 1, None), ep(1, 2, None)]);
    assert_eq!(
        place(&of("[Group] The Show - 2 [1080p]", &g, &[])),
        vec![(1, 2)]
    );
}

#[test]
fn a_zero_from_the_provider_means_none_and_a_repeated_place_keeps_the_first() {
    let g = Guide::new([ep(1, 1, Some(0)), ep(1, 2, None), ep(1, 1, Some(9))]);
    assert_eq!(g.len(), 2);
    let r = of("[Group] The Show - 1 [1080p]", &g, &[]);
    assert_eq!(place(&r), vec![(1, 1)]);
}

#[test]
fn season_and_episode_go_straight_to_the_guide() {
    let g = plain_guide();
    let r = of("The.Show.S02E05.1080p.WEB-DL.H.264-GRP", &g, &[]);
    assert_eq!(place(&r), vec![(2, 5)]);
    assert_eq!(r.episodes[0].absolute, Some(17));
    let r = of("The.Show.S01E11E12E13.1080p.WEB-DL.H.264-GRP", &g, &[]);
    assert_eq!(place(&r), vec![(1, 11), (1, 12)]);
    assert_eq!(r.missing, vec![Missing::Episode(1, 13)]);
    let r = of("The.Show.S05E01.1080p.WEB-DL.H.264-GRP", &g, &[]);
    assert_eq!(r.missing, vec![Missing::Episode(5, 1)]);
}

#[test]
fn a_scene_rule_moves_a_run_of_episodes() {
    // The group calls the second half of guide season 1 "season 2".
    let g = Guide::new((1..=24).map(|n| ep(1, n, None)));
    let rules = [SceneRule {
        scene_season: 2,
        scene_from: 1,
        season: 1,
        from: 13,
        count: Some(12),
    }];
    let r = of("The.Show.S02E05.1080p.WEB-DL.H.264-GRP", &g, &rules);
    assert_eq!(place(&r), vec![(1, 17)]);
    // Past the run, the rule does not apply and the guide has no season 2.
    let r = of("The.Show.S02E13.1080p.WEB-DL.H.264-GRP", &g, &rules);
    assert_eq!(r.missing, vec![Missing::Episode(2, 13)]);
    // Another season is not touched.
    let r = of("The.Show.S01E05.1080p.WEB-DL.H.264-GRP", &g, &rules);
    assert_eq!(place(&r), vec![(1, 5)]);
    // An open run (no count) covers everything from its start.
    let open = [SceneRule {
        count: None,
        ..rules[0]
    }];
    assert_eq!(
        place(&of("The.Show.S02E12.1080p.WEB-DL.H.264-GRP", &g, &open)),
        vec![(1, 24)]
    );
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

#[test]
fn a_season_pack_is_every_episode_of_the_season() {
    let g = plain_guide();
    let r = of("The.Show.S02.1080p.BluRay.x264-GRP", &g, &[]);
    assert_eq!(r.episodes.len(), 12);
    assert!(r.episodes.iter().all(|e| e.season == 2));
    // The specials are a season too.
    assert_eq!(
        of("The.Show.S00.1080p.BluRay.x264-GRP", &g, &[])
            .episodes
            .len(),
        2
    );
    // A multi-season pack is each season in turn.
    let r = of("The.Show.S01-S02.1080p.BluRay.x264-GRP", &g, &[]);
    assert_eq!(r.episodes.len(), 24);
    // A season the guide does not have.
    let r = of("The.Show.S07.1080p.BluRay.x264-GRP", &g, &[]);
    assert!(r.episodes.is_empty());
    assert_eq!(r.missing, vec![Missing::Season(7)]);
}

#[test]
fn a_name_with_no_numbers_resolves_to_nothing() {
    let g = plain_guide();
    let r = of("The.Show.1080p.BluRay.x264-GRP", &g, &[]);
    assert_eq!(r, Resolution::default());
    assert!(!r.is_complete());
    // An empty guide finds nothing, and says which numbers are missing.
    let r = of("[Group] The Show - 3 [1080p]", &Guide::default(), &[]);
    assert_eq!(r.missing, vec![Missing::Absolute(3)]);
    assert!(Guide::default().is_empty());
}
