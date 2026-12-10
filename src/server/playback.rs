//! The server-level adapters between the playback packages: the playback
//! session registry as the start endpoint's sessions. Port of the non-HTTP half
//! of `internal/server/sessions.go`.

use std::sync::Arc;

use async_trait::async_trait;

use crate::playback::sessions::{self, Audio, Output, Registry, Video};
use crate::playback::start;
use moss_platform::timestamp::Timestamp;

/// Opens a playback session for each answer of the start endpoint.
pub struct StartSessions {
    registry: Arc<Registry>,
}

impl StartSessions {
    /// Wraps the registry.
    pub fn new(registry: Arc<Registry>) -> StartSessions {
        StartSessions { registry }
    }
}

#[async_trait]
impl start::Sessions for StartSessions {
    async fn open(&self, opened: start::OpenedSession, now: Timestamp) -> Result<String, String> {
        let mut session = sessions::Session::default();
        // The registry keeps the id; the streams view looks the name up when
        // listing.
        session.user = sessions::User {
            id: opened.user_id.clone(),
            name: String::new(),
        };
        session.item = sessions::Item {
            id: opened.item_id.clone(),
            kind: opened.kind.clone(),
            title: opened.item.title.clone(),
            series_title: opened.item.series_title.clone(),
            season: opened.item.season,
            episode: opened.item.episode,
            year: opened.item.year,
        };
        session.file_id = opened.file_id;
        session.mode = opened.mode;
        session.transcode_reason = opened.transcode_reason;
        session.expires_at = opened.expires_at;
        session.protocol = opened.protocol;
        session.packager = opened.packager;
        session.duration_ms = opened.duration_ms;
        session.client_name = opened.client_name;
        session.video = opened.video.as_ref().map(session_video);
        session.audio = opened.audio.as_ref().map(session_audio);
        session.output = opened.output.as_ref().map(session_output);
        Ok(self.registry.start(session, now))
    }
}

fn session_video(facts: &start::VideoFacts) -> Video {
    Video {
        codec: facts.codec.clone(),
        width: facts.width,
        height: facts.height,
    }
}

fn session_audio(facts: &start::AudioFacts) -> Audio {
    Audio {
        codec: facts.codec.clone(),
        channels: facts.channels,
        language: facts.language.clone(),
    }
}

fn session_output(facts: &start::OutputFacts) -> Output {
    Output {
        video_codec: facts.video_codec.clone(),
        max_height: facts.max_height,
        bitrate_bps: facts.bitrate_bps,
    }
}

// --- the streams section's source --------------------------------------

/// Looks a user's display name up. `None` when the account no longer exists,
/// in which case the streams section shows the id.
pub type NameLookup = std::sync::Arc<
    dyn Fn(String) -> crate::admin::streams::BoxFuture<'static, Option<String>> + Send + Sync,
>;

/// Lists the registry's sessions for the streams section. A user that no
/// longer exists shows its id as the name.
pub struct SessionViews {
    registry: Arc<Registry>,
    names: NameLookup,
}

impl SessionViews {
    /// Wraps the registry and the name lookup.
    pub fn new(registry: Arc<Registry>, names: NameLookup) -> SessionViews {
        SessionViews { registry, names }
    }
}

impl crate::admin::streams::Source for SessionViews {
    fn sessions(
        &self,
        now: Timestamp,
    ) -> crate::admin::streams::BoxFuture<'_, Vec<crate::admin::streams::Session>> {
        let views = self.registry.snapshot(now);
        let names = std::sync::Arc::clone(&self.names);
        Box::pin(async move {
            let mut out = Vec::with_capacity(views.len());
            for view in &views {
                let id = view.session.user.id.clone();
                let name = names(id.clone()).await.unwrap_or(id);
                out.push(stream_session(view, name));
            }
            out
        })
    }
}

/// Converts one registry view to its wire shape. Season and episode numbers
/// are sent for episodes even when zero, since season 0 is specials; year is
/// sent only when known.
pub fn stream_session(view: &sessions::View, user_name: String) -> crate::admin::streams::Session {
    use crate::admin::streams;
    let mut item = streams::Item {
        id: view.session.item.id.clone(),
        kind: view.session.item.kind.clone(),
        title: view.session.item.title.clone(),
        series_title: view.session.item.series_title.clone(),
        ..streams::Item::default()
    };
    if view.session.item.kind == "episode" {
        item.season = Some(view.session.item.season);
        item.episode = Some(view.session.item.episode);
    }
    if view.session.item.year > 0 {
        item.year = Some(view.session.item.year);
    }
    let client = if view.session.client_name.is_empty() {
        None
    } else {
        Some(streams::Client {
            name: view.session.client_name.clone(),
        })
    };
    streams::Session {
        id: view.session.id.clone(),
        user: streams::User {
            id: view.session.user.id.clone(),
            name: user_name,
        },
        client,
        item,
        started_at: view.session.started_at,
        last_seen_at: view.session.last_seen_at,
        idle: view.idle,
        mode: view.session.mode.clone(),
        transcode_reason: view.session.transcode_reason.clone(),
        protocol: view.session.protocol.clone(),
        packager: view.session.packager.clone(),
        duration_ms: view.session.duration_ms,
        video: view.session.video.as_ref().map(stream_video),
        audio: view.session.audio.as_ref().map(stream_audio),
        output: view.session.output.as_ref().map(stream_output),
        position_ms: None,
        bitrate_bps: view.bitrate_bps,
    }
}

fn stream_video(video: &Video) -> crate::admin::streams::Video {
    crate::admin::streams::Video {
        codec: video.codec.clone(),
        width: video.width,
        height: video.height,
    }
}

fn stream_audio(audio: &Audio) -> crate::admin::streams::Audio {
    crate::admin::streams::Audio {
        codec: audio.codec.clone(),
        channels: audio.channels,
        language: audio.language.clone(),
    }
}

fn stream_output(output: &Output) -> crate::admin::streams::Output {
    crate::admin::streams::Output {
        video_codec: output.video_codec.clone(),
        max_height: output.max_height,
        bitrate_bps: output.bitrate_bps,
    }
}

// --- the streams section's saved positions -----------------------------

/// Answers the streams' saved-position lookup from the progress store. A
/// failed read is logged and reported as no saved position. Port of
/// `progressPositions` in `internal/server/sessions.go`.
pub struct ProgressPositions {
    store: Arc<crate::playback::progress::Store>,
}

impl ProgressPositions {
    /// Wraps the progress store.
    pub fn new(store: Arc<crate::playback::progress::Store>) -> ProgressPositions {
        ProgressPositions { store }
    }
}

impl crate::admin::streams::Positions for ProgressPositions {
    fn position(
        &self,
        user_id: &str,
        kind: &str,
        item_id: &str,
    ) -> crate::admin::streams::BoxFuture<'_, Option<(i64, Timestamp)>> {
        let store = Arc::clone(&self.store);
        let user_id = user_id.to_string();
        let kind = kind.to_string();
        let item_id = item_id.to_string();
        Box::pin(async move {
            match store.get(&user_id, &kind, &item_id).await {
                Ok(entry) => Some((entry.position_ms, entry.updated_at)),
                Err(e) => {
                    if !matches!(e, crate::playback::progress::Error::NotFound) {
                        tracing::warn!(
                            error = %e,
                            item_id = %item_id,
                            owner_kind = %kind,
                            "progress: position for streams"
                        );
                    }
                    None
                }
            }
        })
    }
}

#[cfg(test)]
mod streams_tests {
    use super::*;
    use crate::playback::sessions::{
        Audio as SessionAudio, Output as SessionOutput, Video as SessionVideo,
    };

    /// `TestStreamSessionMapsFacts`.
    #[test]
    fn stream_session_maps_facts() {
        let mut session = sessions::Session::default();
        session.id = "s1".to_string();
        session.item = sessions::Item {
            id: "e1".to_string(),
            kind: "episode".to_string(),
            season: 0,
            episode: 2,
            ..sessions::Item::default()
        };
        session.started_at = Timestamp(1_000);
        session.mode = "transcode".to_string();
        session.protocol = "hls".to_string();
        session.packager = "mpegts".to_string();
        session.duration_ms = 2_640_000;
        session.video = Some(SessionVideo {
            codec: "hevc".to_string(),
            width: 3840,
            height: 2160,
        });
        session.audio = Some(SessionAudio {
            codec: "ac3".to_string(),
            channels: 6,
            language: "eng".to_string(),
        });
        session.output = Some(SessionOutput {
            video_codec: "h264".to_string(),
            max_height: 720,
            bitrate_bps: 4_000_000,
        });
        let view = sessions::View {
            session,
            bitrate_bps: Some(3_500_000),
            idle: false,
        };
        let got = stream_session(&view, "Someone".to_string());
        assert_eq!(
            (
                got.protocol.as_str(),
                got.packager.as_str(),
                got.duration_ms
            ),
            ("hls", "mpegts", 2_640_000)
        );
        assert_eq!(got.video.as_ref().map(|v| v.width), Some(3840));
        assert_eq!(
            got.audio.as_ref().map(|a| a.language.clone()),
            Some("eng".to_string())
        );
        assert_eq!(got.output.as_ref().map(|o| o.max_height), Some(720));
        assert_eq!(got.bitrate_bps, Some(3_500_000));
        // An episode's season 0 is sent: season 0 is specials.
        assert_eq!(got.item.season, Some(0));
        assert_eq!(got.item.episode, Some(2));
        assert_eq!(got.user.name, "Someone");
    }

    /// The client name reaches the item, and a blank name leaves it out.
    #[tokio::test]
    async fn client_name_flows_to_the_stream_item() {
        let registry = Arc::new(Registry::new(
            moss_platform::timestamp::MINUTE,
            moss_platform::timestamp::HOUR,
        ));
        let now = Timestamp(100_000);
        let sources = StartSessions::new(Arc::clone(&registry));
        for name in ["Living room TV", ""] {
            let mut opened = start::OpenedSession {
                user_id: "local".to_string(),
                kind: "movie".to_string(),
                item_id: "m1".to_string(),
                mode: "remux".to_string(),
                expires_at: Timestamp(now.0 + 3_600_000),
                ..start::OpenedSession::default()
            };
            opened.client_name = name.to_string();
            start::Sessions::open(&sources, opened, now)
                .await
                .expect("open");
        }
        let views = registry.snapshot(now);
        assert_eq!(views.len(), 2);
        let mut named = 0;
        let mut bare = 0;
        for view in &views {
            let session = stream_session(view, "local".to_string());
            match &session.client {
                Some(client) => {
                    named += 1;
                    assert_eq!(client.name, "Living room TV");
                }
                None => bare += 1,
            }
        }
        assert_eq!((named, bare), (1, 1));
    }
}
