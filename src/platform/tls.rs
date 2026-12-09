//! HTTPS on a port of its own (`KOWNIP_SERVER_TLS`): the certificate and its
//! key, read from PEM files at start and read again when they change, and the
//! checks of these settings. moss makes no certificates.

use std::net::IpAddr;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use rustls::crypto::aws_lc_rs;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert, ServerConfig};
use rustls::sign::CertifiedKey;
use rustls::{Error as TlsError, InconsistentKeys};
use serde::Serialize;
use tokio::net::TcpListener;
use x509_parser::extensions::GeneralName;

use crate::admin::settings::service::{BoxFuture, SettingsCheck};
use crate::platform::background::Background;
use crate::platform::config::{Config, Resolved};
use crate::platform::timer::{Timer, When};
use crate::timestamp::Timestamp;

/// Turns HTTPS on.
pub const ON: &str = "KOWNIP_SERVER_TLS";
/// The HTTPS port.
pub const PORT: &str = "KOWNIP_SERVER_TLS_PORT";
/// The certificate file.
pub const CERT: &str = "KOWNIP_SERVER_TLS_CERT";
/// The private key file.
pub const KEY: &str = "KOWNIP_SERVER_TLS_KEY";
/// The HTTPS port when the setting is not set.
pub const DEFAULT_PORT: u16 = 8443;

/// How often the certificate files are read again.
const RELOAD_EVERY: Duration = Duration::from_secs(60);

/// A setting HTTPS cannot work with, and why.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{key}: {reason}")]
pub struct Problem {
    /// The setting.
    pub key: &'static str,
    /// Why, with the file it names.
    pub reason: String,
}

fn problem(key: &'static str, reason: impl Into<String>) -> Problem {
    Problem {
        key,
        reason: reason.into(),
    }
}

/// The settings HTTPS starts with.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// [`ON`].
    pub on: bool,
    /// The plain port's address; HTTPS listens on the same host.
    pub http_addr: String,
    /// [`PORT`].
    pub port: u16,
    /// [`CERT`].
    pub cert: String,
    /// [`KEY`].
    pub key: String,
}

impl Settings {
    /// The settings in `cfg`.
    pub fn of_config(cfg: &Config) -> Settings {
        Settings {
            on: cfg.tls,
            http_addr: cfg.http_addr.clone(),
            port: cfg.tls_port,
            cert: cfg.tls_cert.clone(),
            key: cfg.tls_key.clone(),
        }
    }

    fn of_resolved(resolved: &[Resolved]) -> Settings {
        let value = |key: &str| resolved.iter().find(|r| r.key() == key).map(|r| &r.value);
        let text = |key: &str| value(key).map(|v| v.text().to_string()).unwrap_or_default();
        Settings {
            on: text(ON) == "true",
            http_addr: text("KOWNIP_SERVER_HTTP_ADDR"),
            port: value(PORT)
                .and_then(|v| u16::try_from(v.integer()).ok())
                .unwrap_or(DEFAULT_PORT),
            cert: text(CERT),
            key: text(KEY),
        }
    }

    /// Takes the HTTPS port.
    async fn bind(&self) -> Result<TcpListener, Problem> {
        let (host, http_port) = self.http_addr.rsplit_once(':').unwrap_or_default();
        if self.port != 0 && http_port == self.port.to_string() {
            return Err(problem(
                PORT,
                format!(
                    "{} is the port of KOWNIP_SERVER_HTTP_ADDR; HTTPS needs another port",
                    self.port
                ),
            ));
        }
        let addr = format!("{host}:{}", self.port);
        TcpListener::bind(&addr)
            .await
            .map_err(|e| problem(PORT, format!("cannot listen on {addr}: {e}")))
    }
}

/// What a certificate says about itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Info {
    /// The subject, such as `CN=media.example.com`; empty when it has none.
    pub subject: String,
    /// The host names and IP addresses it is for.
    pub names: Vec<String>,
    /// When it expires.
    pub expires_at: Timestamp,
}

fn read_info(der: &[u8]) -> Option<Info> {
    let (_, cert) = x509_parser::parse_x509_certificate(der).ok()?;
    let names = cert.subject_alternative_name().ok().flatten();
    let names = names.iter().flat_map(|ext| &ext.value.general_names);
    Some(Info {
        subject: cert.subject().to_string(),
        names: names
            .filter_map(|name| match name {
                GeneralName::DNSName(name) => Some(name.to_ascii_lowercase()),
                GeneralName::IPAddress(bytes) => <[u8; 4]>::try_from(*bytes)
                    .map(IpAddr::from)
                    .or_else(|_| <[u8; 16]>::try_from(*bytes).map(IpAddr::from))
                    .ok()
                    .map(|ip| ip.to_string()),
                _ => None,
            })
            .collect(),
        expires_at: Timestamp(cert.validity().not_after.timestamp() * 1000),
    })
}

/// A certificate in use.
#[derive(Debug)]
struct Pair {
    key: Arc<CertifiedKey>,
    info: Info,
    loaded_at: Timestamp,
}

/// Reads a certificate and its key. The errors never quote a file's content.
fn load(cert: &str, key: &str) -> Result<Pair, Problem> {
    let read = |setting: &'static str, path: &str| {
        if path.is_empty() {
            return Err(problem(setting, "is empty; HTTPS needs this file"));
        }
        std::fs::metadata(path)
            .and_then(|meta| match meta.is_file() {
                true => std::fs::read(path),
                false => Err(std::io::Error::other("not a file")),
            })
            .map_err(|e| problem(setting, format!("{path}: {e}")))
    };
    let no_cert = || problem(CERT, format!("{cert}: holds no PEM certificate"));
    let chain = CertificateDer::pem_slice_iter(&read(CERT, cert)?)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| no_cert())?;
    let info = read_info(chain.first().ok_or_else(no_cert)?).ok_or_else(no_cert)?;
    let private = PrivateKeyDer::from_pem_slice(&read(KEY, key)?).map_err(|_| {
        problem(
            KEY,
            format!("{key}: holds no PEM private key without a password"),
        )
    })?;
    let key = CertifiedKey::from_der(chain, private, &aws_lc_rs::default_provider()).map_err(
        |e| match e {
            TlsError::InconsistentKeys(InconsistentKeys::KeyMismatch) => problem(
                KEY,
                format!("{key}: is not the key of the first certificate in {cert}"),
            ),
            e => problem(KEY, format!("{key}: cannot be used: {e}")),
        },
    )?;
    Ok(Pair {
        key: Arc::new(key),
        info,
        loaded_at: Timestamp::now(),
    })
}

/// The certificate HTTPS answers with. [`reload`](Self::reload) replaces it
/// for the next connections; open ones keep theirs.
#[derive(Debug)]
pub struct Certificate {
    cert: String,
    key: String,
    pair: RwLock<Pair>,
    /// Why the files on disk are not in use.
    error: Mutex<Option<String>>,
}

impl Certificate {
    /// Reads the PEM files `cert` and `key`.
    pub async fn open(cert: &str, key: &str) -> Result<Certificate, Problem> {
        let (cert, key) = (cert.to_string(), key.to_string());
        let pair = {
            let (cert, key) = (cert.clone(), key.clone());
            tokio::task::spawn_blocking(move || load(&cert, &key))
                .await
                .map_err(|e| problem(CERT, e.to_string()))??
        };
        Ok(Certificate {
            cert,
            key,
            pair: RwLock::new(pair),
            error: Mutex::new(None),
        })
    }

    /// Reads the files again. A renewal writes them one after the other, so a
    /// pair that does not fit may fit the next time: the old one stays in use,
    /// and the same problem is logged once.
    pub fn reload(&self) {
        let loaded = load(&self.cert, &self.key);
        let mut error = self.error.lock().expect("tls: error lock");
        match loaded {
            Ok(pair) => {
                *error = None;
                let mut current = self.pair.write().expect("tls: certificate lock");
                if pair.key.cert != current.key.cert {
                    tracing::info!(
                        names = %pair.info.names.join(", "),
                        expires_at = %pair.info.expires_at.rfc3339(),
                        "https: the new certificate is in use"
                    );
                    *current = pair;
                }
            }
            Err(e) => {
                let text = e.to_string();
                if error.as_ref() != Some(&text) {
                    tracing::warn!("https: the old certificate stays in use: {text}");
                    *error = Some(text);
                }
            }
        }
    }

    /// What the certificate in use says.
    pub fn info(&self) -> Info {
        let pair = self.pair.read().expect("tls: certificate lock");
        pair.info.clone()
    }

    /// Whether the certificate in use is for `host`, a name in lower case or
    /// an IP address. `*.example.com` covers one more label.
    pub fn covers(&self, host: &str) -> bool {
        let pair = self.pair.read().expect("tls: certificate lock");
        let parent = host.split_once('.').map(|(_, parent)| parent);
        pair.info
            .names
            .iter()
            .any(|name| name == host || (parent.is_some() && name.strip_prefix("*.") == parent))
    }

    /// The TLS settings of a listener that answers with this certificate.
    pub fn server_config(self: &Arc<Self>) -> Result<ServerConfig, TlsError> {
        let provider = Arc::new(aws_lc_rs::default_provider());
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_cert_resolver(Arc::clone(self) as Arc<dyn ResolvesServerCert>);
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(config)
    }
}

impl ResolvesServerCert for Certificate {
    fn resolve(&self, _hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let pair = self.pair.read().expect("tls: certificate lock");
        Some(Arc::clone(&pair.key))
    }
}

/// HTTPS in this process: off until [`start`](Self::start).
#[derive(Debug, Default)]
pub struct Tls {
    running: OnceLock<(u16, Arc<Certificate>)>,
}

/// The answer of `GET /api/v1/admin/server/tls`.
#[derive(Debug, Serialize)]
pub struct Status {
    enabled: bool,
    port: Option<u16>,
    certificate: Option<CertificateStatus>,
    load_error: Option<String>,
}

#[derive(Debug, Serialize)]
struct CertificateStatus {
    #[serde(flatten)]
    info: Info,
    loaded_at: Timestamp,
}

impl Tls {
    /// Opens the HTTPS port and keeps its certificate up to date on
    /// `background`. `None` when HTTPS is off.
    pub async fn start(
        &self,
        settings: &Settings,
        background: &Background,
    ) -> Result<Option<(TcpListener, Arc<Certificate>)>, Problem> {
        if !settings.on {
            return Ok(None);
        }
        let certificate = Arc::new(Certificate::open(&settings.cert, &settings.key).await?);
        let listener = settings.bind().await?;
        let port = listener
            .local_addr()
            .map_err(|e| problem(PORT, e.to_string()))?
            .port();
        let info = certificate.info();
        if info.expires_at.0 <= Timestamp::now().0 {
            tracing::warn!(
                "https: the certificate in {} expired on {}",
                settings.cert,
                info.expires_at.rfc3339()
            );
        }
        let _ = self.running.set((port, Arc::clone(&certificate)));
        let reloaded = Arc::clone(&certificate);
        Timer::new("", When::Every(RELOAD_EVERY))
            .named("https.reload")
            .spawn(background, None, move |_| {
                let certificate = Arc::clone(&reloaded);
                async move {
                    let _ = tokio::task::spawn_blocking(move || certificate.reload()).await;
                }
            });
        Ok(Some((listener, certificate)))
    }

    /// The certificate in use.
    #[cfg(test)]
    pub(crate) fn certificate(&self) -> Option<&Arc<Certificate>> {
        self.running.get().map(|(_, certificate)| certificate)
    }

    /// What HTTPS does now. The setting can differ until the next restart.
    pub fn status(&self) -> Status {
        let Some((port, certificate)) = self.running.get() else {
            return Status {
                enabled: false,
                port: None,
                certificate: None,
                load_error: None,
            };
        };
        let pair = certificate.pair.read().expect("tls: certificate lock");
        Status {
            enabled: true,
            port: Some(*port),
            certificate: Some(CertificateStatus {
                info: pair.info.clone(),
                loaded_at: pair.loaded_at,
            }),
            load_error: certificate.error.lock().expect("tls: error lock").clone(),
        }
    }
}

/// A change that the next start would fail with is refused, so an admin is not
/// locked out by a wrong path.
impl SettingsCheck for Tls {
    fn covers(&self, key: &str) -> bool {
        matches!(key, ON | PORT | CERT | KEY)
    }

    fn check<'a>(
        &'a self,
        resolved: &'a [Resolved],
    ) -> BoxFuture<'a, Result<(), (String, String)>> {
        Box::pin(async move {
            let settings = Settings::of_resolved(resolved);
            if !settings.on {
                return Ok(());
            }
            let checked = async {
                Certificate::open(&settings.cert, &settings.key).await?;
                // The port this process listens on is not free, but its own.
                if self.running.get().map(|(port, _)| *port) != Some(settings.port) {
                    settings.bind().await?;
                }
                Ok(())
            };
            checked
                .await
                .map_err(|e: Problem| (e.key.to_string(), e.reason))
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
