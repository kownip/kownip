//! The delay rule: whether a found release is taken now or held for a better
//! one.
//!
//! A delay profile holds a release back for some minutes after it was posted,
//! so a better release that comes a little later can take its place. Usenet
//! and torrents have their own delay, and each has one clock: it starts at the
//! oldest release of the protocol that is waiting, so a better release found
//! meanwhile does not start the wait again. A release that the profile lets
//! through (the best quality of the quality profile, or a high format score)
//! does not wait.
//!
//! The minimum age is a second wait, of Usenet only: a post needs some minutes
//! to reach every provider. Every release waits for its own age.
//!
//! Pure code: no clock and no I/O. Times are Unix milliseconds.

use super::decision::Protocol;

const MINUTE_MS: i64 = 60_000;

/// How long a release of each protocol waits, and what is let through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DelayProfile {
    /// Usenet releases may be taken.
    pub enable_usenet: bool,
    /// Torrents may be taken.
    pub enable_torrent: bool,
    /// The protocol that ranks first among otherwise equal releases. `None`:
    /// no preference.
    pub preferred_protocol: Option<Protocol>,
    /// How long a Usenet release waits, in minutes.
    pub usenet_delay: u32,
    /// How long a torrent waits, in minutes.
    pub torrent_delay: u32,
    /// A release of the best quality the quality profile allows does not wait.
    pub bypass_if_highest_quality: bool,
    /// A release that scores `minimum_score` or more does not wait.
    pub bypass_if_above_score: bool,
    /// The custom format score of `bypass_if_above_score`.
    pub minimum_score: i32,
}

impl Default for DelayProfile {
    /// Nothing waits, and both protocols are equal.
    fn default() -> DelayProfile {
        DelayProfile {
            enable_usenet: true,
            enable_torrent: true,
            preferred_protocol: None,
            usenet_delay: 0,
            torrent_delay: 0,
            bypass_if_highest_quality: false,
            bypass_if_above_score: false,
            minimum_score: 0,
        }
    }
}

impl DelayProfile {
    /// Whether releases of `protocol` may be taken.
    pub fn allows(&self, protocol: Protocol) -> bool {
        match protocol {
            Protocol::Usenet => self.enable_usenet,
            Protocol::Torrent => self.enable_torrent,
        }
    }

    /// How long a release of `protocol` waits, in minutes.
    pub fn delay(&self, protocol: Protocol) -> u32 {
        match protocol {
            Protocol::Usenet => self.usenet_delay,
            Protocol::Torrent => self.torrent_delay,
        }
    }

    /// Whether `c` does not wait. Only a release of the preferred protocol is
    /// let through; with no preference, every protocol is.
    fn lets_through(&self, c: &Candidate) -> bool {
        self.preferred_protocol.is_none_or(|p| p == c.protocol)
            && ((self.bypass_if_highest_quality && c.highest_quality)
                || (self.bypass_if_above_score && c.score >= self.minimum_score))
    }
}

/// An accepted release, as the rule sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    /// How it is fetched.
    pub protocol: Protocol,
    /// When it was posted, when the indexer says.
    pub posted: Option<i64>,
    /// When kownip found it.
    pub found: i64,
    /// It has the best quality the quality profile allows.
    pub highest_quality: bool,
    /// Its custom format score.
    pub score: i32,
}

impl Candidate {
    /// When its wait starts: at the post, or when it was found if the indexer
    /// gives no date or one in the future.
    fn start(&self) -> i64 {
        self.posted.unwrap_or(self.found).min(self.found)
    }
}

/// How patient a search is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Patience {
    /// kownip searches on its own: the delay and the minimum age hold.
    Automatic,
    /// A person started the search: only the minimum age holds.
    ByHand,
}

/// What a release waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The delay profile.
    Delay,
    /// The minimum age of a Usenet post.
    MinimumAge,
}

/// What to do with the releases found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Take one now: the places of the releases that may be taken, best first.
    Take(Vec<usize>),
    /// Hold them.
    Wait {
        /// When the first one may be taken.
        until: i64,
        /// What it waits for.
        why: Why,
    },
}

/// Decides about `ranked`, the accepted releases best first, at `now`. With no
/// release the answer is an empty [`Verdict::Take`].
pub fn verdict(
    profile: &DelayProfile,
    minimum_age_minutes: u32,
    patience: Patience,
    ranked: &[Candidate],
    now: i64,
) -> Verdict {
    let ready: Vec<(i64, Why)> = ranked
        .iter()
        .map(|c| {
            let delayed = if patience == Patience::ByHand || profile.lets_through(c) {
                i64::MIN
            } else {
                clock(ranked, c.protocol) + i64::from(profile.delay(c.protocol)) * MINUTE_MS
            };
            let aged = match c.posted {
                Some(at) if c.protocol == Protocol::Usenet && minimum_age_minutes > 0 => {
                    at.min(c.found) + i64::from(minimum_age_minutes) * MINUTE_MS
                }
                _ => i64::MIN,
            };
            if aged > delayed {
                (aged, Why::MinimumAge)
            } else {
                (delayed, Why::Delay)
            }
        })
        .collect();
    let take: Vec<usize> = (0..ranked.len()).filter(|&n| ready[n].0 <= now).collect();
    if take.is_empty() {
        if let Some(&(until, why)) = ready.iter().min_by_key(|(at, _)| *at) {
            return Verdict::Wait { until, why };
        }
    }
    Verdict::Take(take)
}

/// When the wait of `protocol` started: at its oldest release.
fn clock(ranked: &[Candidate], protocol: Protocol) -> i64 {
    ranked
        .iter()
        .filter(|c| c.protocol == protocol)
        .map(Candidate::start)
        .min()
        .unwrap_or(i64::MIN / 2)
}

/// The places of `ranked` to keep when only `most` can be: the best ones, and
/// the oldest of each protocol, which carries that protocol's clock.
pub fn keep(ranked: &[Candidate], most: usize) -> Vec<usize> {
    (0..ranked.len())
        .filter(|&n| {
            n < most
                || !ranked.iter().enumerate().any(|(k, other)| {
                    other.protocol == ranked[n].protocol
                        && (other.start(), k) < (ranked[n].start(), n)
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000 * MINUTE_MS;

    /// A release posted and found `minutes` ago.
    fn posted(protocol: Protocol, minutes: i64) -> Candidate {
        Candidate {
            protocol,
            posted: Some(NOW - minutes * MINUTE_MS),
            found: NOW,
            highest_quality: false,
            score: 0,
        }
    }

    fn usenet(minutes: i64) -> Candidate {
        posted(Protocol::Usenet, minutes)
    }

    fn torrent(minutes: i64) -> Candidate {
        posted(Protocol::Torrent, minutes)
    }

    fn delays(usenet_delay: u32, torrent_delay: u32) -> DelayProfile {
        DelayProfile {
            usenet_delay,
            torrent_delay,
            ..DelayProfile::default()
        }
    }

    fn auto(profile: &DelayProfile, age: u32, ranked: &[Candidate]) -> Verdict {
        verdict(profile, age, Patience::Automatic, ranked, NOW)
    }

    fn wait(minutes: i64, why: Why) -> Verdict {
        Verdict::Wait {
            until: NOW + minutes * MINUTE_MS,
            why,
        }
    }

    #[test]
    fn nothing_waits_without_a_delay() {
        assert_eq!(
            auto(&DelayProfile::default(), 0, &[usenet(0), torrent(0)]),
            Verdict::Take(vec![0, 1])
        );
        assert_eq!(
            auto(&delays(60, 60), 60, &[]),
            Verdict::Take(Vec::new()),
            "no release, nothing to wait for"
        );
    }

    #[test]
    fn each_protocol_has_its_own_delay() {
        let p = delays(60, 120);
        assert_eq!(auto(&p, 0, &[usenet(20)]), wait(40, Why::Delay));
        assert_eq!(auto(&p, 0, &[torrent(20)]), wait(100, Why::Delay));
        assert_eq!(auto(&p, 0, &[usenet(60)]), Verdict::Take(vec![0]));
        // The better torrent still waits; the Usenet release does not.
        assert_eq!(
            auto(&p, 0, &[torrent(60), usenet(60)]),
            Verdict::Take(vec![1])
        );
        // The hold ends when the first of them may be taken.
        assert_eq!(
            auto(&p, 0, &[torrent(30), usenet(30)]),
            wait(30, Why::Delay)
        );
    }

    #[test]
    fn a_better_release_does_not_start_the_wait_again() {
        let p = delays(60, 0);
        assert_eq!(auto(&p, 0, &[usenet(5), usenet(50)]), wait(10, Why::Delay));
        assert_eq!(
            auto(&p, 0, &[usenet(5), usenet(60)]),
            Verdict::Take(vec![0, 1])
        );
    }

    #[test]
    fn a_post_without_a_date_or_from_the_future_waits_from_when_it_was_found() {
        let p = delays(60, 0);
        let undated = Candidate {
            posted: None,
            found: NOW - 10 * MINUTE_MS,
            ..usenet(0)
        };
        assert_eq!(auto(&p, 0, &[undated]), wait(50, Why::Delay));
        let future = Candidate {
            posted: Some(NOW + 500 * MINUTE_MS),
            ..undated
        };
        assert_eq!(auto(&p, 0, &[future]), wait(50, Why::Delay));
        // An unknown age passes the minimum age.
        assert_eq!(
            auto(&DelayProfile::default(), 30, &[undated]),
            Verdict::Take(vec![0])
        );
    }

    #[test]
    fn the_minimum_age_holds_each_usenet_post_for_itself() {
        let p = DelayProfile::default();
        assert_eq!(auto(&p, 30, &[usenet(10)]), wait(20, Why::MinimumAge));
        assert_eq!(
            auto(&p, 30, &[usenet(10), usenet(30)]),
            Verdict::Take(vec![1])
        );
        assert_eq!(auto(&p, 30, &[torrent(0)]), Verdict::Take(vec![0]));
        // Both waits: the longer one counts.
        assert_eq!(
            auto(&delays(60, 0), 90, &[usenet(10)]),
            wait(80, Why::MinimumAge)
        );
        assert_eq!(
            auto(&delays(60, 0), 30, &[usenet(10)]),
            wait(50, Why::Delay)
        );
    }

    #[test]
    fn a_search_by_hand_waits_only_for_the_minimum_age() {
        let p = delays(60, 60);
        let by_hand = |ranked: &[Candidate], age| verdict(&p, age, Patience::ByHand, ranked, NOW);
        assert_eq!(by_hand(&[usenet(0)], 0), Verdict::Take(vec![0]));
        assert_eq!(by_hand(&[usenet(0)], 15), wait(15, Why::MinimumAge));
    }

    #[test]
    fn the_best_quality_is_let_through() {
        let best = |c: Candidate| Candidate {
            highest_quality: true,
            ..c
        };
        let mut p = DelayProfile {
            bypass_if_highest_quality: true,
            ..delays(60, 60)
        };
        assert_eq!(auto(&p, 0, &[best(usenet(0))]), Verdict::Take(vec![0]));
        assert_eq!(auto(&p, 0, &[usenet(0)]), wait(60, Why::Delay));
        // Only the release itself: another one still waits.
        assert_eq!(
            auto(&p, 0, &[usenet(0), best(usenet(0))]),
            Verdict::Take(vec![1])
        );
        // Only the preferred protocol.
        p.preferred_protocol = Some(Protocol::Usenet);
        assert_eq!(auto(&p, 0, &[best(torrent(0))]), wait(60, Why::Delay));
        assert_eq!(auto(&p, 0, &[best(usenet(0))]), Verdict::Take(vec![0]));
        // It does not skip the minimum age.
        assert_eq!(auto(&p, 30, &[best(usenet(0))]), wait(30, Why::MinimumAge));
    }

    #[test]
    fn a_high_score_is_let_through() {
        let scored = |score| Candidate { score, ..usenet(0) };
        let p = DelayProfile {
            bypass_if_above_score: true,
            minimum_score: 100,
            ..delays(60, 60)
        };
        assert_eq!(auto(&p, 0, &[scored(99)]), wait(60, Why::Delay));
        assert_eq!(auto(&p, 0, &[scored(100)]), Verdict::Take(vec![0]));
        let off = DelayProfile {
            bypass_if_above_score: false,
            ..p
        };
        assert_eq!(auto(&off, 0, &[scored(500)]), wait(60, Why::Delay));
    }

    #[test]
    fn a_protocol_can_be_switched_off() {
        let p = DelayProfile {
            enable_torrent: false,
            ..DelayProfile::default()
        };
        assert!(p.allows(Protocol::Usenet));
        assert!(!p.allows(Protocol::Torrent));
    }

    #[test]
    fn the_kept_ones_carry_the_clock() {
        let ranked = [usenet(1), usenet(2), usenet(3), usenet(50), torrent(5)];
        assert_eq!(keep(&ranked, 2), vec![0, 1, 3, 4]);
        assert_eq!(keep(&ranked, 5), vec![0, 1, 2, 3, 4]);
        let p = delays(60, 60);
        let kept: Vec<Candidate> = keep(&ranked, 2).into_iter().map(|n| ranked[n]).collect();
        assert_eq!(auto(&p, 0, &kept), auto(&p, 0, &ranked));
    }
}
