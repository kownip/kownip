//! One accepted and several refused documents for every preference key, the
//! per-user total, and the announcement of a change to the user's own devices.

use serde_json::json;

use super::*;
use crate::platform::api::Failure;
use crate::platform::db::dbtest;

fn user(id: &str) -> crate::platform::identity::User {
    crate::platform::identity::User {
        id: id.to_string(),
        ..crate::platform::identity::User::default()
    }
}

/// PUTs `value` under `key` for `user` and answers the status and error code.
async fn put(
    handler: &Handler,
    user: &crate::platform::identity::User,
    key: &str,
    value: &serde_json::Value,
) -> (u16, String) {
    let body = json!({ "value": value }).to_string().into_bytes();
    let response = match handler.put(user, key, body).await {
        Ok(response) => response,
        Err(failure) => {
            crate::platform::api::finish(Err::<axum::response::Response, Failure>(failure))
        }
    };
    let status = response.status().as_u16();
    let bytes = http_body_util::BodyExt::collect(response.into_body())
        .await
        .expect("body")
        .to_bytes();
    let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
    let code = parsed["error"]["code"].as_str().unwrap_or("").to_string();
    (status, code)
}

struct Case {
    key: &'static str,
    good: Vec<serde_json::Value>,
    bad: Vec<serde_json::Value>,
}

fn cases() -> Vec<Case> {
    let long_query = "q".repeat(201);
    let many_queries: Vec<String> = (0..21).map(|n| format!("search {n}")).collect();
    let many_pins: Vec<String> = (0..101).map(|n| format!("lib{n}")).collect();
    vec![
        Case {
            key: "appearance",
            good: vec![
                json!({"version": 1}),
                json!({"version": 1, "scheme": "ocean", "cardSize": "x-large", "keyboardHelpButton": false, "keyboardTipsDisabled": true}),
            ],
            bad: vec![
                json!({"version": 1, "scheme": "amber"}),
                json!({"version": 1, "scheme": 3}),
                json!({"version": 1, "cardSize": "huge"}),
                json!({"version": 1, "keyboardHelpButton": "yes"}),
                json!({"version": 1, "keyboardTipsDisabled": 1}),
                json!({"version": 1, "reduceTransparency": "on"}),
                json!({"version": 2, "scheme": "moss"}),
            ],
        },
        Case {
            key: "subtitle-style",
            good: vec![
                json!({"version": 1}),
                json!({"version": 1, "preset": "default", "account": {
                    "size": 5, "font": "dyslexia", "color": "#FFFFFF", "edge": "outline-shadow", "edgeColor": "#000000",
                    "edgeSize": 1.5, "edgeAngle": 90, "position": 12.5, "overrideEmbedded": true,
                    "background": {"color": "#101010", "opacity": 0.5, "padding": 0.25}}}),
            ],
            bad: vec![
                json!({"version": 1, "preset": ""}),
                json!({"version": 1, "preset": "x".repeat(65)}),
                json!({"version": 1, "preset": 4}),
                // One device's layer stays on that device.
                json!({"version": 1, "preset": "default", "account": {}, "device": {"size": 5}}),
                json!({"version": 1, "account": []}),
                json!({"version": 1, "account": {"size": 1.9}}),
                json!({"version": 1, "account": {"size": 12.1}}),
                json!({"version": 1, "account": {"size": "big"}}),
                json!({"version": 1, "account": {"font": "comic"}}),
                json!({"version": 1, "account": {"color": "white"}}),
                json!({"version": 1, "account": {"color": "#fff"}}),
                json!({"version": 1, "account": {"edge": "glow"}}),
                json!({"version": 1, "account": {"edgeColor": "#12345g"}}),
                json!({"version": 1, "account": {"edgeSize": 0.4}}),
                json!({"version": 1, "account": {"edgeAngle": 361}}),
                json!({"version": 1, "account": {"position": -1}}),
                json!({"version": 1, "account": {"overrideEmbedded": "true"}}),
                json!({"version": 1, "account": {"background": {"opacity": 1.1}}}),
                json!({"version": 1, "account": {"background": {"padding": -0.1}}}),
                json!({"version": 1, "account": {"background": {"blur": 3}}}),
                json!({"version": 1, "account": {"shadow": 3}}),
            ],
        },
        Case {
            key: "playback",
            good: vec![
                json!({"version": 1}),
                json!({"version": 1, "audio": {"language": "ja"}, "subtitles": {"mode": "foreign_only", "language": "en"}, "autoplay_next_episode": true}),
                json!({"version": 1, "audio": {"language": "original"}, "subtitles": {"mode": "off", "language": "none"}}),
                json!({"version": 1, "subtitles": {"mode": "always", "language": "pt-BR"}}),
            ],
            bad: vec![
                json!({"version": 1, "audio": {"language": ""}}),
                json!({"version": 1, "audio": {"language": "english"}}),
                json!({"version": 1, "audio": {"language": "x".repeat(33)}}),
                json!({"version": 1, "audio": {"language": 5}}),
                json!({"version": 1, "audio": {"volume": 0.5}}),
                json!({"version": 1, "audio": "ja"}),
                json!({"version": 1, "subtitles": {"mode": "forced"}}),
                json!({"version": 1, "subtitles": {"language": "e n"}}),
                json!({"version": 1, "autoplay_next_episode": "true"}),
                json!({"version": 1, "some_client_field": [1, 2]}),
            ],
        },
        Case {
            key: "audio-language",
            good: vec![
                json!({"version": 1, "language": "fr"}),
                json!({"version": 1, "language": "original"}),
                json!({"version": 1}),
            ],
            bad: vec![
                json!({"version": 1, "language": ""}),
                json!({"version": 1, "language": "French"}),
                json!({"version": 1, "lang": "fr"}),
            ],
        },
        Case {
            key: "subtitle-language",
            good: vec![
                json!({"version": 1, "language": "en"}),
                json!({"version": 1, "language": "none"}),
            ],
            bad: vec![
                json!({"version": 1, "language": 7}),
                json!({"version": 1, "language": "e"}),
                json!({"version": 1, "language": "en", "mode": "off"}),
            ],
        },
        Case {
            key: "item-subtitle-episode_1-a",
            good: vec![
                json!({"version": 1}),
                json!({"version": 1, "pick": {"off": true}}),
                json!({"version": 1, "pick": {"track": 3}, "fileId": "file-1", "audioLanguage": "ja"}),
                json!({"version": 1, "pick": {"burn": 2}, "fileId": "file_2"}),
            ],
            bad: vec![
                json!({"version": 1, "pick": {}}),
                json!({"version": 1, "pick": {"off": false}}),
                json!({"version": 1, "pick": {"track": 0}}),
                json!({"version": 1, "pick": {"track": 1.5}}),
                json!({"version": 1, "pick": {"track": 1, "burn": 2}}),
                json!({"version": 1, "pick": {"mute": true}}),
                json!({"version": 1, "pick": 3}),
                json!({"version": 1, "fileId": ""}),
                json!({"version": 1, "fileId": "a b"}),
                json!({"version": 1, "audioLanguage": "japanese"}),
                json!({"version": 1, "note": "x"}),
            ],
        },
        Case {
            key: "series-playback-s1",
            good: vec![
                json!({"version": 1}),
                json!({"version": 1, "audioLanguage": "ja", "subtitleLanguage": "en"}),
            ],
            bad: vec![
                json!({"version": 1, "audioLanguage": ""}),
                json!({"version": 1, "subtitleLanguage": "English"}),
                json!({"version": 1, "audioLanguage": 3}),
                json!({"version": 1, "language": "ja"}),
            ],
        },
        Case {
            key: "browse",
            good: vec![
                json!({"version": 1}),
                json!({"version": 1, "pinnedLibraries": [], "searchView": "cards"}),
                json!({"version": 1, "pinnedLibraries": ["lib_1", "5f2c-9"], "searchView": "list"}),
            ],
            bad: vec![
                json!({"version": 1, "searchView": "grid"}),
                json!({"version": 1, "searchView": ["list"]}),
                json!({"version": 1, "pinnedLibraries": "lib_1"}),
                json!({"version": 1, "pinnedLibraries": [7]}),
                json!({"version": 1, "pinnedLibraries": [""]}),
                json!({"version": 1, "pinnedLibraries": ["a b"]}),
                json!({"version": 1, "pinnedLibraries": ["x".repeat(129)]}),
                json!({"version": 1, "pinnedLibraries": many_pins}),
                json!({"version": 1, "pane": 300}),
            ],
        },
        Case {
            key: "swipe-actions",
            good: vec![
                json!({"version": 1}),
                json!({"version": 1, "leftShort": "watched", "leftLong": "search", "rightShort": "play", "rightLong": "restart"}),
                json!({"version": 1, "leftShort": "none"}),
            ],
            bad: vec![
                json!({"version": 1, "leftShort": "delete"}),
                json!({"version": 1, "rightLong": 1}),
                json!({"version": 1, "left-short": "play"}),
                json!({"version": 1, "middle": "play"}),
            ],
        },
        Case {
            key: "recent-searches",
            good: vec![
                json!({"version": 1}),
                json!({"version": 1, "items": []}),
                json!({"version": 1, "items": ["dune", "the \"matrix\"", "日本語"]}),
                json!({"version": 1, "items": [ "q".repeat(200)]}),
            ],
            bad: vec![
                json!({"version": 1, "items": "dune"}),
                json!({"version": 1, "items": [1]}),
                json!({"version": 1, "items": [""]}),
                json!({"version": 1, "items": ["   "]}),
                json!({"version": 1, "items": [long_query]}),
                json!({"version": 1, "items": many_queries}),
                json!({"version": 1, "queries": ["dune"]}),
            ],
        },
        Case {
            key: "admin-portal",
            good: vec![
                json!({"version": 1}),
                json!({"version": 1, "refreshSeconds": 0, "showAdvancedSettings": true}),
                json!({"version": 1, "refreshSeconds": 60}),
            ],
            bad: vec![
                json!({"version": 1, "refreshSeconds": 7}),
                json!({"version": 1, "refreshSeconds": "5"}),
                json!({"version": 1, "refreshSeconds": 5.5}),
                json!({"version": 1, "showAdvancedSettings": "1"}),
                json!({"version": 1, "tableWidths": {}}),
            ],
        },
    ]
}

#[tokio::test]
async fn every_key_accepts_its_shape_and_refuses_the_rest() {
    let db = dbtest::open_test_db().await;
    let handler = Handler::new(Store::new(db.db().clone(), None));
    let u1 = user("u1");
    for case in cases() {
        for value in &case.good {
            assert_eq!(
                put(&handler, &u1, case.key, value).await,
                (200, String::new()),
                "{} should accept {value}",
                case.key
            );
        }
        for value in &case.bad {
            let before = handler
                .store()
                .get("u1", case.key)
                .await
                .map(|e| e.value)
                .ok();
            assert_eq!(
                put(&handler, &u1, case.key, value).await,
                (400, "invalid_preference".to_string()),
                "{} should refuse {value}",
                case.key
            );
            // A refused document leaves what was stored as it was.
            assert_eq!(
                handler
                    .store()
                    .get("u1", case.key)
                    .await
                    .map(|e| e.value)
                    .ok(),
                before,
                "{} kept",
                case.key
            );
        }
    }
}

#[tokio::test]
async fn a_refused_document_names_the_field() {
    let db = dbtest::open_test_db().await;
    let handler = Handler::new(Store::new(db.db().clone(), None));
    let failure = handler
        .put(
            &user("u1"),
            "appearance",
            json!({"value": {"version": 1, "scheme": "amber"}})
                .to_string()
                .into_bytes(),
        )
        .await
        .expect_err("refused");
    let response = crate::platform::api::finish(Err::<axum::response::Response, Failure>(failure));
    let bytes = http_body_util::BodyExt::collect(response.into_body())
        .await
        .expect("body")
        .to_bytes();
    let parsed: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
    assert_eq!(parsed["error"]["details"]["field"], "scheme");
    assert_eq!(
        parsed["error"]["details"]["allowed"],
        json!(["moss", "ocean", "canyon", "nebula", "blossom"])
    );
}

#[tokio::test]
async fn unknown_keys_stay_refused() {
    let db = dbtest::open_test_db().await;
    let handler = Handler::new(Store::new(db.db().clone(), None));
    let u1 = user("u1");
    for key in [
        "look",
        "rail",
        "home-copy",
        "item-subtitle-",
        "item-subtitle-a b",
        "series-playback-",
        "browse-2",
        "Appearance",
    ] {
        assert_eq!(
            put(&handler, &u1, key, &json!({"version": 1})).await,
            (404, "unknown_preference".to_string()),
            "{key}"
        );
    }
}

#[tokio::test]
async fn the_documents_of_one_user_are_bounded_together() {
    let db = dbtest::open_test_db().await;
    let store = Store::new(db.db().clone(), None);
    let filler = "x".repeat(MAX_USER_BYTES / 2);
    store.put("u1", "a", &filler).await.expect("first half");
    store.put("u1", "b", &filler).await.expect("second half");
    // Another user has their own room.
    store.put("u2", "a", &filler).await.expect("another user");
    assert!(matches!(
        store.put("u1", "c", "{}").await,
        Err(Error::TooMuch)
    ));
    assert!(matches!(store.get("u1", "c").await, Err(Error::NotFound)));
    // Replacing a document counts its old size out.
    store.put("u1", "a", "{}").await.expect("shrink");
    store.put("u1", "c", "{}").await.expect("room again");
    // A replacement that does not fit changes nothing.
    assert!(matches!(
        store
            .put("u1", "a", &"y".repeat(MAX_USER_BYTES / 2 + 1))
            .await,
        Err(Error::TooMuch)
    ));
    assert_eq!(store.get("u1", "a").await.expect("kept").value, "{}");
}

#[tokio::test]
async fn the_total_is_refused_as_an_invalid_preference() {
    let db = dbtest::open_test_db().await;
    let store = Store::new(db.db().clone(), None);
    store
        .put("u1", "filler", &"x".repeat(MAX_USER_BYTES))
        .await
        .expect("fill");
    let handler = Handler::new(store);
    assert_eq!(
        put(
            &handler,
            &user("u1"),
            "swipe-actions",
            &json!({"version": 1, "leftShort": "play"})
        )
        .await,
        (400, "invalid_preference".to_string())
    );
}

#[tokio::test]
async fn a_save_and_a_clear_tell_only_that_users_devices() {
    use crate::platform::changes::{Audience, Kind};
    let db = dbtest::open_test_db().await;
    let handler = Handler::new(Store::new(db.db().clone(), None));
    let mut rx = db.db().changes().subscribe();
    let u1 = user("u1");
    assert_eq!(
        put(
            &handler,
            &u1,
            "appearance",
            &json!({"version": 1, "scheme": "moss"})
        )
        .await
        .0,
        200
    );
    let batch = rx.try_recv().expect("a save is announced");
    assert_eq!(batch.len(), 1);
    assert_eq!(
        (batch[0].kind, batch[0].id.as_str()),
        (Kind::Preference, "appearance")
    );
    assert_eq!(batch[0].audience, Audience::User("u1".to_string()));
    // A refused document announces nothing.
    assert_eq!(
        put(
            &handler,
            &u1,
            "appearance",
            &json!({"version": 1, "scheme": "x"})
        )
        .await
        .0,
        400
    );
    assert!(rx.try_recv().is_err());
    handler.delete(&u1, "appearance").await.expect("clear");
    let batch = rx.try_recv().expect("a clear is announced");
    assert_eq!(batch[0].audience, Audience::User("u1".to_string()));
    // Clearing nothing announces nothing.
    handler
        .delete(&u1, "appearance")
        .await
        .expect("clear again");
    assert!(rx.try_recv().is_err());
}
