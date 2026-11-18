//! Ports of `internal/platform/config/config_test.go`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use super::*;
use crate::platform::secrets::Secret;
use crate::timestamp::{Duration, MINUTE, SECOND};

const ALL_ENV: &[&str] = &[
    "MOSS_HTTP_ADDR",
    "MOSS_DATA_DIR",
    "MOSS_WEB_DIR",
    "MOSS_DB_DRIVER",
    "MOSS_DB_DSN",
    "MOSS_LOG_LEVEL",
    "MOSS_PLAYBACK_LINK_TTL",
    "MOSS_SESSION_IDLE",
    "MOSS_SESSION_DROP",
    "MOSS_SESSION_TTL",
    "MOSS_SESSION_MAX_AGE",
    "MOSS_COOKIE_SECURE",
    "MOSS_SEGMENT_DURATION_MS",
    "MOSS_FFMPEG_PATH",
    "MOSS_TRANSCODE_WORK_DIR",
    "MOSS_TRANSCODE_CACHE_BYTES",
    "MOSS_TRANSCODE_MAX_CONCURRENT",
    "MOSS_TRANSCODE_MAX_STREAMS",
    "MOSS_TASK_WORKERS",
    "MOSS_TASK_DISK_SLOTS",
    "MOSS_TASK_CPU_SLOTS",
    "MOSS_TASK_TMDB_SLOTS",
    "MOSS_TASK_AGE_AFTER",
    "MOSS_JOB_KEEP",
    "MOSS_JOB_MAX_AGE",
    "MOSS_JOB_LOG_MAX_AGE",
    "MOSS_TMDB_RATE",
    "MOSS_TMDB_BURST",
    "MOSS_TMDB_TASK_SHARE",
    "MOSS_SUBTITLE_DEFAULT_LANGUAGE",
    "MOSS_SUBTITLE_DEFAULT_MODE",
    "MOSS_AUDIO_DEFAULT_LANGUAGE",
    "MOSS_AUDIO_USE_DEFAULT_TRACK",
    "MOSS_RESUME_MIN_PERCENT",
    "MOSS_RESUME_MAX_PERCENT",
    "MOSS_SERVER_NAME",
    "MOSS_LIBRARY_SCAN_INTERVAL",
    "MOSS_METADATA_LANGUAGE",
    "MOSS_METADATA_COUNTRY",
    "MOSS_SIGNING_KEY",
    "MOSS_SIGNING_KEY_FILE",
    "MOSS_TMDB_API_KEY",
    "MOSS_TMDB_API_KEY_FILE",
];

/// The environment `t.Setenv` produces in the Go tests: every MOSS_* variable
/// is set (empty unless the case sets it) and HOME is a fresh directory.
struct TestEnv {
    vars: HashMap<String, String>,
    home: PathBuf,
}

impl Env for TestEnv {
    fn var(&self, key: &str) -> Option<String> {
        self.vars.get(key).cloned()
    }

    fn home_dir(&self) -> Option<PathBuf> {
        Some(self.home.clone())
    }

    fn lookup_path(&self, name: &str) -> Option<PathBuf> {
        let path = self.vars.get("PATH")?;
        for dir in path.split(':') {
            if dir.is_empty() {
                continue;
            }
            let candidate = Path::new(dir).join(name);
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = std::fs::metadata(&candidate) {
                if meta.is_file() && meta.permissions().mode() & 0o111 != 0 {
                    return Some(candidate);
                }
            }
        }
        None
    }
}

fn test_env(vars: &[(&str, &str)], home: &Path) -> TestEnv {
    let mut map: HashMap<String, String> = ALL_ENV
        .iter()
        .map(|key| ((*key).to_string(), String::new()))
        .collect();
    map.insert("HOME".to_string(), home.to_string_lossy().into_owned());
    for (key, value) in vars {
        map.insert((*key).to_string(), (*value).to_string());
    }
    TestEnv {
        vars: map,
        home: home.to_path_buf(),
    }
}

/// The configuration the defaults case expects.
fn defaults() -> Config {
    Config {
        http_addr: "127.0.0.1:8080".into(),
        data_dir: "data".into(),
        db_driver: "sqlite".into(),
        db_dsn: Path::new("data")
            .join("moss.db")
            .to_string_lossy()
            .into_owned(),
        log_level: "info".into(),
        signing_key: Secret::new("secret"),
        playback_link_ttl: DEFAULT_PLAYBACK_LINK_TTL,
        session_idle: DEFAULT_SESSION_IDLE,
        session_drop: DEFAULT_SESSION_DROP,
        auth_session_ttl: DEFAULT_AUTH_SESSION_TTL,
        auth_session_max_age: DEFAULT_AUTH_SESSION_MAX_AGE,
        transcode_work_dir: Path::new("data")
            .join("transcode")
            .to_string_lossy()
            .into_owned(),
        hw_accel_decode: "off".into(),
        hw_accel_prefer: "efficiency".into(),
        search_online_per_minute: 10,
        search_alias_languages: "en".into(),
        search_alias_countries: "US".into(),
        title_metadata_max_age: DEFAULT_TITLE_METADATA_MAX_AGE,
        task_age_after: DEFAULT_TASK_AGE_AFTER,
        subtitle_default_language: "none".into(),
        subtitle_default_mode: "off".into(),
        audio_default_language: "none".into(),
        audio_use_default_track: true,
        resume_max_percent: 90,
        server_name: String::new(),
        library_scan_interval: "manual".into(),
        metadata_language: "en-US".into(),
        metadata_country: "US".into(),
        ..Config::default()
    }
}

#[test]
fn load() {
    struct Case {
        name: &'static str,
        env: Vec<(&'static str, &'static str)>,
        want: Option<Config>,
        want_err: &'static str,
    }

    let empty: Vec<(&str, &str)> = Vec::new();
    let cases = vec![
        Case {
            name: "defaults",
            env: vec![("MOSS_SIGNING_KEY", "secret")],
            want: Some(defaults()),
            want_err: "",
        },
        Case {
            name: "all values set",
            env: vec![
                ("MOSS_HTTP_ADDR", "127.0.0.1:9090"),
                ("MOSS_DATA_DIR", "/var/lib/moss"),
                ("MOSS_DB_DRIVER", "postgres"),
                ("MOSS_DB_DSN", "postgres://moss@localhost/moss"),
                ("MOSS_LOG_LEVEL", "DEBUG"),
                ("MOSS_SEGMENT_DURATION_MS", "6000"),
                ("MOSS_PLAYBACK_LINK_TTL", "90m"),
                ("MOSS_SESSION_IDLE", "45s"),
                ("MOSS_SESSION_DROP", "10m"),
                ("MOSS_FFMPEG_PATH", "/usr/bin/ffmpeg"),
                ("MOSS_TRANSCODE_WORK_DIR", "/var/cache/moss/transcode"),
                ("MOSS_TRANSCODE_CACHE_BYTES", "4294967296"),
                ("MOSS_TRANSCODE_MAX_CONCURRENT", "2"),
                ("MOSS_TRANSCODE_MAX_STREAMS", "3"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: Some(Config {
                http_addr: "127.0.0.1:9090".into(),
                data_dir: "/var/lib/moss".into(),
                db_driver: "postgres".into(),
                db_dsn: "postgres://moss@localhost/moss".into(),
                log_level: "debug".into(),
                segment_duration_ms: 6000,
                playback_link_ttl: 90 * MINUTE,
                session_idle: 45 * SECOND,
                session_drop: 10 * MINUTE,
                ffmpeg_path: "/usr/bin/ffmpeg".into(),
                ffmpeg_explicit: true,
                transcode_work_dir: "/var/cache/moss/transcode".into(),
                transcode_cache_bytes: 4294967296,
                transcode_max_concurrent: 2,
                transcode_max_streams: 3,
                ..defaults()
            }),
            want_err: "",
        },
        Case {
            name: "auth settings",
            env: vec![
                ("MOSS_SIGNING_KEY", "secret"),
                ("MOSS_SESSION_TTL", "1h"),
                ("MOSS_SESSION_MAX_AGE", "2h"),
                ("MOSS_COOKIE_SECURE", "true"),
            ],
            want: Some(Config {
                auth_session_ttl: Duration(3600 * 1_000_000_000),
                auth_session_max_age: Duration(2 * 3600 * 1_000_000_000),
                cookie_secure: true,
                ..defaults()
            }),
            want_err: "",
        },
        Case {
            name: "postgres requires a DSN",
            env: vec![
                ("MOSS_DB_DRIVER", "postgres"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_DB_DSN",
        },
        Case {
            name: "invalid driver",
            env: vec![("MOSS_DB_DRIVER", "mysql"), ("MOSS_SIGNING_KEY", "secret")],
            want: None,
            want_err: "MOSS_DB_DRIVER",
        },
        Case {
            name: "invalid log level",
            env: vec![
                ("MOSS_LOG_LEVEL", "verbose"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_LOG_LEVEL",
        },
        Case {
            name: "invalid listen address",
            env: vec![("MOSS_HTTP_ADDR", "8080"), ("MOSS_SIGNING_KEY", "secret")],
            want: None,
            want_err: "host:port",
        },
        Case {
            name: "missing signing key",
            env: empty.clone(),
            want: None,
            want_err: "MOSS_SIGNING_KEY",
        },
        Case {
            name: "unparsable playback link ttl",
            env: vec![
                ("MOSS_PLAYBACK_LINK_TTL", "long"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_PLAYBACK_LINK_TTL",
        },
        Case {
            name: "negative playback link ttl",
            env: vec![
                ("MOSS_PLAYBACK_LINK_TTL", "-1h"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_PLAYBACK_LINK_TTL",
        },
        Case {
            name: "unparsable session idle",
            env: vec![
                ("MOSS_SESSION_IDLE", "soon"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_SESSION_IDLE",
        },
        Case {
            name: "unparsable session drop",
            env: vec![
                ("MOSS_SESSION_DROP", "later"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_SESSION_DROP",
        },
        Case {
            name: "unparsable auth session ttl",
            env: vec![("MOSS_SESSION_TTL", "long"), ("MOSS_SIGNING_KEY", "secret")],
            want: None,
            want_err: "MOSS_SESSION_TTL",
        },
        Case {
            name: "negative auth session ttl",
            env: vec![("MOSS_SESSION_TTL", "-1h"), ("MOSS_SIGNING_KEY", "secret")],
            want: None,
            want_err: "MOSS_SESSION_TTL",
        },
        Case {
            name: "unparsable auth session max age",
            env: vec![
                ("MOSS_SESSION_MAX_AGE", "long"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_SESSION_MAX_AGE",
        },
        Case {
            name: "negative auth session max age",
            env: vec![
                ("MOSS_SESSION_MAX_AGE", "-1h"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_SESSION_MAX_AGE",
        },
        Case {
            name: "max age shorter than ttl",
            env: vec![
                ("MOSS_SESSION_TTL", "2h"),
                ("MOSS_SESSION_MAX_AGE", "1h"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_SESSION_MAX_AGE must not be shorter",
        },
        Case {
            name: "unparsable cookie secure",
            env: vec![
                ("MOSS_COOKIE_SECURE", "maybe"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_COOKIE_SECURE",
        },
        Case {
            name: "unparsable segment duration",
            env: vec![
                ("MOSS_SEGMENT_DURATION_MS", "soon"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_SEGMENT_DURATION_MS",
        },
        Case {
            name: "unparsable transcode cache size",
            env: vec![
                ("MOSS_TRANSCODE_CACHE_BYTES", "lots"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_TRANSCODE_CACHE_BYTES",
        },
        Case {
            name: "negative transcode cache size",
            env: vec![
                ("MOSS_TRANSCODE_CACHE_BYTES", "-1"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_TRANSCODE_CACHE_BYTES",
        },
        Case {
            name: "unparsable transcode max concurrent",
            env: vec![
                ("MOSS_TRANSCODE_MAX_CONCURRENT", "two"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_TRANSCODE_MAX_CONCURRENT",
        },
        Case {
            name: "negative transcode max concurrent",
            env: vec![
                ("MOSS_TRANSCODE_MAX_CONCURRENT", "-1"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_TRANSCODE_MAX_CONCURRENT",
        },
        Case {
            name: "unparsable task workers",
            env: vec![
                ("MOSS_TASK_WORKERS", "many"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_TASK_WORKERS",
        },
        Case {
            name: "bad task aging threshold",
            env: vec![
                ("MOSS_TASK_AGE_AFTER", "0s"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_TASK_AGE_AFTER",
        },
        Case {
            name: "zero job history age",
            env: vec![("MOSS_JOB_MAX_AGE", "0s"), ("MOSS_SIGNING_KEY", "secret")],
            want: None,
            want_err: "MOSS_JOB_MAX_AGE",
        },
        Case {
            name: "unparsable job log age",
            env: vec![
                ("MOSS_JOB_LOG_MAX_AGE", "week"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_JOB_LOG_MAX_AGE",
        },
        Case {
            name: "negative finished jobs kept",
            env: vec![("MOSS_JOB_KEEP", "-1"), ("MOSS_SIGNING_KEY", "secret")],
            want: None,
            want_err: "MOSS_JOB_KEEP",
        },
        Case {
            name: "tmdb task share over 100 percent",
            env: vec![
                ("MOSS_TMDB_TASK_SHARE", "150"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_TMDB_TASK_SHARE",
        },
        Case {
            name: "negative task tmdb slots",
            env: vec![
                ("MOSS_TASK_TMDB_SLOTS", "-1"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_TASK_TMDB_SLOTS",
        },
        Case {
            name: "unparsable transcode max streams",
            env: vec![
                ("MOSS_TRANSCODE_MAX_STREAMS", "many"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_TRANSCODE_MAX_STREAMS",
        },
        Case {
            name: "negative transcode max streams",
            env: vec![
                ("MOSS_TRANSCODE_MAX_STREAMS", "-1"),
                ("MOSS_SIGNING_KEY", "secret"),
            ],
            want: None,
            want_err: "MOSS_TRANSCODE_MAX_STREAMS",
        },
    ];

    let home = TempDir::new().unwrap();
    for case in cases {
        let env = test_env(&case.env, home.path());
        let result = load_with(&env).and_then(|cfg| cfg.validate().map(|()| cfg));
        match (result, case.want) {
            (Ok(cfg), Some(want)) => assert_eq!(cfg, want, "case {}", case.name),
            (Ok(_), None) => panic!("case {}: got no error, want one", case.name),
            (Err(err), None) => assert!(
                err.message().contains(case.want_err),
                "case {}: error {:?} does not contain {:?}",
                case.name,
                err.message(),
                case.want_err
            ),
            (Err(err), Some(_)) => panic!("case {}: unexpected error {err:?}", case.name),
        }
    }
}

#[test]
fn validate() {
    let valid = Config {
        http_addr: ":8080".into(),
        data_dir: "data".into(),
        db_driver: "sqlite".into(),
        db_dsn: Path::new("data")
            .join("moss.db")
            .to_string_lossy()
            .into_owned(),
        log_level: "info".into(),
        signing_key: Secret::new("secret"),
        ..Config::default()
    };
    valid.validate().expect("valid Config");

    let temp = TempDir::new().unwrap();
    type Mutation = Box<dyn Fn(&mut Config)>;
    let tests: Vec<(&str, Mutation, &str)> = vec![
        (
            "empty listen address",
            Box::new(|c: &mut Config| c.http_addr = String::new()),
            "MOSS_HTTP_ADDR",
        ),
        (
            "negative session idle",
            Box::new(|c: &mut Config| c.session_idle = Duration(-1_000_000_000)),
            "MOSS_SESSION_IDLE",
        ),
        (
            "negative session drop",
            Box::new(|c: &mut Config| c.session_drop = Duration(-1_000_000_000)),
            "MOSS_SESSION_DROP",
        ),
        (
            "negative auth session ttl",
            Box::new(|c: &mut Config| c.auth_session_ttl = Duration(-1_000_000_000)),
            "MOSS_SESSION_TTL",
        ),
        (
            "negative auth session max age",
            Box::new(|c: &mut Config| c.auth_session_max_age = Duration(-1_000_000_000)),
            "MOSS_SESSION_MAX_AGE",
        ),
        (
            "auth max age shorter than ttl",
            Box::new(|c: &mut Config| {
                c.auth_session_ttl = Duration(2 * 3600 * 1_000_000_000);
                c.auth_session_max_age = Duration(3600 * 1_000_000_000);
            }),
            "MOSS_SESSION_MAX_AGE must not be shorter",
        ),
        (
            "session drop shorter than idle",
            Box::new(|c: &mut Config| {
                c.session_idle = Duration(60 * 1_000_000_000);
                c.session_drop = Duration(30 * 1_000_000_000);
            }),
            "MOSS_SESSION_DROP must not be shorter",
        ),
        (
            "listen address without port",
            Box::new(|c: &mut Config| c.http_addr = "localhost".into()),
            "host:port",
        ),
        (
            "empty data dir",
            Box::new(|c: &mut Config| c.data_dir = String::new()),
            "MOSS_DATA_DIR",
        ),
        (
            "web dir missing",
            {
                let missing = temp.path().join("missing").to_string_lossy().into_owned();
                Box::new(move |c: &mut Config| c.web_dir = missing.clone())
            },
            "MOSS_WEB_DIR",
        ),
        (
            "web dir without index.html",
            {
                let dir = temp.path().to_string_lossy().into_owned();
                Box::new(move |c: &mut Config| c.web_dir = dir.clone())
            },
            "index.html",
        ),
        (
            "empty driver",
            Box::new(|c: &mut Config| c.db_driver = String::new()),
            "MOSS_DB_DRIVER",
        ),
        (
            "empty DSN",
            Box::new(|c: &mut Config| c.db_dsn = String::new()),
            "MOSS_DB_DSN",
        ),
        (
            "empty log level",
            Box::new(|c: &mut Config| c.log_level = String::new()),
            "MOSS_LOG_LEVEL",
        ),
        (
            "empty signing key",
            Box::new(|c: &mut Config| c.signing_key = Secret::default()),
            "MOSS_SIGNING_KEY",
        ),
        (
            "negative transcode cache",
            Box::new(|c: &mut Config| c.transcode_cache_bytes = -1),
            "MOSS_TRANSCODE_CACHE_BYTES",
        ),
        (
            "negative max concurrent",
            Box::new(|c: &mut Config| c.transcode_max_concurrent = -1),
            "MOSS_TRANSCODE_MAX_CONCURRENT",
        ),
        (
            "negative task workers",
            Box::new(|c: &mut Config| c.task_workers = -1),
            "MOSS_TASK_WORKERS",
        ),
        (
            "negative max streams",
            Box::new(|c: &mut Config| c.transcode_max_streams = -1),
            "MOSS_TRANSCODE_MAX_STREAMS",
        ),
    ];
    for (name, mutate, want_err) in tests {
        let mut cfg = valid.clone();
        mutate(&mut cfg);
        match cfg.validate() {
            Ok(()) => panic!("{name}: Validate returned Ok"),
            Err(err) => assert!(
                err.message().contains(want_err),
                "{name}: error {:?} does not contain {want_err:?}",
                err.message()
            ),
        }
    }
}

#[test]
fn tmdb_api_key() {
    let home = TempDir::new().unwrap();
    let dir = TempDir::new().unwrap();
    let write = |name: &str, content: &str| -> String {
        let path = dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        path.to_string_lossy().into_owned()
    };

    struct Case {
        name: &'static str,
        env: Box<dyn Fn() -> Vec<(String, String)>>,
        want_key: &'static str,
        want_err: &'static str,
    }

    let cases = vec![
        Case {
            name: "unset is allowed",
            env: Box::new(Vec::new),
            want_key: "",
            want_err: "",
        },
        Case {
            name: "from the environment",
            env: Box::new(|| vec![("MOSS_TMDB_API_KEY".to_string(), "abc123".to_string())]),
            want_key: "abc123",
            want_err: "",
        },
        Case {
            name: "from a file, trailing newline trimmed",
            env: {
                let path = write("tmdb", "abc123\n");
                Box::new(move || vec![("MOSS_TMDB_API_KEY_FILE".to_string(), path.clone())])
            },
            want_key: "abc123",
            want_err: "",
        },
        Case {
            name: "both set",
            env: {
                let path = write("both", "x");
                Box::new(move || {
                    vec![
                        ("MOSS_TMDB_API_KEY".to_string(), "abc123".to_string()),
                        ("MOSS_TMDB_API_KEY_FILE".to_string(), path.clone()),
                    ]
                })
            },
            want_key: "",
            want_err: "not both",
        },
        Case {
            name: "empty file",
            env: {
                let path = write("empty", " \n");
                Box::new(move || vec![("MOSS_TMDB_API_KEY_FILE".to_string(), path.clone())])
            },
            want_key: "",
            want_err: "MOSS_TMDB_API_KEY_FILE",
        },
        Case {
            name: "missing file",
            env: {
                let path = dir.path().join("nope").to_string_lossy().into_owned();
                Box::new(move || vec![("MOSS_TMDB_API_KEY_FILE".to_string(), path.clone())])
            },
            want_key: "",
            want_err: "MOSS_TMDB_API_KEY_FILE",
        },
    ];
    for case in cases {
        let mut vars = (case.env)();
        vars.push(("MOSS_SIGNING_KEY".to_string(), "secret".to_string()));
        let refs: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let env = test_env(&refs, home.path());
        let result = load_with(&env);
        if !case.want_err.is_empty() {
            match result {
                Err(err) => assert!(
                    err.message().contains(case.want_err),
                    "case {}: error {:?} does not contain {:?}",
                    case.name,
                    err.message(),
                    case.want_err
                ),
                Ok(_) => panic!("case {}: expected an error", case.name),
            }
            continue;
        }
        let cfg = result.unwrap_or_else(|e| panic!("case {}: {e}", case.name));
        assert_eq!(
            cfg.tmdb_api_key.reveal(),
            case.want_key,
            "case {}",
            case.name
        );
        assert_eq!(
            cfg.tmdb_api_key.is_set(),
            !case.want_key.is_empty(),
            "case {}",
            case.name
        );
        cfg.validate()
            .unwrap_or_else(|e| panic!("case {}: optional key broke validate: {e}", case.name));
    }
}

#[test]
fn tmdb_local_key() {
    let home = TempDir::new().unwrap();
    let dir = home.path().join(".config");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("moss-tmdb-key");
    std::fs::write(&path, "local-key\n").unwrap();

    let mut env = test_env(
        &[("MOSS_TMDB_API_KEY", ""), ("MOSS_TMDB_API_KEY_FILE", "")],
        home.path(),
    );
    let key = tmdb_secret(&env).unwrap();
    assert_eq!(key.reveal(), "local-key", "local key not loaded");

    env.vars
        .insert("MOSS_TMDB_API_KEY".to_string(), "override".to_string());
    let key = tmdb_secret(&env).unwrap();
    assert_eq!(key.reveal(), "override", "environment key not used");

    env.vars
        .insert("MOSS_TMDB_API_KEY".to_string(), String::new());
    std::fs::write(&path, " \n").unwrap();
    assert!(tmdb_secret(&env).is_err(), "empty local key accepted");
}

#[test]
fn signing_key_from_file() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("signing");
    std::fs::write(&path, "from-file\n").unwrap();
    let env = test_env(
        &[("MOSS_SIGNING_KEY_FILE", path.to_string_lossy().as_ref())],
        dir.path(),
    );
    let cfg = load_with(&env).unwrap();
    cfg.validate().unwrap();
    assert_eq!(cfg.signing_key.reveal(), "from-file");
}

#[test]
fn config_does_not_leak_secrets() {
    let home = TempDir::new().unwrap();
    let env = test_env(
        &[
            ("MOSS_SIGNING_KEY", "signing-key-value"),
            ("MOSS_TMDB_API_KEY", "tmdb-key-value"),
        ],
        home.path(),
    );
    let cfg = load_with(&env).unwrap();
    for out in [format!("{cfg}"), format!("{cfg:?}")] {
        assert!(
            !out.contains("signing-key-value") && !out.contains("tmdb-key-value"),
            "printing the config leaked a secret: {out}"
        );
    }
}

#[test]
fn secret_file_errors_do_not_reveal_contents() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("both");
    std::fs::write(&path, "file-secret-value").unwrap();
    let env = test_env(
        &[
            ("MOSS_TMDB_API_KEY", "env-secret-value"),
            ("MOSS_TMDB_API_KEY_FILE", path.to_string_lossy().as_ref()),
        ],
        dir.path(),
    );
    let err = load_with(&env).expect_err("expected an error");
    assert!(
        !err.message().contains("env-secret-value") && !err.message().contains("file-secret-value"),
        "error leaked a secret: {err:?}"
    );
}

#[test]
fn load_playback_defaults() {
    let home = TempDir::new().unwrap();
    let load = |vars: &[(&str, &str)]| {
        let mut all = vec![("MOSS_SIGNING_KEY", "k")];
        all.extend_from_slice(vars);
        let env = test_env(&all, home.path());
        load_with(&env)
    };

    let cfg = load(&[
        ("MOSS_SUBTITLE_DEFAULT_MODE", "always"),
        ("MOSS_SUBTITLE_DEFAULT_LANGUAGE", "fr"),
        ("MOSS_AUDIO_USE_DEFAULT_TRACK", "false"),
        ("MOSS_RESUME_MIN_PERCENT", "5"),
        ("MOSS_RESUME_MAX_PERCENT", "95"),
    ])
    .unwrap();
    assert_eq!(cfg.subtitle_default_mode, "always");
    assert_eq!(cfg.subtitle_default_language, "fr");
    assert!(!cfg.audio_use_default_track);
    assert_eq!(cfg.resume_min_percent, 5);
    assert_eq!(cfg.resume_max_percent, 95);

    for vars in [
        vec![("MOSS_SUBTITLE_DEFAULT_MODE", "sometimes")],
        vec![("MOSS_AUDIO_USE_DEFAULT_TRACK", "maybe")],
        vec![("MOSS_RESUME_MAX_PERCENT", "0")],
        vec![("MOSS_RESUME_MAX_PERCENT", "101")],
        vec![("MOSS_RESUME_MIN_PERCENT", "-1")],
    ] {
        assert!(
            load(&vars).is_err(),
            "load({vars:?}) accepted an invalid value"
        );
    }
}

#[test]
fn scan_intervals_are_seconds() {
    for (option, want) in [
        ("manual", 0),
        ("15m", 900),
        ("1h", 3600),
        ("6h", 21600),
        ("24h", 86400),
        ("", 0),
    ] {
        assert_eq!(scan_interval_seconds(option), want, "{option:?}");
    }
}

#[test]
fn ffmpeg_comes_from_the_environment() {
    let dir = TempDir::new().unwrap();
    let bin = dir.path().join("ffmpeg");
    std::fs::write(&bin, "#!/bin/sh\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&bin).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&bin, perms).unwrap();
    }
    let path = dir.path().to_string_lossy().into_owned();

    // Unset takes the one on PATH.
    let mut env = test_env(&[("PATH", &path)], dir.path());
    env.vars.remove("MOSS_FFMPEG_PATH");
    assert_eq!(default_ffmpeg(&env), bin.to_string_lossy());

    // Set wins.
    env.vars
        .insert("MOSS_FFMPEG_PATH".to_string(), "/opt/ffmpeg".to_string());
    assert_eq!(default_ffmpeg(&env), "/opt/ffmpeg");

    // Empty turns transcoding off.
    env.vars
        .insert("MOSS_FFMPEG_PATH".to_string(), String::new());
    assert_eq!(default_ffmpeg(&env), "");

    // Nothing on PATH is empty.
    env.vars.remove("MOSS_FFMPEG_PATH");
    let empty_dir = TempDir::new().unwrap();
    env.vars.insert(
        "PATH".to_string(),
        empty_dir.path().to_string_lossy().into_owned(),
    );
    assert_eq!(default_ffmpeg(&env), "");
}
