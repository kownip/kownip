//! Releases that wait before an automatic download: every way a hold starts,
//! changes and ends.

use super::*;
use crate::blocklist::Blocklist;
use crate::delays::{DelayStore, DEFAULT_ID};
use crate::holds::{Checked, Hold, HoldError, HoldReason, HoldStore, Holds, How};
use crate::live_rules::LiveRules;
use crate::titles::TitleKind;
use moss_platform::timestamp::Duration;
use moss_release::{DelayProfile, Protocol, ReleaseLimits};
use tokio_util::sync::CancellationToken;

const GOOD: &str = "The.Movie.2021.1080p.WEB-DL.H.264-GRP";
const LESS: &str = "The.Movie.2021.720p.WEB-DL.H.264-ABC";
const HOUR: u32 = 60;

/// One film, wanted, with a Usenet delay of one hour.
struct Waiting {
    env: Env,
    films: Library,
    movie: Movie,
    requests: Arc<Requests>,
}

async fn waiting() -> Waiting {
    let mut env = env().await;
    let films = env.library(KIND_MOVIES, "hd").await;
    let movie = env.movie(&films).await;
    film_guide_row(&env).await;
    env.exec(
        "UPDATE movies SET metadata_id = 'tm-film' WHERE id = ?",
        &[&movie.id],
    )
    .await;
    let requests = Arc::new(request_service(&env));
    let w = Waiting {
        env,
        films,
        movie,
        requests,
    };
    w.delay(HOUR).await;
    w
}

impl Waiting {
    async fn profile(&self, profile: DelayProfile) {
        DelayStore::new(self.env.db.db().clone())
            .put(DEFAULT_ID, &profile)
            .await
            .unwrap()
            .expect("the default profile");
    }

    async fn delay(&self, minutes: u32) {
        self.profile(DelayProfile {
            usenet_delay: minutes,
            ..DelayProfile::default()
        })
        .await;
    }

    async fn client_enabled(&self, on: bool) {
        let flag = |on: bool| format!("\"enabled\":{on}");
        self.env
            .exec(
                "UPDATE download_clients SET body = REPLACE(body, ?, ?)",
                &[&flag(!on), &flag(on)],
            )
            .await;
    }

    async fn holds(&self) -> Vec<Hold> {
        HoldStore::new(self.env.db.db().clone())
            .list()
            .await
            .unwrap()
    }

    async fn only_hold(&self) -> Hold {
        let mut all = self.holds().await;
        assert_eq!(all.len(), 1, "{all:?}");
        all.remove(0)
    }

    /// The stored request.
    async fn request(&self, id: &str) -> RequestRecord {
        let store = RequestStore::new(self.env.db.db().clone());
        store.get(id).await.unwrap().unwrap()
    }

    /// The service as a restarted kownip builds it: only the database stays.
    fn restarted(&self) -> Holds {
        Holds::new(
            Arc::new(TitleSearch::from_db(
                self.env.db.db().clone(),
                crate::poll::PollWaker::default(),
            )),
            Arc::clone(&self.requests),
        )
    }

    async fn check(&self) -> Checked {
        self.restarted()
            .check(&CancellationToken::new())
            .await
            .unwrap()
    }

    /// A wanted request for the film, searched once by kownip itself.
    async fn searched_request(&self) -> RequestRecord {
        let new = super::super::requests::NewRequest {
            options: super::super::requests::TitleOptions {
                search: false,
                ..Default::default()
            },
            ..film_request(&self.films, "hd")
        };
        let r = self.requests.create(&ADMIN, new).await.unwrap();
        assert_eq!(r.state, "wanted", "{:?}", r.reason);
        self.requests.run_search(r).await
    }
}

/// `minutes` ago, as a feed's `pubDate`.
fn ago(minutes: i64) -> String {
    let at = Timestamp::now().sub(Duration::from_std(std::time::Duration::from_secs(
        minutes as u64 * 60,
    )));
    chrono::DateTime::from_timestamp_millis(at.0)
        .unwrap()
        .to_rfc2822()
}

fn titles(hold: &Hold) -> Vec<&str> {
    hold.releases
        .iter()
        .map(|r| r.release.title.as_str())
        .collect()
}

// --- how it starts ------------------------------------------------------------

#[tokio::test]
async fn an_automatic_search_holds_and_the_release_goes_out_when_the_wait_ends() {
    let w = waiting().await;
    w.env.list(&[LESS]);
    let r = w.env.missing().await;
    assert_eq!(
        (r.searched, r.held, r.grabbed, r.nothing_found),
        (1, 1, 0, 0)
    );
    assert_eq!(w.env.grabs_sent(), 0);

    let hold = w.only_hold().await;
    assert_eq!(hold.reason, HoldReason::Delay);
    assert_eq!(titles(&hold), [LESS]);
    let wait = hold.due_at.0 - hold.created_at.0;
    assert!((wait - i64::from(HOUR) * 60_000).abs() < 60_000, "{wait}");

    let checked = w.check().await;
    assert_eq!((checked.waiting, checked.grabbed), (1, 0));
    assert_eq!(w.only_hold().await, hold, "a check changes nothing");

    // A shorter delay counts for what waits already.
    let asked = w.env.searches().len();
    w.delay(0).await;
    assert_eq!(w.check().await.grabbed, 1);
    assert_eq!(w.env.grabs_sent(), 1);
    assert_eq!(w.env.searches().len(), asked, "the indexers are not asked");
    assert!(w.holds().await.is_empty());
}

#[tokio::test]
async fn an_old_post_does_not_wait() {
    let w = waiting().await;
    w.env.list_dated(&[(LESS, &ago(61))]);
    let r = w.env.missing().await;
    assert_eq!((r.grabbed, r.held), (1, 0));
    assert!(w.holds().await.is_empty());
}

#[tokio::test]
async fn the_rss_sync_holds_too() {
    let w = waiting().await;
    w.env.list_dated(&[(LESS, &ago(5))]);
    let r = w.env.rss().await;
    assert_eq!((r.matched, r.held, r.grabbed), (1, 1, 0));
    let due = w.only_hold().await.due_at.0 - Timestamp::now().0;
    assert!((54 * 60_000..=55 * 60_000).contains(&due), "{due}");
}

#[tokio::test]
async fn a_search_by_hand_does_not_wait_for_the_delay() {
    let w = waiting().await;
    w.env.list(&[LESS]);
    let r = w
        .env
        .search
        .search_title(TitleKind::Movie, &w.movie.id, How::ByHand, &quiet)
        .await
        .unwrap();
    assert_eq!((r.grabbed, r.held), (1, 0));
    assert!(w.holds().await.is_empty());
}

#[tokio::test]
async fn the_minimum_age_holds_a_search_by_hand_too() {
    let w = waiting().await;
    w.delay(0).await;
    let rules = LiveRules::new(ReleaseLimits {
        minimum_age_minutes: 30,
        ..ReleaseLimits::default()
    });
    let search = Arc::new(
        TitleSearch::from_db(w.env.db.db().clone(), crate::poll::PollWaker::default())
            .with_rules(rules.clone()),
    );
    w.env.list_dated(&[(LESS, &ago(5))]);
    let r = search
        .search_title(TitleKind::Movie, &w.movie.id, How::ByHand, &quiet)
        .await
        .unwrap();
    assert_eq!((r.grabbed, r.held), (0, 1));
    let hold = w.only_hold().await;
    assert_eq!(hold.reason, HoldReason::MinimumAge);
    assert!(hold.by_hand);

    // A delay set meanwhile does not hold what a person asked for.
    w.delay(HOUR).await;
    rules.set_limits(ReleaseLimits::default());
    let holds = Holds::new(search, Arc::clone(&w.requests));
    let checked = holds.check(&CancellationToken::new()).await.unwrap();
    assert_eq!(checked.grabbed, 1);
}

#[tokio::test]
async fn the_best_quality_and_a_high_score_skip_the_wait() {
    let w = waiting().await;
    let bypass = DelayProfile {
        usenet_delay: HOUR,
        bypass_if_highest_quality: true,
        ..DelayProfile::default()
    };
    w.profile(bypass).await;
    w.env.list(&[LESS]);
    assert_eq!(w.env.rss().await.held, 1);
    w.env.list(&[LESS, GOOD]);
    let r = w.env.missing().await;
    assert_eq!((r.grabbed, r.held), (1, 0));
    let grab = only_grab(&w.env).await;
    assert_eq!(grab.release_title, GOOD);
    assert!(w.holds().await.is_empty());

    let w = waiting().await;
    group_scored_profile(&w.env, "fm", 100).await;
    w.env
        .acq
        .set_library_profile(&w.films.id, "fm")
        .await
        .unwrap();
    let above = |minimum_score| DelayProfile {
        usenet_delay: HOUR,
        bypass_if_above_score: true,
        minimum_score,
        ..DelayProfile::default()
    };
    w.profile(above(101)).await;
    w.env.list(&[GOOD]);
    assert_eq!(w.env.missing().await.held, 1);
    w.profile(above(100)).await;
    assert_eq!(w.check().await.grabbed, 1);
}

#[tokio::test]
async fn a_protocol_that_is_off_is_refused() {
    let w = waiting().await;
    w.profile(DelayProfile {
        enable_usenet: false,
        preferred_protocol: Some(Protocol::Torrent),
        ..DelayProfile::default()
    })
    .await;
    w.env.list(&[GOOD]);
    let r = w.env.missing().await;
    assert_eq!((r.nothing_found, r.held, r.grabbed), (1, 0, 0));
}

// --- while it waits -------------------------------------------------------------

#[tokio::test]
async fn a_better_release_takes_the_place_and_the_wait_goes_on() {
    let w = waiting().await;
    let (old, new) = (ago(50), ago(1));
    w.env.list_dated(&[(LESS, &old)]);
    assert_eq!(w.env.rss().await.held, 1);
    let first = w.only_hold().await;

    w.env.list_dated(&[(GOOD, &new), (LESS, &old)]);
    assert_eq!(w.env.rss().await.held, 1);
    let hold = w.only_hold().await;
    assert_eq!(hold.id, first.id, "the same hold");
    assert_eq!(titles(&hold), [GOOD, LESS]);
    assert_eq!(hold.due_at, first.due_at, "the wait does not start again");

    w.delay(45).await;
    assert_eq!(w.check().await.grabbed, 1);
    assert_eq!(only_grab(&w.env).await.release_title, GOOD);
}

#[tokio::test]
async fn a_hold_is_let_go_when_nothing_wants_it() {
    // Unmonitored meanwhile.
    let w = waiting().await;
    w.env.list(&[LESS]);
    assert_eq!(w.env.missing().await.held, 1);
    w.env
        .db
        .db()
        .query("UPDATE movies SET monitored = ? WHERE id = ?")
        .bind(false)
        .bind(w.movie.id.as_str())
        .execute(w.env.db.db())
        .await
        .unwrap();
    w.delay(0).await;
    let checked = w.check().await;
    assert_eq!((checked.dropped, checked.grabbed), (1, 0));
    assert!(w.holds().await.is_empty());

    // A file came in another way.
    let w = waiting().await;
    w.env.list(&[LESS]);
    assert_eq!(w.env.missing().await.held, 1);
    w.env
        .imported_file(
            &w.films,
            OWNER_MOVIE,
            &w.movie.id,
            "The Movie (2021)/The Movie (2021) WEBDL-1080p.mkv",
            GOOD,
        )
        .await;
    w.delay(0).await;
    assert_eq!(w.check().await.dropped, 1);
    assert_eq!(w.env.grabs_sent(), 0);

    // The title is gone.
    let w = waiting().await;
    w.env.list(&[LESS]);
    assert_eq!(w.env.missing().await.held, 1);
    w.env
        .exec("DELETE FROM movies WHERE id = ?", &[&w.movie.id])
        .await;
    assert_eq!(w.check().await.dropped, 1);
}

#[tokio::test]
async fn a_download_made_by_hand_ends_the_hold() {
    let w = waiting().await;
    w.env.list(&[LESS]);
    assert_eq!(w.env.missing().await.held, 1);
    w.env.list(&[LESS, GOOD]);
    let r = w
        .env
        .search
        .search_title(TitleKind::Movie, &w.movie.id, How::ByHand, &quiet)
        .await
        .unwrap();
    assert_eq!(r.grabbed, 1);
    assert!(w.holds().await.is_empty());
    assert_eq!(w.check().await, Checked::default());
    assert_eq!(w.env.grabs_sent(), 1);
}

#[tokio::test]
async fn two_checks_at_once_download_once() {
    let w = waiting().await;
    w.env.list(&[LESS]);
    assert_eq!(w.env.missing().await.held, 1);
    w.delay(0).await;
    let (a, b) = tokio::join!(w.check(), w.check());
    assert_eq!(a.grabbed + b.grabbed, 1, "{a:?} {b:?}");
    assert_eq!(w.env.grabs_sent(), 1);
    assert!(w.holds().await.is_empty());
}

#[tokio::test]
async fn a_download_that_does_not_start_is_tried_again_later() {
    let w = waiting().await;
    w.env.list(&[LESS]);
    assert_eq!(w.env.missing().await.held, 1);
    w.client_enabled(false).await;
    w.delay(0).await;
    assert_eq!(w.check().await.failed, 1);
    let hold = w.only_hold().await;
    assert_eq!((hold.reason, hold.attempts), (HoldReason::Retry, 1));
    assert!(hold.message.is_some());
    assert!(hold.due_at > Timestamp::now());
    assert_eq!(w.check().await.waiting, 1, "not before its time");

    // A person does not wait for it.
    w.client_enabled(true).await;
    w.restarted().grab_now(&hold.id).await.unwrap();
    assert!(w.holds().await.is_empty());
}

// --- by hand ----------------------------------------------------------------------

#[tokio::test]
async fn download_now_skips_every_wait() {
    let w = waiting().await;
    w.env.list(&[LESS]);
    assert_eq!(w.env.missing().await.held, 1);
    let holds = w.restarted();
    let grab = holds.grab_now(&w.only_hold().await.id).await.unwrap();
    assert_eq!(grab.release_title, LESS);
    assert!(w.holds().await.is_empty());
    assert!(matches!(
        holds.grab_now("none").await,
        Err(HoldError::NotFound)
    ));
}

#[tokio::test]
async fn a_removed_release_goes_and_a_blocked_one_leaves_the_next() {
    let w = waiting().await;
    w.env.list(&[GOOD, LESS]);
    assert_eq!(w.env.missing().await.held, 1);
    let holds = w.restarted();
    let hold = w.only_hold().await;
    assert_eq!(titles(&hold), [GOOD, LESS]);

    holds.remove(&hold.id, true).await.unwrap();
    assert_eq!(titles(&w.only_hold().await), [LESS]);
    assert_eq!(
        Blocklist::new(w.env.db.db().clone())
            .list()
            .await
            .unwrap()
            .len(),
        1
    );
    holds.remove(&hold.id, false).await.unwrap();
    assert!(w.holds().await.is_empty());
    assert_eq!(w.env.grabs_sent(), 0);
    assert!(matches!(
        holds.remove(&hold.id, false).await,
        Err(HoldError::NotFound)
    ));
}

// --- requests ---------------------------------------------------------------------

#[tokio::test]
async fn a_request_waits_with_its_release_and_follows_it() {
    let w = waiting().await;
    w.env.list(&[LESS]);
    let r = w.searched_request().await;
    assert_eq!(r.state, "wanted");
    let hold = w.only_hold().await;
    assert_eq!(hold.request_id.as_deref(), Some(r.id.as_str()));

    w.delay(0).await;
    assert_eq!(w.check().await.grabbed, 1);
    let grabs = grabs_by_title(&w.env, &r.id).await;
    assert!(grabs.contains_key(LESS), "{grabs:?}");
    let r = w.request(&r.id).await;
    assert_eq!(r.state, "grabbed", "{:?}", r.reason);
}

#[tokio::test]
async fn a_cancelled_request_takes_its_hold_with_it() {
    let w = waiting().await;
    w.env.list(&[LESS]);
    let r = w.searched_request().await;
    assert_eq!(w.holds().await.len(), 1);
    w.requests.cancel(&ADMIN, &r.id).await.unwrap();
    assert!(w.holds().await.is_empty());

    // Closed behind the service's back: the next check sees it.
    let w = waiting().await;
    w.env.list(&[LESS]);
    let r = w.searched_request().await;
    w.env
        .exec(
            "UPDATE requests SET state = 'cancelled' WHERE id = ?",
            &[&r.id],
        )
        .await;
    w.delay(0).await;
    assert_eq!(w.check().await.dropped, 1);
    assert_eq!(w.env.grabs_sent(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_cancelled_while_its_waiting_release_goes_out_downloads_nothing() {
    let w = waiting().await;
    w.env.list(&[LESS]);
    let r = w.searched_request().await;
    assert_eq!(w.holds().await.len(), 1);
    w.delay(0).await;
    let checked = cancelled_during(&w.env, &w.requests, &r, Pause::FILE, w.check()).await;
    assert_eq!((checked.grabbed, checked.dropped), (0, 1));
    assert!(w.holds().await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_monitored_title_keeps_what_its_own_search_found_when_the_request_is_cancelled() {
    let w = waiting().await;
    w.env.list(&[LESS]);
    let r = w.searched_request().await;
    w.delay(0).await;
    // The sync reads the release for the film, and takes it for the request
    // that waits for it.
    let read = cancelled_during(&w.env, &w.requests, &r, Pause::FILE, w.env.rss()).await;
    assert_eq!((read.matched, read.grabbed, read.held), (1, 0, 1));
    assert_eq!(w.only_hold().await.request_id, None);

    assert_eq!(w.check().await.grabbed, 1);
    assert!(
        grabs_by_title(&w.env, &r.id).await.is_empty(),
        "the film's own"
    );
    assert_eq!(w.request(&r.id).await.state, "cancelled");
}

#[tokio::test]
async fn each_episode_of_a_request_waits_and_downloads_on_its_own() {
    let w = waiting().await;
    let mut env = w.env;
    let (shows, _, requests) = request_env(&mut env).await;
    let w = Waiting {
        env,
        requests: Arc::new(requests),
        ..w
    };
    w.env.list(&SINGLES);
    let r = season_request(&w.env, &shows).await;
    let r = w.requests.run_search(r).await;
    assert_eq!(r.state, "wanted", "{:?}", r.reason);
    assert_eq!(w.holds().await.len(), 3);

    // The download of one episode does not end the wait of the others.
    w.delay(0).await;
    let checked = w.check().await;
    assert_eq!((checked.grabbed, checked.dropped), (3, 0));
    assert_eq!(grabs_by_title(&w.env, &r.id).await.len(), 3);
    assert_eq!(w.request(&r.id).await.state, "grabbed");
}

#[tokio::test]
async fn nothing_is_held_beside_an_open_download() {
    let w = waiting().await;
    w.env.list(&[LESS]);
    w.delay(0).await;
    assert_eq!(w.env.missing().await.grabbed, 1);
    w.delay(HOUR).await;
    w.env.list(&[GOOD]);
    let r = w
        .env
        .search
        .search_title(TitleKind::Movie, &w.movie.id, How::Automatic, &quiet)
        .await
        .unwrap();
    assert_eq!((r.held, r.grabbed), (0, 0));
    assert!(w.holds().await.is_empty());
}

// --- season packs --------------------------------------------------------------------

#[tokio::test]
async fn a_held_pack_stays_while_enough_of_its_episodes_are_wanted() {
    const PACK: &str = "Show.S01.1080p.WEB-DL.H.264-GRP";
    let w = waiting().await;
    let mut env = w.env;
    let shows = env.library(KIND_SHOWS, "hd").await;
    let (_, eps) = env.series(&shows, &[(1, 1), (1, 2), (1, 3), (1, 4)]).await;
    // The fake indexer lists the pack for every query, the film's too.
    env.exec("DELETE FROM movies WHERE id = ?", &[&w.movie.id])
        .await;
    let w = Waiting { env, ..w };
    w.env.list(&[PACK]);
    assert_eq!(w.env.missing().await.held, 4);
    assert_eq!(w.only_hold().await.season, Some(1));

    let came = async |episode: &str| {
        w.env
            .imported_file(
                &shows,
                OWNER_EPISODE,
                &eps[episode].id,
                &format!("Show/Season 01/Show - {episode} WEBDL-1080p.mkv"),
                "Show.S01E01.1080p.WEB-DL.H.264-GRP",
            )
            .await;
    };
    came("1.1").await;
    let checked = w.check().await;
    assert_eq!((checked.waiting, checked.dropped), (1, 0));
    came("1.2").await;
    assert_eq!(w.check().await.dropped, 1);
}

#[tokio::test]
async fn a_hold_follows_its_request_to_a_replaced_quality_profile() {
    let w = waiting().await;
    w.env.list(&[LESS]);
    let r = w.searched_request().await;
    assert_eq!(w.holds().await.len(), 1);
    QualityStore::new(w.env.db.db().clone())
        .delete_profile("hd", Some("nu"))
        .await
        .unwrap();
    assert_eq!(w.check().await.waiting, 1, "it still waits");
    w.delay(0).await;
    assert_eq!(w.check().await.grabbed, 1);
    let r = w.request(&r.id).await;
    assert_eq!((r.state.as_str(), r.profile_id.as_str()), ("grabbed", "nu"));
}
