//! Numbering: from the numbers in a release name to episodes of the guide.
//!
//! A name can number an episode three ways: season and episode (`S02E05`), an
//! absolute number (`Show - 29`, common for anime), or a season only (a pack).
//! The guide of the title (every season and episode the provider lists) says
//! which episodes these are. Pure code: the guide and the scene rules come
//! from the caller; nothing is fetched here.
//!
//! **Absolute numbers.** Many providers list the absolute number of each
//! episode. When the guide has none for a regular season, the numbers are
//! counted here: the episodes of seasons 1 and up in order, from 1. Season 0
//! (specials) never gets a counted number. When the provider gives numbers, they
//! are used as they are, gaps included.
//!
//! **Scene rules.** A release group may number episodes in another way than the
//! guide (a season the guide joins or splits). A [`SceneRule`] maps a run of
//! episodes of a scene season to a run of the guide. moss has no source for
//! these rules yet: the caller passes the ones it has (none is fine).

use std::collections::HashMap;

use super::Episodes;

/// One episode in the guide of a title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuideEpisode {
    /// The season. 0 is the specials.
    pub season: u32,
    /// The episode in the season.
    pub number: u32,
    /// The number in the whole show, when the provider gives one.
    pub absolute: Option<u32>,
}

/// The episodes of a title, ready to look up.
#[derive(Debug, Clone, Default)]
pub struct Guide {
    /// In order of season, then number; one entry for each place.
    episodes: Vec<GuideEpisode>,
    by_place: HashMap<(u32, u32), usize>,
    by_absolute: HashMap<u32, usize>,
}

impl Guide {
    /// Builds the guide. An episode listed twice keeps its first entry.
    pub fn new(episodes: impl IntoIterator<Item = GuideEpisode>) -> Guide {
        let mut list: Vec<GuideEpisode> = episodes
            .into_iter()
            .map(|mut e| {
                // 0 is how some providers write "none".
                if e.absolute == Some(0) {
                    e.absolute = None;
                }
                e
            })
            .collect();
        // Stable sort: of two entries for one place, the first listed stays first.
        list.sort_by_key(|e| (e.season, e.number));
        list.dedup_by_key(|e| (e.season, e.number));
        let provided = list.iter().any(|e| e.season > 0 && e.absolute.is_some());
        if !provided {
            let mut count = 0;
            for e in &mut list {
                e.absolute = if e.season > 0 {
                    count += 1;
                    Some(count)
                } else {
                    None
                };
            }
        }
        let mut by_place = HashMap::new();
        let mut by_absolute = HashMap::new();
        for (i, e) in list.iter().enumerate() {
            by_place.insert((e.season, e.number), i);
            if let Some(a) = e.absolute {
                by_absolute.entry(a).or_insert(i);
            }
        }
        Guide {
            episodes: list,
            by_place,
            by_absolute,
        }
    }

    /// How many episodes the guide holds, specials included.
    pub fn len(&self) -> usize {
        self.episodes.len()
    }

    /// Whether the guide holds no episode.
    pub fn is_empty(&self) -> bool {
        self.episodes.is_empty()
    }

    fn at(&self, season: u32, number: u32) -> Option<&GuideEpisode> {
        self.by_place
            .get(&(season, number))
            .map(|i| &self.episodes[*i])
    }

    /// The episodes of `season` from `number` on, at most `count` of them.
    fn run(&self, season: u32, number: u32, count: Option<u32>) -> Vec<&GuideEpisode> {
        self.episodes
            .iter()
            .filter(|e| e.season == season && e.number >= number)
            .take(count.map_or(usize::MAX, |c| c as usize))
            .collect()
    }
}

/// A map from a run of scene numbers to a run of the guide: scene episode
/// `scene_from + k` of `scene_season` is guide episode `from + k` of `season`,
/// for `k` below `count` (no `count`: to the end of the run).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SceneRule {
    /// The season as the release group numbers it.
    pub scene_season: u32,
    /// The first scene episode the rule covers.
    pub scene_from: u32,
    /// The guide season the run goes to.
    pub season: u32,
    /// The guide episode that `scene_from` is.
    pub from: u32,
    /// How many episodes the rule covers.
    pub count: Option<u32>,
}

impl SceneRule {
    fn map(&self, season: u32, number: u32) -> Option<(u32, u32)> {
        if season != self.scene_season || number < self.scene_from {
            return None;
        }
        let k = number - self.scene_from;
        if self.count.is_some_and(|c| k >= c) {
            return None;
        }
        Some((self.season, self.from + k))
    }
}

/// An episode of the guide that a name points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resolved {
    /// The season in the guide.
    pub season: u32,
    /// The episode in the season.
    pub number: u32,
    /// The number in the whole show, when the guide has one.
    pub absolute: Option<u32>,
}

/// A number in the name that the guide does not have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// An absolute number.
    Absolute(u32),
    /// A season and episode, as the name wrote them.
    Episode(u32, u32),
    /// A season pack for a season with no episode in the guide.
    Season(u32),
}

/// What a name points at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolution {
    /// The episodes found, in the order of the name.
    pub episodes: Vec<Resolved>,
    /// The numbers that the guide does not have.
    pub missing: Vec<Missing>,
}

impl Resolution {
    /// True when the name pointed at something and every number was found.
    pub fn is_complete(&self) -> bool {
        !self.episodes.is_empty() && self.missing.is_empty()
    }
}

fn resolved(e: &GuideEpisode) -> Resolved {
    Resolved {
        season: e.season,
        number: e.number,
        absolute: e.absolute,
    }
}

/// Finds the episodes of `guide` that `numbers` (from a parsed name) point at.
///
/// - Season and episode numbers go through the first scene rule that covers
///   them, then to the guide. With several seasons named, the first is used.
/// - Absolute numbers (with no season) are looked up in the guide.
/// - A season with no episode number is a pack: all its episodes (for a scene
///   season, those its rules cover).
/// - A name with no numbers resolves to nothing, and nothing is missing.
pub fn resolve(guide: &Guide, scene: &[SceneRule], numbers: &Episodes) -> Resolution {
    let mut out = Resolution::default();
    if !numbers.episodes.is_empty() {
        let season = numbers.seasons.first().copied().unwrap_or(1);
        for &number in &numbers.episodes {
            let (s, n) = scene
                .iter()
                .find_map(|r| r.map(season, number))
                .unwrap_or((season, number));
            match guide.at(s, n) {
                Some(e) => out.episodes.push(resolved(e)),
                None => out.missing.push(Missing::Episode(season, number)),
            }
        }
    } else if !numbers.absolute.is_empty() {
        for &a in &numbers.absolute {
            match guide.by_absolute.get(&a) {
                Some(i) => out.episodes.push(resolved(&guide.episodes[*i])),
                None => out.missing.push(Missing::Absolute(a)),
            }
        }
    } else if numbers.full_season {
        for &season in &numbers.seasons {
            let before = out.episodes.len();
            let mut rules: Vec<&SceneRule> =
                scene.iter().filter(|r| r.scene_season == season).collect();
            rules.sort_by_key(|r| r.scene_from);
            if rules.is_empty() {
                out.episodes
                    .extend(guide.run(season, 0, None).into_iter().map(resolved));
            } else {
                for r in rules {
                    out.episodes.extend(
                        guide
                            .run(r.season, r.from, r.count)
                            .into_iter()
                            .map(resolved),
                    );
                }
            }
            if out.episodes.len() == before {
                out.missing.push(Missing::Season(season));
            }
        }
    }
    out
}
