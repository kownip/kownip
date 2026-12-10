use super::*;

fn p(s: &str) -> PublicUrl {
    PublicUrl::parse(s).unwrap()
}

#[test]
fn plain_https_domain() {
    let u = p("https://media.example.com");
    assert_eq!(u.as_str(), "https://media.example.com");
    assert_eq!(u.rp_id(), Some("media.example.com"));
    assert_eq!(u.origin(), "https://media.example.com");
    assert_eq!(
        u.features(),
        Features {
            passkeys: true,
            oidc_provider: true
        }
    );
}

#[test]
fn normalizes_case_and_slash() {
    assert_eq!(
        p("https://Media.Example.com/").as_str(),
        "https://media.example.com"
    );
}

#[test]
fn port_and_path() {
    let u = p("https://example.com:8443/kownip/");
    assert_eq!(u.as_str(), "https://example.com:8443/kownip");
    assert_eq!(u.origin(), "https://example.com:8443");
    assert_eq!(u.rp_id(), Some("example.com"));
    assert_eq!(u.issuer(), "https://example.com:8443/kownip");
    assert!(u.features().passkeys && u.features().oidc_provider);
}

#[test]
fn feature_table() {
    // (url, rp_id set, secure, passkeys, oidc)
    let cases = [
        ("http://192.168.1.10:8080", false, false, false, false),
        ("http://media.lan", true, false, false, false),
        ("http://localhost:5174", true, true, true, true),
        ("http://app.localhost", true, true, true, true),
        ("http://127.0.0.1:8080", false, true, false, true),
        ("http://[::1]:8080", false, true, false, true),
        ("https://10.0.0.5", false, true, false, true),
    ];
    for (raw, rp, secure, passkeys, oidc) in cases {
        let u = p(raw);
        assert_eq!(u.rp_id().is_some(), rp, "{raw} rp_id");
        assert_eq!(u.is_secure_context(), secure, "{raw} secure");
        assert_eq!(u.features().passkeys, passkeys, "{raw} passkeys");
        assert_eq!(u.features().oidc_provider, oidc, "{raw} oidc");
    }
}

#[test]
fn refusals() {
    assert!(matches!(PublicUrl::parse(""), Err(Error::Invalid(_))));
    assert!(matches!(
        PublicUrl::parse("media.example.com"),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        PublicUrl::parse("ftp://x.com"),
        Err(Error::Scheme(_))
    ));
    assert_eq!(
        PublicUrl::parse("https://user:pw@x.com"),
        Err(Error::UserInfo)
    );
    assert_eq!(PublicUrl::parse("https://x.com/?a=1"), Err(Error::Query));
    assert_eq!(PublicUrl::parse("https://x.com/#f"), Err(Error::Query));
}

#[test]
fn no_url_means_no_features() {
    assert_eq!(Features::of(None), Features::default());
}
