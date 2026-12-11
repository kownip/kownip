use super::*;

fn p(s: &str) -> PublicUrl {
    PublicUrl::parse(s).unwrap()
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
