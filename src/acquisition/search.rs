//! A release search: one query sent to every enabled indexer at once, every
//! item judged by the decision engine, the accepted ones ranked.

use futures_util::future::join_all;
use thiserror::Error;

use crate::admin::acquisition::store::{Store as IndexerStore, StoredIndexer};
use crate::admin::quality::store::{Error as QualityError, Store as QualityStore};
use crate::indexer::{self, Caps, FetchError, IndexerRelease, Query};
use crate::release::{
    decide, rank, Blocked, Context, Decided, Decision, FormatSet, Propers, Protocol, Quality,
    Release, SizeLimits, TermSet,
};
use crate::timestamp::Timestamp;

/// How many result pages one indexer is read for.
pub const PAGES: u32 = 3;

/// The code of the refusal this module adds to the engine's.
pub const NOT_ENOUGH_SEEDERS: &str = "not_enough_seeders";

/// What to search for, and how to judge it.
#[derive(Debug, Clone)]
pub struct SearchInput {
    /// The query sent to the indexers.
    pub query: Query,
    /// The quality profile that judges the releases.
    pub profile_id: String,
    /// The runtime of the film or of one episode, for the size limits.
    pub runtime_minutes: Option<f64>,
    /// The title is anime (ranks batches first).
    pub anime: bool,
    /// An administrator started it: indexers enabled for interactive search
    /// are asked; otherwise those enabled for automatic search.
    pub interactive: bool,
    /// Releases that failed before, beyond the stored blocklist (which is
    /// always applied).
    pub blocklist: Vec<Blocked>,
}

/// One refusal, from the engine or from this module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The stable code.
    pub code: &'static str,
    /// What happened, in a sentence.
    pub text: String,
}

/// One release an indexer listed, with the verdict.
#[derive(Debug, Clone)]
pub struct Found {
    /// The indexer's id.
    pub indexer_id: String,
    /// The indexer's name.
    pub indexer_name: String,
    /// How it is fetched.
    pub protocol: Protocol,
    /// The item as the indexer listed it.
    pub item: IndexerRelease,
    /// The release as the engine saw it.
    pub release: Release,
    /// The engine's verdict.
    pub decision: Decision,
    /// Every refusal; empty when accepted.
    pub refusals: Vec<Refusal>,
    /// The place among the accepted releases, 1 first; `None` when refused.
    pub rank: Option<usize>,
}

impl Found {
    /// Whether the release may be grabbed.
    pub fn accepted(&self) -> bool {
        self.refusals.is_empty()
    }
}

/// An indexer that could not be searched.
#[derive(Debug, Clone, PartialEq)]
pub struct IndexerFailure {
    /// The indexer's id.
    pub indexer_id: String,
    /// The indexer's name.
    pub indexer_name: String,
    /// What went wrong.
    pub error: FetchError,
}

/// The result of a search.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    /// The accepted releases, best first, then the refused ones in indexer
    /// order.
    pub found: Vec<Found>,
    /// The indexers that failed.
    pub failures: Vec<IndexerFailure>,
    /// How many indexers were asked.
    pub asked: usize,
}

/// A search that could not run.
#[derive(Debug, Error)]
pub enum Error {
    /// No profile has the id.
    #[error("search: no such quality profile")]
    ProfileNotFound,
    /// A store failed.
    #[error("search: {0}")]
    Store(String),
}

/// Runs searches.
#[derive(Clone)]
pub struct Searcher {
    indexers: IndexerStore,
    quality: QualityStore,
    blocklist: super::blocklist::Blocklist,
    http: reqwest::Client,
}

/// What one indexer answered.
struct Answer {
    indexer: StoredIndexer,
    result: Result<Vec<IndexerRelease>, FetchError>,
}

impl Searcher {
    /// A searcher over the stores, fetching with `http`.
    pub fn new(indexers: IndexerStore, quality: QualityStore, http: reqwest::Client) -> Searcher {
        Searcher {
            blocklist: super::blocklist::Blocklist::new(indexers.db()),
            indexers,
            quality,
            http,
        }
    }

    /// Asks one indexer: its stored caps (fetched and kept when missing),
    /// then the query.
    async fn ask(&self, indexer: StoredIndexer, query: &Query) -> Answer {
        let feed = indexer.row.settings.feed(&indexer.row.secret);
        let caps: Caps = match &indexer.caps {
            Some(caps) => caps.clone(),
            None => match indexer::fetch_caps(&self.http, &feed).await {
                Ok(caps) => {
                    // A failed write only means the caps are fetched again.
                    let _ = self.indexers.set_caps(&indexer.row.id, &caps).await;
                    caps
                }
                Err(e) => {
                    return Answer {
                        indexer,
                        result: Err(e),
                    }
                }
            },
        };
        let result = indexer::fetch_results(&self.http, &feed, &caps, query, PAGES).await;
        Answer { indexer, result }
    }

    /// Runs `input` against every enabled indexer and judges what they list.
    pub async fn search(&self, input: &SearchInput) -> Result<Outcome, Error> {
        let stored = match self.quality.get_profile(&input.profile_id).await {
            Ok(p) => p,
            Err(QualityError::NotFound) => return Err(Error::ProfileNotFound),
            Err(e) => return Err(Error::Store(e.to_string())),
        };
        let formats = self
            .quality
            .list_formats()
            .await
            .map_err(|e| Error::Store(e.to_string()))?;
        let overrides = self
            .quality
            .size_overrides()
            .await
            .map_err(|e| Error::Store(e.to_string()))?;
        let limits: Vec<(Quality, SizeLimits)> = Quality::all()
            .map(|q| {
                (
                    q,
                    overrides
                        .get(&q)
                        .copied()
                        .unwrap_or_else(|| q.default_limits()),
                )
            })
            .collect();
        let mut blocked = input.blocklist.clone();
        blocked.extend(
            self.blocklist
                .blocked()
                .await
                .map_err(|e| Error::Store(e.to_string()))?,
        );
        let format_set = FormatSet::new(formats.iter().map(|f| (f.id.as_str(), &f.format)));
        let terms = TermSet::default();
        let ctx = Context {
            profile: &stored.profile,
            formats: &format_set,
            terms: &terms,
            limits: &limits,
            runtime_minutes: input.runtime_minutes,
            blocklist: &blocked,
            held: None,
            propers: Propers::default(),
            preferred_protocol: None,
            prefer_indexer_flags: false,
            anime: input.anime,
        };

        let indexers: Vec<StoredIndexer> = self
            .indexers
            .list_indexers()
            .await
            .map_err(|e| Error::Store(e.to_string()))?
            .into_iter()
            .filter(|i| {
                let s = &i.row.settings;
                if input.interactive {
                    s.enable_interactive_search
                } else {
                    s.enable_automatic_search
                }
            })
            .collect();
        let asked = indexers.len();
        let answers = join_all(indexers.into_iter().map(|i| self.ask(i, &input.query))).await;

        let now = Timestamp::now();
        let mut outcome = Outcome {
            asked,
            ..Outcome::default()
        };
        for answer in answers {
            let settings = &answer.indexer.row.settings;
            let items = match answer.result {
                Ok(items) => items,
                Err(error) => {
                    outcome.failures.push(IndexerFailure {
                        indexer_id: answer.indexer.row.id.clone(),
                        indexer_name: settings.name.clone(),
                        error,
                    });
                    continue;
                }
            };
            let protocol = settings.indexer_kind().protocol();
            for item in items {
                let release = item.to_release(protocol, settings.priority, now);
                let decision = decide(&ctx, &release);
                let mut refusals: Vec<Refusal> = decision
                    .rejections
                    .iter()
                    .map(|r| Refusal {
                        code: r.code.code(),
                        text: r.text.clone(),
                    })
                    .collect();
                if protocol == Protocol::Torrent {
                    if let Some(seeders) = release.seeders {
                        if seeders < settings.minimum_seeders {
                            refusals.push(Refusal {
                                code: NOT_ENOUGH_SEEDERS,
                                text: format!(
                                    "{seeders} seeders, the indexer asks for at least {}",
                                    settings.minimum_seeders
                                ),
                            });
                        }
                    }
                }
                outcome.found.push(Found {
                    indexer_id: answer.indexer.row.id.clone(),
                    indexer_name: settings.name.clone(),
                    protocol,
                    item,
                    release,
                    decision,
                    refusals,
                    rank: None,
                });
            }
        }

        // Rank the accepted ones; the engine ranks only what it accepted, so
        // releases this module refused are left out first.
        let accepted: Vec<usize> = (0..outcome.found.len())
            .filter(|&n| outcome.found[n].accepted())
            .collect();
        let decided: Vec<Decided> = accepted
            .iter()
            .map(|&n| Decided {
                release: &outcome.found[n].release,
                decision: &outcome.found[n].decision,
            })
            .collect();
        let order: Vec<usize> = rank(&ctx, &decided)
            .into_iter()
            .map(|k| accepted[k])
            .collect();
        for (place, &n) in order.iter().enumerate() {
            outcome.found[n].rank = Some(place + 1);
        }
        outcome.found.sort_by_key(|f| f.rank.unwrap_or(usize::MAX));
        Ok(outcome)
    }
}
