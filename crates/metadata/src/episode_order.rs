//! A series' guide in its episode order. The metadata provider's own season
//! list (the listing) fixes the episodes and their running (absolute)
//! numbers; the episode order fixes where each one goes. In `seasons` order
//! an episode goes to its aired season, in `absolute` order to season 1
//! under its running number. Specials always stay as the listing has them.

use std::collections::BTreeMap;

use moss_catalog::GuideSeason;

/// The `seasons` episode order: episodes in their aired seasons.
pub const ORDER_SEASONS: &str = "seasons";
/// The `absolute` episode order: every numbered episode in season 1, numbered
/// by its running number.
pub const ORDER_ABSOLUTE: &str = "absolute";

/// A (season, number) place.
pub type Place = (i64, i64);

/// The guide to store and where each episode was, is and goes. Every place
/// list holds one entry per numbered episode, entry `i` being the episode
/// with absolute number `i + 1`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GuidePlan {
    /// The guide in the series' order, specials included.
    pub seasons: Vec<GuideSeason>,
    /// Each episode's place in the listing. Episodes only the seasons layout
    /// lists follow the listing's last episode.
    pub listing: Vec<Place>,
    /// Each episode's place in the seasons layout.
    pub layout: Vec<Place>,
    /// Each episode's place in season 1 (absolute order).
    pub flat: Vec<Place>,
    /// Each episode's place in the series' order.
    pub target: Vec<Place>,
    /// Each episode's place in the other order.
    pub alternate: Vec<Place>,
    /// How many episodes the listing itself holds (the first entries).
    pub listed: usize,
    /// The target is the listing, so the listing's seasons apply to the
    /// stored seasons as they are.
    pub as_listed: bool,
    /// The target comes from the seasons layout and not from the listing.
    pub from_layout: bool,
    /// The seasons layout comes from the guide provider (set by the caller).
    pub layout_from_guide: bool,
}

impl GuidePlan {
    /// The regroup that moves stored rows to `target`. Rows may follow any of
    /// the three layouts (the listing first, then the absolute list).
    pub fn regroup(&self) -> moss_catalog::Regroup {
        let mut sources = vec![self.listing.clone()];
        for other in [&self.flat, &self.layout] {
            if !sources.contains(other) {
                sources.push(other.clone());
            }
        }
        moss_catalog::Regroup {
            target: self.target.clone(),
            sources,
            alternate: self.alternate.clone(),
        }
    }

    /// The listing place of the episode at target place `at`: the place the
    /// metadata provider knows it by. Specials keep their place. `None` for
    /// an episode the listing does not hold.
    pub fn listing_place(&self, at: Place) -> Option<Place> {
        if at.0 <= 0 {
            return Some(at);
        }
        let i = self.target.iter().position(|p| *p == at)?;
        (i < self.listed).then(|| self.listing[i])
    }
}

/// The numbered episodes of `seasons` in order, each with its season.
fn numbered(seasons: &[GuideSeason]) -> Vec<(i64, moss_catalog::GuideEpisode)> {
    let mut list: Vec<&GuideSeason> = seasons
        .iter()
        .filter(|s| s.number > 0 && !s.episodes.is_empty())
        .collect();
    list.sort_by_key(|s| s.number);
    let mut out = Vec::new();
    for season in list {
        let mut episodes = season.episodes.clone();
        episodes.sort_by_key(|e| e.number);
        out.extend(episodes.into_iter().map(|e| (season.number, e)));
    }
    out
}

/// Plans the guide. `listing` is the metadata provider's own season list,
/// `layout` the aired seasons when another source splits (or joins) the
/// listing's seasons, `order` the series' episode order.
pub fn plan(listing: &[GuideSeason], layout: Option<&[GuideSeason]>, order: &str) -> GuidePlan {
    let absolute = order == ORDER_ABSOLUTE;
    let listed_eps = numbered(listing);
    let layout_eps = layout.map(numbered).unwrap_or_else(|| listed_eps.clone());
    let total = listed_eps.len().max(layout_eps.len());

    let mut details: Vec<moss_catalog::GuideEpisode> = Vec::with_capacity(total);
    let mut listing_at: Vec<Place> = Vec::with_capacity(total);
    for (season, episode) in &listed_eps {
        listing_at.push((*season, episode.number));
        details.push(episode.clone());
    }
    while listing_at.len() < total {
        let (season, number) = listing_at.last().copied().unwrap_or((1, 0));
        listing_at.push((season, number + 1));
        details.push(layout_eps[details.len()].1.clone());
    }
    let mut layout_at: Vec<Place> = layout_eps.iter().map(|(s, e)| (*s, e.number)).collect();
    while layout_at.len() < total {
        let (season, number) = layout_at.last().copied().unwrap_or((1, 0));
        layout_at.push((season, number + 1));
    }
    let flat: Vec<Place> = (0..total).map(|i| (1, i as i64 + 1)).collect();
    let (target, alternate) = if absolute {
        (flat.clone(), layout_at.clone())
    } else {
        (layout_at.clone(), flat.clone())
    };
    let as_listed = target == listing_at;
    let from_layout = !as_listed && !absolute && layout.is_some();

    // Season details come from the source the target follows.
    let headers: BTreeMap<i64, &GuideSeason> = match (as_listed, from_layout) {
        (true, _) => listing.iter().map(|s| (s.number, s)).collect(),
        (false, true) => layout
            .unwrap_or_default()
            .iter()
            .map(|s| (s.number, s))
            .collect(),
        _ => BTreeMap::new(),
    };
    let mut out: BTreeMap<i64, GuideSeason> = BTreeMap::new();
    for (i, (season, number)) in target.iter().enumerate() {
        let entry = out.entry(*season).or_insert_with(|| {
            let header = headers.get(season);
            GuideSeason {
                number: *season,
                title: header.map(|h| h.title.clone()).unwrap_or_default(),
                overview: header.map(|h| h.overview.clone()).unwrap_or_default(),
                air_date: header.map(|h| h.air_date.clone()).unwrap_or_default(),
                ..GuideSeason::default()
            }
        });
        let mut episode = details[i].clone();
        episode.number = *number;
        episode.absolute_number = i as i64 + 1;
        entry.episodes.push(episode);
    }
    for season in out.values_mut() {
        if season.air_date.is_empty() {
            season.air_date = season
                .episodes
                .first()
                .map(|e| e.air_date.clone())
                .unwrap_or_default();
        }
        season.episode_count = season.episodes.len() as i64;
    }
    for special in listing.iter().filter(|s| s.number == 0) {
        out.insert(0, special.clone());
    }
    GuidePlan {
        seasons: out.into_values().collect(),
        listing: listing_at,
        layout: layout_at,
        flat,
        target,
        alternate,
        listed: listed_eps.len(),
        as_listed,
        from_layout,
        layout_from_guide: false,
    }
}
