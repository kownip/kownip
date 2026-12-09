use std::path::Path;

use rcgen::{CertificateParams, DnType, KeyPair};
use tempfile::TempDir;

use super::*;
use crate::platform::testlog;

/// A self-made certificate in two PEM files.
pub(crate) struct TestCert {
    pub(crate) cert: String,
    pub(crate) key: String,
    pub(crate) pem: String,
}

impl TestCert {
    /// Writes `cert.pem` and `key.pem` for `names` in `dir`.
    pub(crate) fn write(dir: &Path, names: &[&str]) -> TestCert {
        let names: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        let mut params = CertificateParams::new(names).expect("names");
        params.distinguished_name = rcgen::DistinguishedName::new();
        params
            .distinguished_name
            .push(DnType::CommonName, "kownip test");
        params.not_after = rcgen::date_time_ymd(2100, 1, 2);
        let key = KeyPair::generate().expect("key");
        let der = params
            .self_signed(&key)
            .expect("certificate")
            .der()
            .to_vec();
        let chain = pem("CERTIFICATE", &der);
        let file = |name: &str, text: &str| {
            let path = dir.join(name);
            std::fs::write(&path, text).expect("write");
            path.to_string_lossy().into_owned()
        };
        TestCert {
            cert: file("cert.pem", &chain),
            key: file("key.pem", &pem("PRIVATE KEY", &key.serialize_der())),
            pem: chain,
        }
    }
}

fn pem(label: &str, der: &[u8]) -> String {
    use base64::Engine as _;
    let text = base64::engine::general_purpose::STANDARD.encode(der);
    let lines: Vec<&str> = text
        .as_bytes()
        .chunks(64)
        .map(|line| std::str::from_utf8(line).expect("base64"))
        .collect();
    format!(
        "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
        lines.join("\n")
    )
}

fn settings(files: &TestCert) -> Settings {
    Settings {
        on: true,
        http_addr: "127.0.0.1:0".into(),
        port: 0,
        cert: files.cert.clone(),
        key: files.key.clone(),
    }
}

#[tokio::test]
async fn a_certificate_says_what_it_is_for() {
    let dir = TempDir::new().unwrap();
    let names = ["Media.test", "*.home.test", "192.0.2.7", "2001:db8::7"];
    let files = TestCert::write(dir.path(), &names);
    let certificate = Certificate::open(&files.cert, &files.key).await.unwrap();
    let info = certificate.info();
    assert_eq!(info.subject, "CN=kownip test");
    assert_eq!(
        info.names,
        ["media.test", "*.home.test", "192.0.2.7", "2001:db8::7"]
    );
    assert_eq!(info.expires_at.rfc3339(), "2100-01-02T00:00:00Z");
    for host in ["media.test", "tv.home.test", "192.0.2.7", "2001:db8::7"] {
        assert!(certificate.covers(host), "{host}");
    }
    for host in [
        "test",
        "home.test",
        "a.tv.home.test",
        "x.media.test",
        "",
        ".",
    ] {
        assert!(!certificate.covers(host), "{host}");
    }
}

/// Each error names the setting and the file, and quotes nothing of the files.
#[tokio::test]
async fn files_that_cannot_be_used_are_named() {
    let (a, b) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let files = TestCert::write(a.path(), &["media.test"]);
    let other = TestCert::write(b.path(), &["media.test"]);
    let write = |name: &str, text: &str| {
        let path = a.path().join(name);
        std::fs::write(&path, text).unwrap();
        path.to_string_lossy().into_owned()
    };
    let folder = a.path().to_string_lossy().into_owned();
    let missing = a.path().join("none.pem").to_string_lossy().into_owned();
    let text = write("text.pem", "top secret");
    let broken = write(
        "broken.pem",
        "-----BEGIN PRIVATE KEY-----\ntop!secret\n-----END PRIVATE KEY-----\n",
    );
    let locked = write(
        "locked.pem",
        "-----BEGIN ENCRYPTED PRIVATE KEY-----\nc2VjcmV0\n-----END ENCRYPTED PRIVATE KEY-----\n",
    );
    let no_key = "holds no PEM private key without a password";
    let mismatch = format!("is not the key of the first certificate in {}", files.cert);
    for (cert, key, blamed, why) in [
        ("", files.key.as_str(), CERT, "is empty"),
        (&files.cert, "", KEY, "is empty"),
        (&missing, &files.key, CERT, "No such file"),
        (&files.cert, &missing, KEY, "No such file"),
        (&folder, &files.key, CERT, "not a file"),
        (&text, &files.key, CERT, "holds no PEM certificate"),
        (&files.key, &files.key, CERT, "holds no PEM certificate"),
        (&files.cert, &text, KEY, no_key),
        (&files.cert, &broken, KEY, no_key),
        (&files.cert, &locked, KEY, no_key),
        (&files.cert, &other.key, KEY, &mismatch),
    ] {
        let error = Certificate::open(cert, key).await.expect_err(why);
        assert_eq!(error.key, blamed, "{error}");
        assert!(error.reason.contains(why), "{error}");
        let path = if blamed == CERT { cert } else { key };
        assert!(error.reason.contains(path), "{error}");
        assert!(!error.reason.contains("secret"), "{error}");
    }
}

#[tokio::test]
async fn the_port_must_be_free_and_not_the_http_port() {
    let dir = TempDir::new().unwrap();
    let files = TestCert::write(dir.path(), &["media.test"]);
    let background = Background::new();
    let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = taken.local_addr().unwrap().port();

    let mut busy = settings(&files);
    busy.port = port;
    let error = Tls::default().start(&busy, &background).await.unwrap_err();
    assert_eq!(error.key, PORT);
    let want = format!("cannot listen on 127.0.0.1:{port}: ");
    assert!(error.reason.starts_with(&want), "{error}");

    let mut same = busy.clone();
    same.http_addr = format!("127.0.0.1:{port}");
    let error = Tls::default().start(&same, &background).await.unwrap_err();
    assert_eq!(error.key, PORT);
    let want = format!("{port} is the port of KOWNIP_SERVER_HTTP_ADDR");
    assert!(error.reason.starts_with(&want), "{error}");

    let off = Settings::default();
    assert!(Tls::default()
        .start(&off, &background)
        .await
        .unwrap()
        .is_none());
}

#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Lines {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A renewal replaces the certificate and then the key. Between the two the
/// old pair stays, and the problem is logged once.
#[tokio::test]
async fn a_renewal_is_used_when_both_files_fit() {
    let (live, new) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let files = TestCert::write(live.path(), &["old.test"]);
    let renewed = TestCert::write(new.path(), &["new.test"]);
    let certificate = Certificate::open(&files.cert, &files.key).await.unwrap();
    let error = || certificate.error.lock().unwrap().clone();
    let lines = Lines::default();
    let writer = lines.clone();
    let _guard = testlog::capture(
        tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish(),
    );
    let logged = |text: &str| {
        let lines = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
        lines.matches(text).count()
    };

    certificate.reload();
    assert_eq!(logged("https"), 0, "the same files are no news");

    // As certbot does it: the path is a link, and the link moves.
    std::fs::remove_file(&files.cert).unwrap();
    std::os::unix::fs::symlink(&renewed.cert, &files.cert).unwrap();
    for _ in 0..3 {
        certificate.reload();
        assert_eq!(certificate.info().names, ["old.test"]);
        assert!(error().is_some_and(|text| text.starts_with(KEY)));
    }
    assert_eq!(logged("the old certificate stays in use"), 1);

    std::fs::remove_file(&files.key).unwrap();
    std::os::unix::fs::symlink(&renewed.key, &files.key).unwrap();
    certificate.reload();
    assert_eq!(certificate.info().names, ["new.test"]);
    assert_eq!(error(), None);
    assert_eq!(logged("the new certificate is in use"), 1);

    std::fs::remove_file(&files.cert).unwrap();
    certificate.reload();
    assert_eq!(certificate.info().names, ["new.test"]);
    assert_eq!(logged("the old certificate stays in use"), 2);
}

/// The running server reads the files on its own, until its background work
/// ends.
#[tokio::test]
async fn the_background_work_reads_the_files_again() {
    let dir = TempDir::new().unwrap();
    let files = TestCert::write(dir.path(), &["old.test"]);
    let background = Background::new();
    let tls = Tls::default();
    let started = tls.start(&settings(&files), &background).await.unwrap();
    let (_listener, certificate) = started.unwrap();
    tokio::time::pause();
    TestCert::write(dir.path(), &["new.test"]);
    tokio::time::timeout(RELOAD_EVERY * 2, async {
        while certificate.info().names != ["new.test"] {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
    .await
    .expect("the new certificate");
    assert_eq!(
        background.close(Duration::from_secs(1)).await,
        Vec::<String>::new()
    );
}
