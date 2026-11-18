//! The user-defaults tests, ported from
//! `internal/playback/start/user_defaults_test.go`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::tests::{handler, FakeEngine, FakeItems, Harness, TEST_TOKEN, VALID_BODY};
use super::*;
use crate::catalog;
use crate::playback::selection::{Defaults, DefaultsHolder};

/// Serves stored documents by key for the one test user.
struct FakePrefs(Mutex<BTreeMap<String, String>>);

#[async_trait]
impl UserPreferences for FakePrefs {
    async fn get(&self, _user_id: &str, key: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self
            .0
            .lock()
            .expect("prefs")
            .get(key)
            .map(|value| value.as_bytes().to_vec()))
    }
}

fn prefs(pairs: &[(&str, &str)]) -> Arc<FakePrefs> {
    let mut map = BTreeMap::new();
    for (key, value) in pairs {
        map.insert((*key).to_string(), (*value).to_string());
    }
    Arc::new(FakePrefs(Mutex::new(map)))
}

/// A store that cannot be read.
struct FailingPrefs;

#[async_trait]
impl UserPreferences for FailingPrefs {
    async fn get(&self, _user_id: &str, _key: &str) -> Result<Option<Vec<u8>>, String> {
        Err("database is down".to_string())
    }
}

/// A matroska file with English audio (track 1, not default), Japanese audio
/// (track 2, the default), and English and Japanese ASS subtitles (tracks 1 and
/// 2).
fn two_language_media_info() -> String {
    serde_json::json!({
        "id": "f1",
        "container": "matroska",
        "tracks": [
            {"index": 0, "number": 1, "type": "video", "codec": "avc1.640028", "codec_name": "h264",
             "video": {"width": 1920, "height": 1080}},
            {"index": 1, "number": 1, "type": "audio", "codec": "mp4a.40.2", "codec_name": "aac",
             "language": "eng", "audio": {"channels": 2}},
            {"index": 2, "number": 2, "type": "audio", "codec": "mp4a.40.2", "codec_name": "aac",
             "language": "jpn", "default": true, "audio": {"channels": 2}},
            {"index": 3, "number": 1, "type": "subtitle", "codec_name": "ass",
             "subtitle_format": "ass", "language": "eng"},
            {"index": 4, "number": 2, "type": "subtitle", "codec_name": "ass",
             "subtitle_format": "ass", "language": "jpn"}
        ]
    })
    .to_string()
}

fn two_language_file() -> catalog::VideoFile {
    let mut file = crate::playback::start::tests::probed_file("f1", "", "a.mkv");
    file.media_info = two_language_media_info();
    file
}

/// What a playback start answer says about the track choice.
#[derive(Debug, Default, serde::Deserialize)]
struct ChosenTracks {
    #[serde(default)]
    tracks: ChosenSelection,
    #[serde(default)]
    subtitle: Option<ChosenSubtitle>,
}

#[derive(Debug, Default, serde::Deserialize)]
struct ChosenSelection {
    #[serde(default)]
    audio: i64,
    #[serde(default)]
    subtitle: i64,
}

#[derive(Debug, Default, serde::Deserialize)]
struct ChosenSubtitle {
    #[serde(default)]
    #[allow(dead_code)]
    language: String,
}

const NO_PREFS: &str = "{}";
const PLAYBACK_KEY: &str = "playback";

fn eng_defaults() -> Defaults {
    Defaults {
        audio_language: "eng".to_string(),
        ..Defaults::default()
    }
}

fn start_handler(
    items: FakeItems,
    user_prefs: Arc<dyn UserPreferences>,
    defaults: Defaults,
) -> Arc<Handler> {
    Arc::new(
        handler(items, FakeEngine::default())
            .with_user_preferences(user_prefs)
            .with_defaults(Arc::new(DefaultsHolder::new(defaults))),
    )
}

/// Plays the two-language file. `signed_in` false is a request with no identity.
async fn start_with_prefs(
    user_prefs: Arc<dyn UserPreferences>,
    defaults: Defaults,
    signed_in: bool,
    request: &str,
) -> ChosenTracks {
    let items = FakeItems {
        files: BTreeMap::from([("m1".to_string(), vec![two_language_file()])]),
        ..FakeItems::default()
    };
    let handler = start_handler(items, user_prefs, defaults);
    let harness = if signed_in {
        Harness::new(handler)
    } else {
        Harness::anonymous(handler)
    };
    play_with(&harness, request).await
}

async fn play_with(harness: &Harness, request: &str) -> ChosenTracks {
    let body = format!(
        r#"{{"profile": {{"protocols": ["hls"], "packagers": ["fmp4"], "video_codecs": ["h264"], "audio_codecs": ["aac"]}}, "preferences": {request}}}"#
    );
    let (status, _, raw) = harness.post("m1", &body).await;
    assert_eq!(
        status,
        200,
        "status = {status}, body = {}",
        String::from_utf8_lossy(&raw)
    );
    serde_json::from_slice(&raw)
        .unwrap_or_else(|e| panic!("decode {}: {e}", String::from_utf8_lossy(&raw)))
}

#[tokio::test]
async fn user_document_beats_server_default() {
    let prefs = prefs(&[(PLAYBACK_KEY, r#"{"version":1,"audio":{"language":"jpn"}}"#)]);
    let got = start_with_prefs(prefs, eng_defaults(), true, NO_PREFS).await;
    assert_eq!(got.tracks.audio, 2, "the Japanese track the user chose");
}

#[tokio::test]
async fn request_beats_user_document() {
    let prefs = prefs(&[(PLAYBACK_KEY, r#"{"version":1,"audio":{"language":"jpn"}}"#)]);
    let got = start_with_prefs(
        prefs,
        eng_defaults(),
        true,
        r#"{"audio_languages": ["eng"]}"#,
    )
    .await;
    assert_eq!(got.tracks.audio, 1, "the request's English wins");
}

#[tokio::test]
async fn malformed_user_document_is_ignored() {
    for (name, doc) in [
        ("not json", r#"{"version":1,"#),
        ("audio is a string", r#"{"version":1,"audio":"jpn"}"#),
        ("no version", r#"{"audio":{"language":"jpn"}}"#),
        (
            "unknown subtitle mode",
            r#"{"version":1,"subtitles":{"mode":"sometimes"}}"#,
        ),
        (
            "version is a string",
            r#"{"version":"1","audio":{"language":"jpn"}}"#,
        ),
    ] {
        let prefs = prefs(&[(PLAYBACK_KEY, doc)]);
        let got = start_with_prefs(prefs, eng_defaults(), true, NO_PREFS).await;
        assert_eq!(got.tracks.audio, 1, "{name}: the server default");
    }
}

#[tokio::test]
async fn malformed_user_document_falls_back_to_legacy_key() {
    let prefs = prefs(&[
        (PLAYBACK_KEY, r#"{"version":1,"audio":"jpn"}"#),
        ("audio-language", r#"{"version":1,"language":"jpn"}"#),
    ]);
    let got = start_with_prefs(prefs, eng_defaults(), true, NO_PREFS).await;
    assert_eq!(got.tracks.audio, 2, "the legacy audio-language key applies");
}

#[tokio::test]
async fn unreadable_user_store_is_ignored() {
    let got = start_with_prefs(Arc::new(FailingPrefs), eng_defaults(), true, NO_PREFS).await;
    assert_eq!(
        got.tracks.audio, 1,
        "the server default when the store fails"
    );
}

#[tokio::test]
async fn no_identity_uses_server_defaults() {
    let prefs = prefs(&[(PLAYBACK_KEY, r#"{"version":1,"audio":{"language":"jpn"}}"#)]);
    let got = start_with_prefs(prefs, eng_defaults(), false, NO_PREFS).await;
    assert_eq!(got.tracks.audio, 1, "no signed-in user, so no document");
}

#[tokio::test]
async fn original_means_the_default_audio_track() {
    // The server default is English, but the user asked for the file's own
    // language, which is the default track: Japanese.
    let prefs = prefs(&[(
        PLAYBACK_KEY,
        r#"{"version":1,"audio":{"language":"original"}}"#,
    )]);
    let got = start_with_prefs(prefs, eng_defaults(), true, NO_PREFS).await;
    assert_eq!(
        got.tracks.audio, 2,
        "original resolves to the default track"
    );
}

#[tokio::test]
async fn foreign_only_shows_subtitle_when_audio_is_foreign() {
    // Japanese audio, English subtitles: the audio is not English, so the
    // English subtitle shows.
    let prefs = prefs(&[(
        PLAYBACK_KEY,
        r#"{"version":1,"audio":{"language":"jpn"},"subtitles":{"mode":"foreign_only","language":"eng"}}"#,
    )]);
    let got = start_with_prefs(prefs, eng_defaults(), true, NO_PREFS).await;
    assert_eq!(got.tracks.audio, 2);
    assert_eq!(got.tracks.subtitle, 1);
    assert!(got.subtitle.is_some());
}

#[tokio::test]
async fn foreign_only_stays_off_when_audio_is_the_subtitle_language() {
    let prefs = prefs(&[(
        PLAYBACK_KEY,
        r#"{"version":1,"subtitles":{"mode":"foreign_only","language":"eng"}}"#,
    )]);
    let got = start_with_prefs(prefs, eng_defaults(), true, NO_PREFS).await;
    assert_eq!(got.tracks.audio, 1);
    assert_eq!(got.tracks.subtitle, 0);
    assert!(got.subtitle.is_none());
}

#[tokio::test]
async fn user_subtitle_mode_overrides_server_default() {
    let defaults = Defaults {
        subtitle_mode: "always".to_string(),
        subtitle_language: "eng".to_string(),
        ..Defaults::default()
    };
    let prefs = prefs(&[(PLAYBACK_KEY, r#"{"version":1,"subtitles":{"mode":"off"}}"#)]);
    let got = start_with_prefs(prefs, defaults, true, NO_PREFS).await;
    assert_eq!(
        got.tracks.subtitle, 0,
        "the user's off beats the server's always"
    );
}

#[tokio::test]
async fn legacy_subtitle_language_key_applies() {
    // The playback document sets the mode and no language; the legacy
    // subtitle-language key supplies the language.
    let prefs = prefs(&[
        (
            PLAYBACK_KEY,
            r#"{"version":1,"subtitles":{"mode":"always"}}"#,
        ),
        ("subtitle-language", r#"{"version":1,"language":"jpn"}"#),
    ]);
    let got = start_with_prefs(prefs, eng_defaults(), true, NO_PREFS).await;
    assert_eq!(
        got.tracks.subtitle, 2,
        "the Japanese track from the legacy key"
    );
}

#[tokio::test]
async fn request_subtitle_mode_beats_user_mode() {
    let prefs = prefs(&[(PLAYBACK_KEY, r#"{"version":1,"subtitles":{"mode":"off"}}"#)]);
    let defaults = Defaults {
        subtitle_language: "eng".to_string(),
        ..Defaults::default()
    };
    let got = start_with_prefs(
        prefs,
        defaults,
        true,
        r#"{"subtitle_mode": "on", "subtitle_languages": ["eng"]}"#,
    )
    .await;
    assert_eq!(
        got.tracks.subtitle, 1,
        "the request's on beats the user's off"
    );
}

#[tokio::test]
async fn series_language_defaults_and_request_precedence() {
    let items = FakeItems {
        episodes: BTreeMap::from([("m1".to_string(), vec![two_language_file()])]),
        series: BTreeMap::from([("m1".to_string(), "s1".to_string())]),
        ..FakeItems::default()
    };
    let prefs = prefs(&[
        (
            PLAYBACK_KEY,
            r#"{"version":1,"audio":{"language":"en"},"subtitles":{"mode":"off"}}"#,
        ),
        (
            "series-playback-s1",
            r#"{"version":1,"audioLanguage":"ja","subtitleLanguage":"en"}"#,
        ),
    ]);
    let handler = start_handler(items, prefs.clone(), eng_defaults());
    let harness = Harness::new(handler);

    let got = play_with(&harness, NO_PREFS).await;
    assert_eq!(
        (got.tracks.audio, got.tracks.subtitle),
        (2, 1),
        "series defaults"
    );
    let got = play_with(
        &harness,
        r#"{"audio_languages":["en"],"subtitle_mode":"off"}"#,
    )
    .await;
    assert_eq!(
        (got.tracks.audio, got.tracks.subtitle),
        (1, 0),
        "explicit choices"
    );
    prefs.0.lock().expect("prefs").remove("series-playback-s1");
    let got = play_with(&harness, NO_PREFS).await;
    assert_eq!(
        (got.tracks.audio, got.tracks.subtitle),
        (1, 0),
        "account defaults"
    );
    let _ = TEST_TOKEN;
    let _ = VALID_BODY;
}

// --- one statement for the three stored documents (profile P7) ----------

/// The three preference reads of a start are one statement, and the bytes it
/// answers are the bytes the three separate reads answered, for every subset of
/// the keys being present.
#[tokio::test]
async fn the_three_preference_reads_are_one_statement() {
    use crate::accounts::preferences::{self, keys};
    use crate::platform::db::dbtest;

    let db = dbtest::open_test_db().await;
    let store = Arc::new(preferences::Store::new(db.db().clone(), None));
    let prefs = StoredPreferences::new(Arc::clone(&store));
    let keys_read = [
        keys::PLAYBACK,
        keys::AUDIO_LANGUAGE,
        keys::SUBTITLE_LANGUAGE,
    ];
    let documents = [
        (
            keys::PLAYBACK,
            r#"{"version":1,"audio":{"language":"jpn"}}"#,
        ),
        (keys::AUDIO_LANGUAGE, r#"{"version":1,"language":"eng"}"#),
        (keys::SUBTITLE_LANGUAGE, r#"{"version":1,"language":"fra"}"#),
    ];

    for mask in 0..8u8 {
        // A fresh user per case, so nothing leaks between them.
        let user = format!("u{mask}");
        for (bit, (key, document)) in documents.iter().enumerate() {
            if mask & (1 << bit) != 0 {
                store.put(&user, key, document).await.expect("store");
            }
        }
        let before = db.db().acquires();
        let many = UserPreferences::get_many(&prefs, &user, &keys_read)
            .await
            .expect("batch");
        assert_eq!(
            db.db().acquires() - before,
            1,
            "mask {mask}: the three keys are one statement"
        );
        for key in keys_read {
            let one = UserPreferences::get(&prefs, &user, key).await.expect("one");
            assert_eq!(
                many.get(key).cloned(),
                one,
                "mask {mask}: key {key:?} reads the same both ways"
            );
        }
    }
}

/// The start's choices are unchanged by the merged read: each key present, each
/// key absent, and the whole set.
#[tokio::test]
async fn merged_read_keeps_the_same_choices() {
    use crate::accounts::preferences::{self, keys};
    use crate::platform::db::dbtest;

    let db = dbtest::open_test_db().await;
    let store = Arc::new(preferences::Store::new(db.db().clone(), None));
    let info: crate::vodengine::MediaInfo =
        serde_json::from_str(&two_language_media_info()).expect("media info");

    type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str, &'a str);
    let cases: [Case; 4] = [
        ("nothing stored", &[], "eng", ""),
        (
            "only the playback document",
            &[(
                keys::PLAYBACK,
                r#"{"version":1,"audio":{"language":"jpn"}}"#,
            )],
            "jpn",
            "",
        ),
        (
            "only the legacy audio key",
            &[(keys::AUDIO_LANGUAGE, r#"{"version":1,"language":"jpn"}"#)],
            "jpn",
            "",
        ),
        (
            "all three",
            &[
                (
                    keys::PLAYBACK,
                    r#"{"version":1,"audio":{"language":"jpn"}}"#,
                ),
                (keys::AUDIO_LANGUAGE, r#"{"version":1,"language":"eng"}"#),
                (keys::SUBTITLE_LANGUAGE, r#"{"version":1,"language":"jpn"}"#),
            ],
            "jpn",
            "jpn",
        ),
    ];
    for (name, documents, want_audio, want_subtitle) in cases {
        let user = format!("u-{}", want_audio);
        for (key, document) in documents {
            store.put(&user, key, document).await.expect("store");
        }
        let handler = start_handler(
            FakeItems::default(),
            Arc::new(StoredPreferences::new(Arc::clone(&store))),
            eng_defaults(),
        );
        let choices = handler.user_choices(&mut super::Held::None, &user).await;
        let got = choices.overlay(eng_defaults(), &info);
        assert_eq!(got.audio_language, want_audio, "{name}: audio");
        assert_eq!(got.subtitle_language, want_subtitle, "{name}: subtitles");
    }
}
