//! Claims tests.

use super::*;
use moss_platform::timestamp::Timestamp;

fn user() -> users::User {
    users::User {
        id: "u1".into(),
        username: "alice".into(),
        display_name: "Alice A".into(),
        updated_at: Timestamp(1_700_000_123_456),
        email: Some("alice@example.com".into()),
        email_verified: true,
        ..Default::default()
    }
}

fn client(roles: &[&str]) -> Client {
    Client {
        id: "c".into(),
        name: "c".into(),
        redirect_uris: vec![],
        post_logout_redirect_uris: vec![],
        is_public: false,
        require_pkce: false,
        skip_consent: false,
        allow_http_redirects: false,
        access_token_ttl_s: 3600,
        refresh_token_ttl_s: 3600,
        role_ids: roles.iter().map(|s| s.to_string()).collect(),
        created_at: Timestamp(0),
        updated_at: Timestamp(0),
    }
}

fn roles(r: &[&str]) -> Vec<String> {
    r.iter().map(|s| s.to_string()).collect()
}

#[test]
fn parse_list_ignores_unknown_and_repeats_and_keeps_order() {
    assert_eq!(
        Scope::parse_list("email  openid bogus email groups"),
        vec![Scope::Email, Scope::OpenId, Scope::Groups]
    );
    assert!(Scope::parse_list("").is_empty());
    assert_eq!(Scope::Profile.as_str(), "profile");
}

#[test]
fn openid_alone_gives_only_sub() {
    let c = user_claims(&user(), &roles(&["x"]), &[Scope::OpenId]);
    assert_eq!(c.len(), 1);
    assert_eq!(c["sub"], "u1");
}

#[test]
fn profile_email_and_groups_claims() {
    let all = [Scope::OpenId, Scope::Profile, Scope::Email, Scope::Groups];
    let c = user_claims(&user(), &roles(&["zeta", "alpha"]), &all);
    assert_eq!(c["name"], "Alice A");
    assert_eq!(c["preferred_username"], "alice");
    assert_eq!(c["updated_at"], 1_700_000_123);
    assert_eq!(c["email"], "alice@example.com");
    assert_eq!(c["email_verified"], true);
    assert_eq!(c["groups"], serde_json::json!(["alpha", "zeta"]));
    let p = user_claims(&user(), &[], &[Scope::Profile]);
    assert!(!p.contains_key("email") && !p.contains_key("groups"));
}

#[test]
fn email_is_omitted_when_the_user_has_none() {
    let mut u = user();
    u.email = None;
    u.email_verified = false;
    let c = user_claims(&u, &[], &[Scope::Email]);
    assert!(!c.contains_key("email") && !c.contains_key("email_verified"));
}

#[test]
fn allowed_by_roles_and_disabled_state() {
    let u = user();
    assert!(allowed(&client(&[]), &u, &[]));
    assert!(allowed(&client(&["a", "b"]), &u, &roles(&["b", "c"])));
    assert!(!allowed(&client(&["a"]), &u, &roles(&["b"])));
    assert!(!allowed(&client(&["a"]), &u, &[]));
    let mut off = user();
    off.disabled = true;
    assert!(!allowed(&client(&[]), &off, &[]));
}
