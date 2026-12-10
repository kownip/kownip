use std::collections::HashMap;
use std::sync::Mutex;

use super::*;
use moss_config::Config;
use moss_platform::config::{SettingType, Settings as _};
use moss_platform::timestamp::MINUTE;

/// Records what each component was told.
#[derive(Default)]
struct Fake {
    log_level: Mutex<Option<Level>>,
    max_streams: Mutex<Option<i64>>,
    max_concurrent: Mutex<Option<i64>>,
    ttl: Mutex<Option<Duration>>,
    approval: Mutex<Option<bool>>,
    webdav: Mutex<Option<bool>>,
    hardware: Mutex<Vec<HWSettings>>,
    secrets: Mutex<Vec<(String, String)>>,
    providers: Mutex<Vec<String>>,
    /// The component and the value of each setting sent by key.
    keyed: Mutex<Vec<(&'static str, String, SettingValue)>>,
    calls: Mutex<usize>,
}

impl Fake {
    fn call(&self) {
        *self.calls.lock().unwrap() += 1;
    }

    fn key(&self, component: &'static str, key: &str, value: &SettingValue) {
        self.call();
        let sent = (component, key.to_string(), value.clone());
        self.keyed.lock().unwrap().push(sent);
    }

    /// The settings a component was sent by key.
    fn keyed(&self, component: &str) -> HashMap<String, SettingValue> {
        let keyed = self.keyed.lock().unwrap();
        keyed
            .iter()
            .filter(|(c, _, _)| *c == component)
            .map(|(_, key, value)| (key.clone(), value.clone()))
            .collect()
    }
}

impl Components for Fake {
    fn set_log_level(&self, level: Level) {
        self.call();
        *self.log_level.lock().unwrap() = Some(level);
    }
    fn set_logs_setting(&self, key: &str, value: &SettingValue) {
        self.key("logs", key, value);
    }
    fn set_transcode_max_streams(&self, n: i64) {
        self.call();
        *self.max_streams.lock().unwrap() = Some(n);
    }
    fn set_transcode_max_concurrent(&self, n: i64) {
        self.call();
        *self.max_concurrent.lock().unwrap() = Some(n);
    }
    fn set_playback_link_ttl(&self, ttl: Duration) {
        self.call();
        *self.ttl.lock().unwrap() = Some(ttl);
    }
    fn set_playback_setting(&self, key: &str, value: &SettingValue) {
        self.key("playback", key, value);
    }
    fn set_server_setting(&self, key: &str, value: &SettingValue) {
        self.key("server", key, value);
    }
    fn set_requests_need_approval(&self, on: bool) {
        self.call();
        *self.approval.lock().unwrap() = Some(on);
    }
    fn set_signin_setting(&self, key: &str, value: &SettingValue) {
        self.key("signin", key, value);
    }
    fn set_task_setting(&self, key: &str, value: &SettingValue) {
        self.key("task", key, value);
    }
    fn set_metadata_provider(&self, choice: &str) {
        self.call();
        self.providers.lock().unwrap().push(choice.to_string());
    }
    fn set_secret(&self, key: &str, secret: &Secret) {
        self.call();
        let sent = (key.to_string(), secret.reveal().to_string());
        self.secrets.lock().unwrap().push(sent);
    }
    fn set_search_setting(&self, key: &str, value: &SettingValue) {
        self.key("search", key, value);
    }
    fn set_hardware(&self, settings: HWSettings) {
        self.call();
        self.hardware.lock().unwrap().push(settings);
    }
    fn set_export_setting(&self, key: &str, value: &SettingValue) {
        self.key("export", key, value);
    }
    fn set_webdav_enabled(&self, on: bool) {
        self.call();
        *self.webdav.lock().unwrap() = Some(on);
    }
    fn set_nfs_setting(&self, key: &str, value: &SettingValue) {
        self.key("nfs", key, value);
    }
}

/// Saves `pairs` over `cfg` and applies them.
fn apply_over(live: &LiveSettings<Fake>, cfg: Config, pairs: &[(&str, &str)]) {
    let stored = pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    let resolved = moss_config::Registry::new(cfg)
        .resolve(&stored, &|_| None)
        .expect("resolve");
    let changed: Vec<&str> = pairs.iter().map(|(k, _)| *k).collect();
    live.apply(&resolved, &changed);
}

fn apply(pairs: &[(&str, &str)]) -> Fake {
    let live = LiveSettings(Fake::default());
    apply_over(&live, Config::default(), pairs);
    live.0
}

/// A setting that can be saved and is not read at start reaches a component,
/// and one that is read at start does not.
#[test]
fn every_live_setting_has_a_target() {
    const READ_ELSEWHERE: [&str; 2] = ["KOWNIP_MEDIA_DIR", "KOWNIP_TRANSCODE_WORK_DIR"];
    for s in moss_config::settings() {
        let live = s.writable && !s.startup && !READ_ELSEWHERE.contains(&s.key.as_str());
        assert_eq!(target(&s.key).is_some(), live, "{}", s.key);
        let secret = s.setting_type == SettingType::Secret;
        assert_eq!(target(&s.key) == Some(Target::Secret), secret, "{}", s.key);
    }
}

#[test]
fn single_values_reach_their_components() {
    let fake = apply(&[
        ("KOWNIP_SERVER_LOG_LEVEL", "debug"),
        ("KOWNIP_TRANSCODE_MAX_STREAMS", "4"),
        ("KOWNIP_TRANSCODE_MAX_CONCURRENT", "5"),
        ("KOWNIP_PLAYBACK_LINK_TTL", "30m"),
        ("KOWNIP_METADATA_PROVIDER", "hybrid"),
        ("KOWNIP_ACQUISITION_REQUIRE_APPROVAL", "false"),
        ("KOWNIP_EXPORT_WEBDAV_ENABLED", "true"),
    ]);
    assert_eq!(*fake.log_level.lock().unwrap(), Some(Level::Debug));
    assert_eq!(*fake.max_streams.lock().unwrap(), Some(4));
    assert_eq!(*fake.max_concurrent.lock().unwrap(), Some(5));
    assert_eq!(*fake.ttl.lock().unwrap(), Some(30 * MINUTE));
    assert_eq!(*fake.providers.lock().unwrap(), ["hybrid"]);
    assert_eq!(*fake.approval.lock().unwrap(), Some(false));
    assert_eq!(*fake.webdav.lock().unwrap(), Some(true));
    assert_eq!(*fake.calls.lock().unwrap(), 7, "one call per key");
}

#[test]
fn task_settings_reach_the_scheduler() {
    let fake = apply(&[
        ("KOWNIP_JOBS_WORKERS", "6"),
        ("KOWNIP_JOBS_AGE_AFTER", "2h"),
        ("KOWNIP_JOBS_KEEP", "10"),
        ("KOWNIP_JOBS_MAX_AGE", "48h"),
        ("KOWNIP_JOBS_LOG_MAX_AGE", "24h"),
        ("KOWNIP_METADATA_TMDB_RATE", "20"),
        ("KOWNIP_METADATA_TMDB_BURST", "25"),
        ("KOWNIP_METADATA_TMDB_TASK_SHARE", "50"),
    ]);
    let text = |s: &str| SettingValue::Text(s.to_string());
    let want: HashMap<String, SettingValue> = [
        ("KOWNIP_JOBS_WORKERS", SettingValue::Integer(6)),
        ("KOWNIP_JOBS_AGE_AFTER", text("2h0m0s")),
        ("KOWNIP_JOBS_KEEP", SettingValue::Integer(10)),
        ("KOWNIP_JOBS_MAX_AGE", text("48h0m0s")),
        ("KOWNIP_JOBS_LOG_MAX_AGE", text("24h0m0s")),
        ("KOWNIP_METADATA_TMDB_RATE", SettingValue::Integer(20)),
        ("KOWNIP_METADATA_TMDB_BURST", SettingValue::Integer(25)),
        ("KOWNIP_METADATA_TMDB_TASK_SHARE", SettingValue::Integer(50)),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    assert_eq!(fake.keyed("task"), want);
}

#[test]
fn still_settings_reach_the_metadata_service() {
    let fake = apply(&[
        ("KOWNIP_METADATA_STILLS", "off"),
        ("KOWNIP_METADATA_STILLS_MAX_SIZE", "3"),
        ("KOWNIP_METADATA_STILLS_MAX_AGE", "24h"),
    ]);
    let applied = fake.keyed("search");
    assert_eq!(applied["KOWNIP_METADATA_STILLS"].text(), "off");
    assert_eq!(applied["KOWNIP_METADATA_STILLS_MAX_SIZE"].integer(), 3);
    assert_eq!(applied["KOWNIP_METADATA_STILLS_MAX_AGE"].text(), "24h0m0s");
}

#[test]
fn keyed_settings_reach_their_components() {
    for (component, key, value) in [
        ("logs", "KOWNIP_LOGS_STDERR", "false"),
        (
            "playback",
            "KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_MODE",
            "always",
        ),
        ("signin", "KOWNIP_SIGNIN_ARTWORK", "posters"),
        (
            "signin",
            "KOWNIP_SERVER_PUBLIC_URL",
            "https://media.example.com",
        ),
        ("server", "KOWNIP_SERVER_NAME", "Home"),
        ("server", "KOWNIP_SERVER_TIMEZONE", "Europe/London"),
        ("task", "KOWNIP_JOBS_PRUNE_SCHEDULE", "2h0m0s"),
        ("search", "KOWNIP_SEARCH_ALIAS_LANGUAGES", "nl"),
        ("export", "KOWNIP_EXPORT_STRM_DIR", "/srv/strm"),
        ("nfs", nfs::PATH_KEY, "/srv/mount"),
    ] {
        let fake = apply(&[(key, value)]);
        let want = HashMap::from([(key.to_string(), SettingValue::Text(value.to_string()))]);
        assert_eq!(fake.keyed(component), want, "{key}");
        assert_eq!(*fake.calls.lock().unwrap(), 1, "{key}: one call");
    }
}

/// Whatever the number of hardware keys in a patch, vod is told once, with all
/// five values in effect.
#[test]
fn hardware_settings_apply_together_and_once() {
    let live = LiveSettings(Fake::default());
    let cfg = Config {
        hw_accel_device: "/dev/dri/renderD128".into(),
        hw_accel_max_sessions: 2,
        hw_accel_decode: "off".into(),
        ..Config::default()
    };
    apply_over(
        &live,
        cfg.clone(),
        &[
            ("KOWNIP_TRANSCODE_HWACCEL", "vaapi"),
            ("KOWNIP_TRANSCODE_HWACCEL_PREFER", "speed"),
        ],
    );
    let want = HWSettings {
        accel: "vaapi".into(),
        device: "/dev/dri/renderD128".into(),
        decode: "off".into(),
        max_sessions: 2,
        prefer: "speed".into(),
    };
    assert_eq!(*live.0.hardware.lock().unwrap(), [want]);

    apply_over(&live, cfg, &[("KOWNIP_JOBS_WORKERS", "2")]);
    let sent = live.0.hardware.lock().unwrap().len();
    assert_eq!(sent, 1, "another patch set hardware");
}

/// A resolved secret has no value, so `apply` sends none.
#[test]
fn a_secret_reaches_its_component_through_set_secret_only() {
    let live = LiveSettings(Fake::default());
    let key = "KOWNIP_METRICS_TOKEN";
    apply_over(&live, Config::default(), &[(key, "scrape-token")]);
    assert_eq!(*live.0.calls.lock().unwrap(), 0);
    live.set_secret(key, &Secret::new("scrape-token"));
    let want = [(key.to_string(), "scrape-token".to_string())];
    assert_eq!(*live.0.secrets.lock().unwrap(), want);
}
