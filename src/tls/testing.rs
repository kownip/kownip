//! A self-made certificate for the tests of the crates that serve HTTPS
//! (behind the `testing` feature).

use std::path::Path;

use rcgen::{CertificateParams, DnType, KeyPair};

/// A self-made certificate in two PEM files.
pub struct TestCert {
    pub cert: String,
    pub key: String,
    pub pem: String,
}

impl TestCert {
    /// Writes `cert.pem` and `key.pem` for `names` in `dir`.
    pub fn write(dir: &Path, names: &[&str]) -> TestCert {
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
