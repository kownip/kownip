//! Jellyfin's answer shapes that more than one area writes, and the forms of
//! its values.
//!
//! Some apps decode strictly and refuse an answer with a missing field. So a
//! list field is always written, as `[]` when empty, and these structs have no
//! optional list.

use moss_accounts::users;
use moss_platform::timestamp::Timestamp;
use serde::Serialize;

/// A time as Jellyfin writes it: UTC with seven decimals,
/// `2006-01-02T15:04:05.0000000Z`.
pub fn date(at: Timestamp) -> String {
    let millis = at.0;
    let seconds = millis.div_euclid(1000);
    let fraction = millis.rem_euclid(1000) * 10_000;
    let whole = chrono::DateTime::from_timestamp(seconds, 0).unwrap_or_default();
    format!("{}.{fraction:07}Z", whole.format("%Y-%m-%dT%H:%M:%S"))
}

/// A moss id in the form Jellyfin apps keep: lower-case hex without dashes.
pub fn dashless(id: &str) -> String {
    id.chars()
        .filter(|c| *c != '-')
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether `given` (dashed or not, in any case) names the id `id`.
pub fn same_id(given: &str, id: &str) -> bool {
    dashless(given) == dashless(id)
}

/// Jellyfin's `UserDto`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct User {
    pub name: String,
    pub server_id: String,
    pub server_name: String,
    pub id: String,
    pub has_password: bool,
    pub has_configured_password: bool,
    pub has_configured_easy_password: bool,
    pub enable_auto_login: bool,
    pub last_login_date: String,
    pub last_activity_date: String,
    pub configuration: UserConfiguration,
    pub policy: UserPolicy,
}

impl User {
    /// The DTO of `user`, signed in on `session`, who has a password when
    /// `has_password`, on the server `server_id` named `server_name`.
    pub fn of(
        user: &users::User,
        session: &users::AuthSession,
        has_password: bool,
        server_id: &str,
        server_name: &str,
    ) -> User {
        User {
            // Jellyfin has one name, the sign-in name. Clients send it back to sign in again.
            name: user.username.clone(),
            server_id: server_id.to_string(),
            server_name: server_name.to_string(),
            id: dashless(&user.id),
            has_password,
            has_configured_password: has_password,
            has_configured_easy_password: false,
            enable_auto_login: false,
            last_login_date: date(session.signed_in_at),
            last_activity_date: date(session.last_seen_at),
            configuration: UserConfiguration::default(),
            policy: UserPolicy::of(user),
        }
    }
}

/// Jellyfin's `UserPolicy`. The rules it reports are moss's: the layer has
/// no transcoding, every user may download (the apps direct play only what
/// they may download), and the libraries a user sees are filtered by moss's
/// grants, so the policy names no folders.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct UserPolicy {
    pub is_administrator: bool,
    pub is_hidden: bool,
    pub enable_collection_management: bool,
    pub enable_subtitle_management: bool,
    pub enable_lyric_management: bool,
    pub is_disabled: bool,
    pub blocked_tags: Vec<String>,
    pub allowed_tags: Vec<String>,
    pub enable_user_preference_access: bool,
    pub access_schedules: Vec<serde_json::Value>,
    pub block_unrated_items: Vec<String>,
    pub enable_remote_control_of_other_users: bool,
    pub enable_shared_device_control: bool,
    pub enable_remote_access: bool,
    pub enable_live_tv_management: bool,
    pub enable_live_tv_access: bool,
    pub enable_media_playback: bool,
    pub enable_audio_playback_transcoding: bool,
    pub enable_video_playback_transcoding: bool,
    pub enable_playback_remuxing: bool,
    pub force_remote_source_transcoding: bool,
    pub enable_content_deletion: bool,
    pub enable_content_deletion_from_folders: Vec<String>,
    pub enable_content_downloading: bool,
    pub enable_sync_transcoding: bool,
    pub enable_media_conversion: bool,
    pub enabled_devices: Vec<String>,
    pub enable_all_devices: bool,
    pub enabled_channels: Vec<String>,
    pub enable_all_channels: bool,
    pub enabled_folders: Vec<String>,
    pub enable_all_folders: bool,
    pub invalid_login_attempt_count: i64,
    pub login_attempts_before_lockout: i64,
    pub max_active_sessions: i64,
    pub enable_public_sharing: bool,
    pub blocked_media_folders: Vec<String>,
    pub blocked_channels: Vec<String>,
    pub remote_client_bitrate_limit: i64,
    pub authentication_provider_id: String,
    pub password_reset_provider_id: String,
    pub sync_play_access: String,
}

impl UserPolicy {
    /// The policy of `user`.
    pub fn of(user: &users::User) -> UserPolicy {
        UserPolicy {
            is_administrator: user.is_admin,
            is_hidden: true,
            enable_collection_management: false,
            enable_subtitle_management: false,
            enable_lyric_management: false,
            is_disabled: user.disabled,
            blocked_tags: Vec::new(),
            allowed_tags: Vec::new(),
            enable_user_preference_access: true,
            access_schedules: Vec::new(),
            block_unrated_items: Vec::new(),
            enable_remote_control_of_other_users: false,
            enable_shared_device_control: false,
            enable_remote_access: true,
            enable_live_tv_management: false,
            enable_live_tv_access: false,
            enable_media_playback: true,
            enable_audio_playback_transcoding: false,
            enable_video_playback_transcoding: false,
            enable_playback_remuxing: false,
            force_remote_source_transcoding: false,
            enable_content_deletion: false,
            enable_content_deletion_from_folders: Vec::new(),
            enable_content_downloading: true,
            enable_sync_transcoding: false,
            enable_media_conversion: false,
            enabled_devices: Vec::new(),
            enable_all_devices: true,
            enabled_channels: Vec::new(),
            enable_all_channels: false,
            enabled_folders: Vec::new(),
            enable_all_folders: true,
            invalid_login_attempt_count: 0,
            login_attempts_before_lockout: -1,
            max_active_sessions: 0,
            enable_public_sharing: false,
            blocked_media_folders: Vec::new(),
            blocked_channels: Vec::new(),
            remote_client_bitrate_limit: 0,
            authentication_provider_id:
                "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider".to_string(),
            password_reset_provider_id:
                "Jellyfin.Server.Implementations.Users.DefaultPasswordResetProvider".to_string(),
            sync_play_access: "None".to_string(),
        }
    }
}

/// Jellyfin's `UserConfiguration`, with Jellyfin's defaults. The apps keep
/// their own track choices; moss applies its own playback defaults.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct UserConfiguration {
    pub audio_language_preference: String,
    pub play_default_audio_track: bool,
    pub subtitle_language_preference: String,
    pub display_missing_episodes: bool,
    pub grouped_folders: Vec<String>,
    pub subtitle_mode: String,
    pub display_collections_view: bool,
    pub enable_local_password: bool,
    pub ordered_views: Vec<String>,
    pub latest_items_excludes: Vec<String>,
    pub my_media_excludes: Vec<String>,
    pub hide_played_in_latest: bool,
    pub remember_audio_selections: bool,
    pub remember_subtitle_selections: bool,
    pub enable_next_episode_auto_play: bool,
    pub cast_receiver_id: String,
}

impl Default for UserConfiguration {
    fn default() -> UserConfiguration {
        UserConfiguration {
            audio_language_preference: String::new(),
            play_default_audio_track: true,
            subtitle_language_preference: String::new(),
            display_missing_episodes: false,
            grouped_folders: Vec::new(),
            subtitle_mode: "Default".to_string(),
            display_collections_view: false,
            enable_local_password: false,
            ordered_views: Vec::new(),
            latest_items_excludes: Vec::new(),
            my_media_excludes: Vec::new(),
            hide_played_in_latest: true,
            remember_audio_selections: true,
            remember_subtitle_selections: true,
            enable_next_episode_auto_play: true,
            cast_receiver_id: String::new(),
        }
    }
}

/// Jellyfin's `SessionInfoDto` for a session that just signed in.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct SessionInfo {
    pub play_state: PlayState,
    pub additional_users: Vec<serde_json::Value>,
    pub capabilities: Capabilities,
    pub remote_end_point: String,
    pub playable_media_types: Vec<String>,
    pub id: String,
    pub user_id: String,
    pub user_name: String,
    pub client: String,
    pub last_activity_date: String,
    pub last_playback_check_in: String,
    pub device_name: String,
    pub device_id: String,
    pub application_version: String,
    pub is_active: bool,
    pub supports_media_control: bool,
    pub supports_remote_control: bool,
    pub now_playing_queue: Vec<serde_json::Value>,
    pub now_playing_queue_full_items: Vec<serde_json::Value>,
    pub has_custom_device_name: bool,
    pub supported_commands: Vec<String>,
    pub server_id: String,
}

/// Jellyfin's `PlayerStateInfo` of a session that plays nothing.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct PlayState {
    pub can_seek: bool,
    pub is_paused: bool,
    pub is_muted: bool,
    pub repeat_mode: String,
    pub playback_order: String,
}

impl Default for PlayState {
    fn default() -> PlayState {
        PlayState {
            can_seek: false,
            is_paused: false,
            is_muted: false,
            repeat_mode: "RepeatNone".to_string(),
            playback_order: "Default".to_string(),
        }
    }
}

/// Jellyfin's `ClientCapabilitiesDto` of a session that sent none.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Capabilities {
    pub playable_media_types: Vec<String>,
    pub supported_commands: Vec<String>,
    pub supports_media_control: bool,
    pub supports_persistent_identifier: bool,
}

/// Jellyfin's `AuthenticationResult`: the answer to a sign-in.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct AuthenticationResult {
    pub user: User,
    pub session_info: SessionInfo,
    pub access_token: String,
    pub server_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_have_seven_decimals() {
        assert_eq!(date(Timestamp(0)), "1970-01-01T00:00:00.0000000Z");
        assert_eq!(
            date(Timestamp(1_772_600_767_123)),
            "2026-03-04T05:06:07.1230000Z"
        );
    }

    #[test]
    fn ids_compare_with_or_without_dashes() {
        assert_eq!(dashless("0A1B-2c3d"), "0a1b2c3d");
        assert!(same_id("0a1b2c3d", "0A1B-2C3D"));
        assert!(!same_id("0a1b2c3e", "0a1b2c3d"));
    }
}
