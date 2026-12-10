//! `GET` and `PATCH /api/v1/admin/config`. Port of
//! `internal/admin/settings/http.go`.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;
use serde_json::Value;

use crate::platform::api::{self, Failure};
use crate::platform::config::{Resolved, SettingType, SettingValue, Source};
use crate::platform::http::client_addr::TrustedProxies;
use crate::platform::identity::{self, CurrentUser};
use crate::server::{self, Level};

use super::service::Service;

const SIGNIN_METHODS_KEY: &str = "KOWNIP_ACCOUNTS_SIGNIN_METHODS";

/// Settings that open a way into accounts or hand out access, so a stolen
/// session must not change them: the sign-in methods (turn password sign-in
/// back on), the session lifetimes (keep a stolen session alive for years),
/// the public URL (login code links, the passkey site and the OIDC issuer
/// point at it), the trusted proxies (trusting every address lets a client
/// make up its address and start fresh sign-in limiter counts), the `.strm`
/// base URL and key (where the files' signed links point, and whose access
/// they carry), the web folder and the ffmpeg path (files kownip serves or
/// runs), and the Secure cookie flag and the HTTPS redirect (whether the
/// session cookie can cross plain HTTP).
const RECENT_SIGN_IN_KEYS: [&str; 11] = [
    SIGNIN_METHODS_KEY,
    "KOWNIP_ACCOUNTS_SESSION_TTL",
    "KOWNIP_ACCOUNTS_SESSION_MAX_AGE",
    super::service::PUBLIC_URL_KEY,
    "KOWNIP_SERVER_TRUSTED_PROXIES",
    "KOWNIP_EXPORT_STRM_BASE_URL",
    "KOWNIP_EXPORT_STRM_KEY",
    "KOWNIP_SERVER_WEB_DIR",
    "KOWNIP_TRANSCODE_FFMPEG_PATH",
    "KOWNIP_ACCOUNTS_COOKIE_SECURE",
    "KOWNIP_SERVER_TLS_REDIRECT",
];

/// Serves `GET` and `PATCH /api/v1/admin/config`.
pub struct Handler {
    svc: Arc<Service>,
    passkeys: Option<Arc<crate::accounts::passkeys::Service>>,
    proxies: Option<Arc<TrustedProxies>>,
}

impl Handler {
    /// Builds the handler over `svc`.
    pub fn new(svc: Arc<Service>) -> Handler {
        Handler {
            svc,
            passkeys: None,
            proxies: None,
        }
    }

    /// Reports the last untrusted address that sent `X-Forwarded-For`.
    pub fn with_proxies(mut self, proxies: Arc<TrustedProxies>) -> Handler {
        self.proxies = Some(proxies);
        self
    }

    fn to_json(&self, resolved: &[Resolved]) -> ConfigJson {
        ConfigJson {
            items: resolved.iter().map(item_json).collect(),
            untrusted_proxy: self
                .proxies
                .as_ref()
                .and_then(|proxies| proxies.untrusted_forwarder())
                .map(|ip| ip.to_string()),
        }
    }

    /// Refuses passkey-only sign-in from an admin who has no passkey, so the
    /// change cannot lock that admin out.
    pub fn with_passkeys(mut self, passkeys: Arc<crate::accounts::passkeys::Service>) -> Handler {
        self.passkeys = Some(passkeys);
        self
    }

    /// `400 invalid_value` when `sent` (from [`resolve_keys`]) sets
    /// passkey-only sign-in and the caller has no passkey.
    async fn check_passkey_only(
        &self,
        caller: &str,
        sent: &[(String, &serde_json::value::RawValue)],
    ) -> Result<(), Failure> {
        let Some(passkeys) = &self.passkeys else {
            return Ok(());
        };
        let wants_passkey_only = sent
            .iter()
            .filter(|(key, _)| key == SIGNIN_METHODS_KEY)
            .filter_map(|(_, raw)| serde_json::from_str::<String>(raw.get()).ok())
            .any(|value| value.trim() == "passkey");
        if !wants_passkey_only {
            return Ok(());
        }
        let own = passkeys.list(caller).await.map_err(Failure::internal)?;
        if !own.is_empty() {
            return Ok(());
        }
        Err(Failure::Api(super::service::invalid_value(
            SIGNIN_METHODS_KEY,
            "add a passkey to your own account before you turn password sign-in off",
        )))
    }

    /// Registers the endpoints on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        server::routes(mux, Arc::new(self))
            .add("GET /api/v1/admin/config", Level::Admin, get)
            .add("PATCH /api/v1/admin/config", Level::Admin, patch);
    }
}

/// The settings `patch` sends, each under its environment variable name, with
/// the value. The settings service accepts the dotted name too, so a check on
/// a setting reads this list and cannot be passed by the other name. An
/// unknown key is left out; the service refuses it.
fn resolve_keys(
    patch: &std::collections::BTreeMap<String, Box<serde_json::value::RawValue>>,
) -> Vec<(String, &serde_json::value::RawValue)> {
    patch
        .iter()
        .filter_map(|(name, raw)| {
            crate::platform::config::lookup_setting(name).map(|s| (s.key, raw.as_ref()))
        })
        .collect()
}

pub(super) async fn get(State(h): State<Arc<Handler>>) -> Result<Response, Failure> {
    let resolved = h.svc.get().await?;
    Ok(api::write_json(StatusCode::OK, &h.to_json(&resolved)))
}

pub(super) async fn patch(
    State(h): State<Arc<Handler>>,
    CurrentUser(caller): CurrentUser,
    request: Request,
) -> Result<Response, Failure> {
    let recent = identity::signed_in_recently(request.extensions());
    let patch: std::collections::BTreeMap<String, Box<serde_json::value::RawValue>> =
        api::decode_json(request).await?;
    let sent = resolve_keys(&patch);
    if !recent
        && sent
            .iter()
            .any(|(key, _)| RECENT_SIGN_IN_KEYS.contains(&key.as_str()))
    {
        return Err(identity::recent_sign_in_required(
            "changing a setting that controls access",
        ));
    }
    h.check_passkey_only(&caller.id, &sent).await?;
    let resolved = h.svc.patch(patch).await?;
    Ok(api::write_json(StatusCode::OK, &h.to_json(&resolved)))
}

/// The wire shape of one resolved setting. Field order and `omitempty` follow
/// Go's `settingJSON`.
#[derive(Serialize)]
struct SettingJson {
    key: String,
    name: String,
    label: String,
    page: String,
    #[serde(rename = "type")]
    setting_type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    set: Option<bool>,
    source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    default: Option<Value>,
    writable: bool,
    advanced: bool,
    restart_required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    minimum: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    maximum: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    options: Option<Vec<String>>,
    description: String,
}

#[derive(Serialize)]
struct ConfigJson {
    items: Vec<SettingJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    untrusted_proxy: Option<String>,
}

fn item_json(r: &Resolved) -> SettingJson {
    let mut item = SettingJson {
        key: r.setting.key.clone(),
        name: r.setting.name.clone(),
        label: r.setting.label.clone(),
        page: r.setting.page.clone(),
        setting_type: r.setting.setting_type.as_str(),
        value: None,
        set: None,
        source: source_str(r.source),
        default: None,
        writable: r.setting.writable,
        advanced: r.setting.advanced,
        restart_required: r.restart_required,
        minimum: None,
        maximum: None,
        options: None,
        description: r.setting.description.clone(),
    };
    if r.setting.setting_type == SettingType::Secret {
        item.set = Some(r.set);
        return item;
    }
    item.value = Some(match r.value {
        SettingValue::Integer(n) => Value::from(n),
        SettingValue::Text(ref text) => Value::from(text.clone()),
    });

    if r.setting.has_default {
        let default = if r.setting.setting_type == SettingType::Integer {
            // The registry stores defaults as text; the wire type is an
            // integer, matching value.
            let n = match r.setting.parse(&r.setting.default) {
                Ok(SettingValue::Integer(n)) => n,
                _ => 0,
            };
            Value::from(n)
        } else {
            Value::from(r.setting.default.clone())
        };
        item.default = Some(default);
    }
    if r.setting.setting_type == SettingType::Integer {
        item.minimum = Some(r.setting.min);
        if r.setting.max > 0 {
            item.maximum = Some(r.setting.max);
        }
    }
    if r.setting.setting_type == SettingType::Enum && !r.setting.options.is_empty() {
        item.options = Some(r.setting.options.clone());
    }
    item
}

fn source_str(source: Source) -> &'static str {
    source.as_str()
}

#[cfg(test)]
mod guard_tests {
    /// A guarded key that names no setting would guard nothing.
    #[test]
    fn every_guarded_key_is_a_setting() {
        for key in super::RECENT_SIGN_IN_KEYS {
            let setting = crate::platform::config::lookup_setting(key);
            assert_eq!(setting.map(|s| s.key).as_deref(), Some(key), "{key}");
        }
    }
}
