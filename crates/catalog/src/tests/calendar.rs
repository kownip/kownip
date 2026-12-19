//! The calendar routes, through the router.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use http::Method;
use moss_platform::changes::Change;
use moss_platform::identity;
use serde_json::{json, Value};

use super::*;

/// The libraries each user may see; a test may change them.
#[derive(Default)]
struct Grants(Mutex<HashMap<String, Vec<String>>>);

#[async_trait::async_trait]
impl identity::Access for Grants {
    async fn libraries(&self, user_id: &str) -> std::result::Result<Vec<String>, identity::Error> {
        let grants = self.0.lock().expect("grants");
        Ok(grants.get(user_id).cloned().unwrap_or_default())
    }
}

impl Grants {
    fn set(&self, user: &str, libraries: &[&Library]) {
        self.0.lock().expect("grants").insert(
            user.to_string(),
            libraries.iter().map(|l| l.id.clone()).collect(),
        );
    }
}

/// Users `ann` and `ben`, who both see the library `shows`.
struct World {
    env: Env,
    grants: Arc<Grants>,
    shows: Library,
}

impl World {
    async fn new() -> World {
        let grants = Arc::new(Grants::default());
        let env = env_with(Some(Arc::clone(&grants) as Arc<dyn identity::Access>)).await;
        let shows = show_library(&env.store).await;
        let world = World { env, grants, shows };
        for user in ["ann", "ben"] {
            world
                .exec(&format!(
                    "INSERT INTO users (id, username, display_name, created_at, updated_at) \
                     VALUES ('{user}', '{user}', '{user}', 1, 1)"
                ))
                .await;
            world.grants.set(user, &[&world.shows]);
        }
        world
    }

    async fn exec(&self, sql: &str) {
        self.env.db.db().execute(sql).await.expect(sql);
    }

    async fn rows(&self) -> i64 {
        count(
            &self.env.db,
            "SELECT COUNT(*) AS n FROM calendar_series",
            &[],
        )
        .await
    }

    /// A series with season 1.
    async fn show(&self, title: &str) -> (Series, Season) {
        let series = series(&self.env.store, &self.shows, title, 2020).await;
        let season = season(&self.env.store, &series, 1).await;
        (series, season)
    }

    async fn airs(&self, season: &Season, number: i64, date: &str) -> Episode {
        let title = format!("Episode {number}");
        let episode = episode(&self.env.store, season, number, &title).await;
        self.env
            .db
            .query("UPDATE episodes SET air_date = ? WHERE id = ?")
            .bind(date)
            .bind(episode.id.as_str())
            .execute(self.env.db.db())
            .await
            .expect("air date");
        episode
    }

    async fn send(&self, method: Method, user: &str, series: &str) -> Reply {
        let target = format!("/api/v1/me/calendar/series/{series}");
        self.env.request(method, &target, Some(user), None).await
    }

    async fn add(&self, user: &str, series: &Series) {
        assert_eq!(self.send(Method::PUT, user, &series.id).await.status, 204);
    }

    async fn items(&self, user: &str, target: &str) -> Vec<Value> {
        let reply = self
            .env
            .get_as(user, &format!("/api/v1/me/calendar{target}"))
            .await;
        assert_eq!(reply.status, 200, "{target}: {}", reply.text());
        reply.json()["items"].as_array().expect("items").clone()
    }

    /// The air dates and titles of a range.
    async fn range(&self, user: &str, from: &str, to: &str) -> Vec<(String, String)> {
        self.items(user, &format!("?from={from}&to={to}"))
            .await
            .iter()
            .map(|e| (text(e, "air_date"), text(e, "title")))
            .collect()
    }

    /// The series titles of a list, each with the date of its next episode.
    async fn next(&self, user: &str, list: &str, from: &str) -> Vec<(String, Option<String>)> {
        self.items(user, &format!("/{list}?from={from}"))
            .await
            .iter()
            .map(|s| {
                let next = &s["next_episode"];
                (
                    text(s, "title"),
                    (!next.is_null()).then(|| text(next, "air_date")),
                )
            })
            .collect()
    }
}

fn text(value: &Value, field: &str) -> String {
    value[field].as_str().unwrap_or_default().to_string()
}

fn pairs<const N: usize>(want: [(&str, &str); N]) -> Vec<(String, String)> {
    want.map(|(a, b)| (a.to_string(), b.to_string())).into()
}

fn nexts<const N: usize>(want: [(&str, Option<&str>); N]) -> Vec<(String, Option<String>)> {
    want.map(|(a, b)| (a.to_string(), b.map(str::to_string)))
        .into()
}

#[tokio::test]
async fn a_range_holds_both_its_ends_and_only_episodes_with_a_date() {
    let w = World::new().await;
    let (series, season) = w.show("Show").await;
    for (number, date) in [
        (1, "2026-11-30"),
        (2, "2026-12-01"),
        (3, "2026-12-31"),
        (4, "2027-01-01"),
        (5, ""),
        (6, "2026-12"),
        (7, "TBA"),
        // The date with more text after it: it airs on that day.
        (8, "2026-12-31T20:00:00Z"),
    ] {
        w.airs(&season, number, date).await;
    }
    episode(&w.env.store, &season, 9, "No date").await;
    w.add("ann", &series).await;
    assert_eq!(
        w.range("ann", "2026-12-01", "2026-12-31").await,
        pairs([
            ("2026-12-01", "Episode 2"),
            ("2026-12-31", "Episode 3"),
            ("2026-12-31", "Episode 8"),
        ])
    );
    // One day is a range.
    assert_eq!(
        w.range("ann", "2026-12-31", "2026-12-31").await.len(),
        2,
        "one day"
    );
    assert_eq!(
        w.next("ann", "series", "2027-01-01").await,
        nexts([("Show", Some("2027-01-01"))])
    );
    // `TBA` sorts after every date and is not a next episode.
    assert_eq!(
        w.next("ann", "series", "2027-01-02").await,
        nexts([("Show", None)])
    );
}

#[tokio::test]
async fn a_bad_date_or_range_is_refused_and_names_the_field() {
    let w = World::new().await;
    for (target, field, got) in [
        ("", "from", "missing"),
        ("?to=2026-12-31", "from", "missing"),
        ("?from=%20&to=2026-12-31", "from", "missing"),
        ("?from=2026-12-01", "to", "missing"),
        ("?from=2026-12-01&to=", "to", "missing"),
        ("?from=2026-2-1&to=2026-03-01", "from", "malformed"),
        ("?from=2026-02-30&to=2026-03-01", "from", "malformed"),
        (
            "?from=2026-12-01T00:00:00Z&to=2026-12-31",
            "from",
            "malformed",
        ),
        ("?from=%202026-12-01&to=2026-12-31", "from", "malformed"),
        ("?from=2026-12-01&to=tomorrow", "to", "malformed"),
        ("?from=2026-12-02&to=2026-12-01", "to", "invalid"),
        ("?from=2026-01-01&to=2026-04-12", "to", "invalid"),
        ("/series", "from", "missing"),
        ("/series?from=2026-13-01", "from", "malformed"),
        ("/suggestions", "from", "missing"),
        ("/suggestions?from=today", "from", "malformed"),
    ] {
        let reply = w
            .env
            .get_as("ann", &format!("/api/v1/me/calendar{target}"))
            .await;
        assert_eq!(reply.status, 400, "{target}: {}", reply.text());
        assert_eq!(reply.error_code(), "invalid_date", "{target}");
        assert_eq!(
            reply.json()["error"]["details"],
            json!({"field": field, "expected": "date", "got_kind": got}),
            "{target}"
        );
    }
    // 100 days is the longest range (2026-04-12 above is 101).
    w.items("ann", "?from=2026-01-01&to=2026-04-11").await;
}

#[tokio::test]
async fn episodes_are_ordered_by_date_then_series_then_place() {
    let w = World::new().await;
    let (zulu, zulu_season) = w.show("Zulu").await;
    let (alpha, alpha_one) = w.show("Alpha").await;
    let alpha_two = season(&w.env.store, &alpha, 2).await;
    let specials = season(&w.env.store, &alpha, 0).await;
    w.airs(&zulu_season, 1, "2026-12-05").await;
    w.airs(&alpha_two, 1, "2026-12-05").await;
    w.airs(&alpha_one, 11, "2026-12-05").await;
    w.airs(&alpha_one, 10, "2026-12-05").await;
    w.airs(&zulu_season, 2, "2026-12-04").await;
    w.airs(&specials, 3, "2026-12-05").await;
    w.add("ann", &zulu).await;
    w.add("ann", &alpha).await;
    let got: Vec<(String, i64, i64)> = w
        .items("ann", "?from=2026-12-01&to=2026-12-31")
        .await
        .iter()
        .map(|e| {
            (
                text(e, "series_title"),
                e["season_number"].as_i64().expect("season"),
                e["number"].as_i64().expect("number"),
            )
        })
        .collect();
    let want = [
        ("Zulu", 1, 2),
        ("Alpha", 0, 3),
        ("Alpha", 1, 10),
        ("Alpha", 1, 11),
        ("Alpha", 2, 1),
        ("Zulu", 1, 1),
    ]
    .map(|(t, s, n)| (t.to_string(), s, n));
    assert_eq!(got, want);
}

#[tokio::test]
async fn the_series_with_the_nearest_next_episode_is_first() {
    let w = World::new().await;
    let today = "2026-12-19";
    for (title, dates) in [
        ("Ended B", &["2020-01-01"][..]),
        ("Ended A", &[][..]),
        ("Later", &["2026-12-12", "2027-01-09"][..]),
        ("Today B", &["2026-12-19"][..]),
        ("Today A", &["2026-12-26", "2026-12-19"][..]),
    ] {
        let (series, season) = w.show(title).await;
        for (number, date) in (1..).zip(dates) {
            w.airs(&season, number, date).await;
        }
        w.add("ann", &series).await;
    }
    // A special does not count as the next episode.
    let (special, _) = w.show("Special").await;
    let specials = season(&w.env.store, &special, 0).await;
    w.airs(&specials, 1, "2026-12-24").await;
    w.add("ann", &special).await;
    assert_eq!(
        w.next("ann", "series", today).await,
        nexts([
            ("Today A", Some("2026-12-19")),
            ("Today B", Some("2026-12-19")),
            ("Later", Some("2027-01-09")),
            ("Ended A", None),
            ("Ended B", None),
            ("Special", None),
        ])
    );
}

/// Two episodes of one day: the first place in the series is next.
#[tokio::test]
async fn the_next_episode_of_a_double_bill_is_its_first() {
    let w = World::new().await;
    let (series, one) = w.show("Show").await;
    let two = season(&w.env.store, &series, 2).await;
    w.airs(&two, 1, "2026-12-20").await;
    w.airs(&one, 12, "2026-12-20").await;
    w.airs(&one, 11, "2026-12-20").await;
    w.add("ann", &series).await;
    let items = w.items("ann", "/series?from=2026-12-19").await;
    let next = &items[0]["next_episode"];
    assert_eq!(
        (&next["season_number"], &next["number"]),
        (&json!(1), &json!(11))
    );
}

#[tokio::test]
async fn suggestions_are_series_to_come_that_the_user_did_not_add() {
    let w = World::new().await;
    let (added, season_one) = w.show("Added").await;
    w.airs(&season_one, 1, "2026-12-20").await;
    let (_, season_one) = w.show("Past").await;
    w.airs(&season_one, 1, "2026-12-18").await;
    let (special, _) = w.show("Special").await;
    let specials = season(&w.env.store, &special, 0).await;
    w.airs(&specials, 1, "2026-12-24").await;
    let (_, season_one) = w.show("Later").await;
    w.airs(&season_one, 1, "2027-02-01").await;
    let (_, season_one) = w.show("Soon").await;
    w.airs(&season_one, 1, "2026-12-19").await;
    w.add("ann", &added).await;

    assert_eq!(
        w.next("ann", "suggestions", "2026-12-19").await,
        nexts([("Soon", Some("2026-12-19")), ("Later", Some("2027-02-01")),])
    );
    // What one user added is still a suggestion for another.
    assert_eq!(
        w.next("ben", "suggestions", "2026-12-20").await,
        nexts([("Added", Some("2026-12-20")), ("Later", Some("2027-02-01")),])
    );
    for n in 0..25 {
        let (_, season_one) = w.show(&format!("More {n:02}")).await;
        w.airs(&season_one, 1, "2027-01-01").await;
    }
    let items = w.next("ann", "suggestions", "2026-12-19").await;
    assert_eq!(items.len(), 20);
    assert_eq!(items[0].0, "Soon");
    assert_eq!(items[19].0, "More 18");
}

#[tokio::test]
async fn an_episode_says_if_it_can_be_watched_and_was_by_this_user() {
    let w = World::new().await;
    let (series, season) = w.show("Show").await;
    let filed = w.airs(&season, 1, "2026-12-01").await;
    let seen = w.airs(&season, 2, "2026-12-02").await;
    let started = w.airs(&season, 3, "2026-12-03").await;
    w.airs(&season, 4, "2026-12-04").await;
    episode_file(&w.env.store, &w.shows, &filed, "Show/s01e01.mkv").await;
    for (user, episode, watched) in [
        ("ann", &seen, "TRUE"),
        ("ann", &started, "FALSE"),
        ("ben", &started, "TRUE"),
    ] {
        w.exec(&format!(
            "INSERT INTO watch_progress \
             (user_id, owner_kind, owner_id, position_ms, duration_ms, watched, updated_at) \
             VALUES ('{user}', 'episode', '{}', 1, 2, {watched}, 1)",
            episode.id
        ))
        .await;
    }
    w.add("ann", &series).await;
    w.add("ben", &series).await;
    for (user, want) in [
        (
            "ann",
            [(true, false), (false, true), (false, false), (false, false)],
        ),
        (
            "ben",
            [(true, false), (false, false), (false, true), (false, false)],
        ),
    ] {
        let got: Vec<(bool, bool)> = w
            .items(user, "?from=2026-12-01&to=2026-12-31")
            .await
            .iter()
            .map(|e| {
                (
                    e["available"].as_bool().expect("available"),
                    e["watched"].as_bool().expect("watched"),
                )
            })
            .collect();
        assert_eq!(got, want, "{user}");
    }
}

#[tokio::test]
async fn an_item_has_the_urls_of_the_images_there_are() {
    let w = World::new().await;
    let (series, season) = w.show("Show").await;
    let plain = w.airs(&season, 1, "2026-12-01").await;
    let thumb = w.airs(&season, 2, "2026-12-02").await;
    let still = w.airs(&season, 3, "2026-12-03").await;
    w.add("ann", &series).await;
    let range = "?from=2026-12-01&to=2026-12-31";
    let bare = w.items("ann", range).await;
    assert_eq!(
        bare[0],
        json!({
            "id": plain.id, "series_id": series.id, "series_title": "Show",
            "season_number": 1, "number": 1, "title": "Episode 1",
            "air_date": "2026-12-01", "available": false, "watched": false,
        })
    );
    let item = &w.items("ann", "/series?from=2027-01-01").await[0];
    assert_eq!(
        item,
        &json!({
            "id": series.id, "title": "Show", "library_id": w.shows.id, "year": 2020,
            "next_episode": null,
        })
    );

    for (kind, id, image) in [
        (OWNER_SERIES, &series.id, IMAGE_POSTER),
        (OWNER_SERIES, &series.id, IMAGE_BACKDROP),
        (OWNER_EPISODE, &thumb.id, IMAGE_THUMB),
        (OWNER_EPISODE, &still.id, IMAGE_THUMB),
        (OWNER_EPISODE, &still.id, IMAGE_STILL),
    ] {
        insert_image(&w.env.db, kind, id, image, "x.jpg").await;
    }
    w.exec("UPDATE episodes SET overview = 'What happens', runtime_s = 1500")
        .await;
    w.exec("UPDATE series SET status = 'Returning Series'")
        .await;
    let poster = format!("/images/series/{}/poster", series.id);
    let items = w.items("ann", range).await;
    let stills: Vec<String> = items.iter().map(|e| text(e, "still_url")).collect();
    assert_eq!(
        stills,
        [
            String::new(),
            format!("/images/episodes/{}/thumb", thumb.id),
            format!("/images/episodes/{}/still", still.id),
        ]
    );
    assert_eq!(items[0]["poster_url"], json!(poster));
    assert_eq!(
        items[0]["backdrop_url"],
        json!(format!("/images/series/{}/backdrop", series.id))
    );
    assert_eq!(items[0]["overview"], json!("What happens"));
    assert_eq!(items[0]["runtime_s"], json!(1500));
    let item = &w.items("ann", "/series?from=2026-12-03").await[0];
    assert_eq!(item["poster_url"], json!(poster));
    assert_eq!(item["status"], json!("Returning Series"));
    assert_eq!(
        item["next_episode"]["still_url"],
        json!(format!("/images/episodes/{}/still", still.id))
    );
}

#[tokio::test]
async fn a_lost_library_hides_its_series_until_it_is_back() {
    let w = World::new().await;
    let (series, season) = w.show("Show").await;
    w.airs(&season, 1, "2026-12-20").await;
    let (_, other_season) = w.show("Other").await;
    w.airs(&other_season, 1, "2026-12-20").await;
    let films = library(&w.env.store).await;
    w.add("ann", &series).await;

    for visible in [&[][..], &[&films][..]] {
        w.grants.set("ann", visible);
        assert!(w.range("ann", "2026-12-01", "2026-12-31").await.is_empty());
        assert!(w.next("ann", "series", "2026-12-01").await.is_empty());
        assert!(w.next("ann", "suggestions", "2026-12-01").await.is_empty());
        // As a series that does not exist.
        for id in [series.id.as_str(), "missing"] {
            let reply = w.send(Method::PUT, "ann", id).await;
            assert_eq!(reply.status, 404, "{id}");
            assert_eq!(reply.error_code(), "not_found", "{id}");
        }
    }

    w.grants.set("ann", &[&films, &w.shows]);
    assert_eq!(w.range("ann", "2026-12-01", "2026-12-31").await.len(), 1);
    assert_eq!(w.next("ann", "series", "2026-12-01").await.len(), 1);
    assert_eq!(w.next("ann", "suggestions", "2026-12-01").await.len(), 1);

    // A series the user may not see can still be removed.
    w.grants.set("ann", &[]);
    assert_eq!(w.send(Method::DELETE, "ann", &series.id).await.status, 204);
    w.grants.set("ann", &[&w.shows]);
    assert!(w.next("ann", "series", "2026-12-01").await.is_empty());
}

#[tokio::test]
async fn each_user_has_their_own_calendar() {
    let w = World::new().await;
    let (series, season) = w.show("Show").await;
    w.airs(&season, 1, "2026-12-20").await;
    w.add("ann", &series).await;
    assert!(w.range("ben", "2026-12-01", "2026-12-31").await.is_empty());
    assert!(w.next("ben", "series", "2026-12-01").await.is_empty());
    assert_eq!(w.send(Method::DELETE, "ben", &series.id).await.status, 204);
    assert_eq!(w.range("ann", "2026-12-01", "2026-12-31").await.len(), 1);
}

#[tokio::test]
async fn only_a_real_change_is_announced() {
    let w = World::new().await;
    let (series, _) = w.show("Show").await;
    let mut heard = w.env.db.db().changes().subscribe();
    let want = vec![Change::calendar("ann", series.id.as_str())];
    for (method, id, change) in [
        (Method::DELETE, series.id.as_str(), false),
        (Method::DELETE, "missing", false),
        (Method::PUT, series.id.as_str(), true),
        (Method::PUT, series.id.as_str(), false),
        (Method::DELETE, series.id.as_str(), true),
        (Method::DELETE, series.id.as_str(), false),
    ] {
        let reply = w.send(method.clone(), "ann", id).await;
        assert_eq!(reply.status, 204, "{method} {id}");
        assert!(reply.body.is_empty(), "{method} {id}");
        let got = heard.try_recv().map(|batch| batch.to_vec()).ok();
        assert_eq!(got, change.then(|| want.clone()), "{method} {id}");
    }
}

#[tokio::test]
async fn a_calendar_row_goes_with_its_series_and_its_user() {
    let w = World::new().await;
    let (first, _) = w.show("First").await;
    let (second, _) = w.show("Second").await;
    for user in ["ann", "ben"] {
        w.add(user, &first).await;
        w.add(user, &second).await;
    }
    w.exec(&format!("DELETE FROM series WHERE id = '{}'", first.id))
        .await;
    assert_eq!(w.rows().await, 2);
    w.exec("DELETE FROM users WHERE id = 'ann'").await;
    assert_eq!(w.rows().await, 1);
}

/// Merged library rows of one title: whoever followed one of them follows the
/// kept one, once, since the first time they added it.
#[tokio::test]
async fn a_merge_moves_the_dropped_series_in_the_calendars() {
    let w = World::new().await;
    let store = &w.env.store;
    let (kept, _) = w.show("Show").await;
    let (second, _) = w.show("Show").await;
    let (third, _) = w.show("Show").await;
    w.exec("INSERT INTO users (id, username, display_name, created_at, updated_at) VALUES ('cat', 'cat', 'cat', 1, 1)")
        .await;
    for (user, series, at) in [
        ("ann", &kept, 30),
        ("ann", &second, 20),
        ("ann", &third, 10),
        ("ben", &kept, 5),
        ("ben", &third, 40),
        ("cat", &second, 7),
    ] {
        w.exec(&format!(
            "INSERT INTO calendar_series (user_id, series_id, added_at) VALUES ('{user}', '{}', {at})",
            series.id
        ))
        .await;
    }
    let mut title = TitleMetadata {
        kind: TITLE_SERIES.to_string(),
        provider: "tmdb".to_string(),
        provider_id: "1".to_string(),
        title: "Show".to_string(),
        ..TitleMetadata::default()
    };
    store
        .upsert_title_metadata(&mut title)
        .await
        .expect("title");
    for series in [&kept, &second, &third] {
        store
            .link_metadata(OWNER_SERIES, &series.id, &title.id, &[])
            .await
            .expect("link");
    }
    let rows: Vec<(String, String, i64)> = w
        .env
        .db
        .db()
        .fetch_all("SELECT user_id, series_id, added_at FROM calendar_series ORDER BY user_id")
        .await
        .expect("rows")
        .iter()
        .map(|r| {
            (
                r.get("user_id").expect("user"),
                r.get("series_id").expect("series"),
                r.get("added_at").expect("added"),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [("ann", 10), ("ben", 5), ("cat", 7)].map(|(user, at)| (
            user.to_string(),
            kept.id.clone(),
            at
        ))
    );
}
