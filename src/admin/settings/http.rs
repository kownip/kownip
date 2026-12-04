//! `GET` and `PATCH /api/v1/admin/config`. Port of
//! `internal/admin/settings/http.go`.

use std::sync::Arc;

use axum::extract::Request;
use axum::response::Response;
use http::StatusCode;
use serde::Serialize;
use serde_json::Value;

use crate::platform::api::{self, Failure};
use crate::platform::config::{Resolved, SettingType, SettingValue, Source};
use crate::platform::http::client_addr::TrustedProxies;
use crate::platform::identity;
use crate::server::{add, Level};

use super::service::Service;

const SIGNIN_METHODS_KEY: &str = "KOWNIP_ACCOUNTS_SIGNIN_METHODS";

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

    /// `400 invalid_value` when `patch` sets passkey-only sign-in and the
    /// caller has no passkey.
    async fn check_passkey_only(
        &self,
        caller: Option<String>,
        patch: &std::collections::BTreeMap<String, Box<serde_json::value::RawValue>>,
    ) -> Result<(), Failure> {
        let Some(passkeys) = &self.passkeys else {
            return Ok(());
        };
        let wants_passkey_only = patch
            .get(SIGNIN_METHODS_KEY)
            .and_then(|raw| serde_json::from_str::<String>(raw.get()).ok())
            .is_some_and(|value| value.trim() == "passkey");
        if !wants_passkey_only {
            return Ok(());
        }
        let has_one = match caller {
            Some(id) => !passkeys
                .list(&id)
                .await
                .map_err(Failure::internal)?
                .is_empty(),
            None => false,
        };
        if has_one {
            return Ok(());
        }
        Err(Failure::Api(super::service::invalid_value(
            SIGNIN_METHODS_KEY,
            "add a passkey to your own account before you turn password sign-in off",
        )))
    }

    /// Registers the endpoints on `mux`.
    pub fn routes(self, mux: &mut api::Mux) {
        let handler = Arc::new(self);
        let h = Arc::clone(&handler);
        add(
            mux,
            "GET /api/v1/admin/config",
            Level::Admin,
            move |request| {
                let h = Arc::clone(&h);
                async move { h.get(request).await }
            },
        );
        let h = Arc::clone(&handler);
        add(
            mux,
            "PATCH /api/v1/admin/config",
            Level::Admin,
            move |request| {
                let h = Arc::clone(&h);
                async move { h.patch(request).await }
            },
        );
    }

    pub(crate) async fn get(&self, _request: Request) -> Response {
        match self.svc.get().await {
            Ok(resolved) => api::write_json(StatusCode::OK, &self.to_json(&resolved)),
            Err(failure) => api::write_error(failure),
        }
    }

    pub(crate) async fn patch(&self, request: Request) -> Response {
        let caller = identity::user_from(request.extensions()).map(|u| u.id.clone());
        let patch: std::collections::BTreeMap<String, Box<serde_json::value::RawValue>> =
            match api::decode_json(request).await {
                Ok(patch) => patch,
                Err(failure) => return api::write_error(failure),
            };
        if let Err(failure) = self.check_passkey_only(caller, &patch).await {
            return api::write_error(failure);
        }
        match self.svc.patch(patch).await {
            Ok(resolved) => api::write_json(StatusCode::OK, &self.to_json(&resolved)),
            Err(failure) => api::write_error(failure),
        }
    }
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
