use super::*;
use crate::accounts::external::store::UnknownUsers;
use crate::accounts::external::testkit::{kit, PUBLIC};

#[test]
fn next_must_be_a_kow_route() {
    assert_eq!(clean_next(None), "/");
    assert_eq!(clean_next(Some("/authorize/abc?x=1")), "/authorize/abc?x=1");
    for bad in [
        "https://evil.example.com",
        "//evil.example.com",
        "library",
        "/a\\b",
        "/a#b",
        "/a\nb",
        "",
    ] {
        assert_eq!(clean_next(Some(bad)), "/", "{bad:?}");
    }
    assert_eq!(clean_next(Some(&format!("/{}", "a".repeat(600)))), "/");
}

#[tokio::test]
async fn a_start_builds_a_code_flow_with_pkce_and_a_bound_cookie() {
    let k = kit(UnknownUsers::Refuse).await;
    let started = k.start().await;
    let url = url::Url::parse(&started.redirect_to).unwrap();
    assert!(started
        .redirect_to
        .starts_with(&format!("{}/authorize?", k.mock.issuer)));
    let q: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(q["response_type"], "code");
    assert_eq!(q["client_id"], "moss");
    assert_eq!(
        q["redirect_uri"],
        format!("{PUBLIC}/auth/external/{}/callback", k.provider_id)
    );
    assert_eq!(q["scope"], "openid profile email");
    assert_eq!(q["code_challenge_method"], "S256");
    assert!(q["state"].len() >= 43 && q["nonce"].len() >= 43);
    assert_eq!(k.service.flows().len(), 1);
    let flow = k.service.flows().take(&q["state"]).unwrap();
    assert!(flow.bound_to(&started.binding));
    assert!(!flow.bound_to("other"));
    assert_eq!(
        flow.intent,
        Intent::SignIn {
            next: "/library".into()
        }
    );
    let cookie = k.service.flow_cookie(&started.binding);
    assert!(cookie.contains("Path=/auth/external/"));
    assert!(
        cookie.contains("HttpOnly") && cookie.contains("Secure") && cookie.contains("SameSite=Lax")
    );
    assert!(cookie.contains("Max-Age=600"));
}

#[tokio::test]
async fn a_start_from_another_origin_or_an_off_provider_is_refused() {
    let k = kit(UnknownUsers::Refuse).await;
    for origin in [
        None,
        Some("https://evil.example.com"),
        Some("http://media.example.com"),
    ] {
        assert!(matches!(
            k.service
                .start_sign_in(&k.provider_id, origin, None, None)
                .await,
            Err(Error::PublicUrlMismatch(_))
        ));
    }
    assert!(matches!(
        k.service
            .start_sign_in("nope", Some(PUBLIC), None, None)
            .await,
        Err(Error::NotFound)
    ));
    k.db.query("UPDATE signin_providers SET enabled = ?")
        .bind(false)
        .execute(k.db.db())
        .await
        .unwrap();
    assert!(matches!(
        k.service
            .start_sign_in(&k.provider_id, Some(PUBLIC), None, None)
            .await,
        Err(Error::ProviderOff)
    ));
    assert!(k.service.sign_in_buttons().await.unwrap().is_empty());
}

#[tokio::test]
async fn starts_are_limited_per_address() {
    let k = kit(UnknownUsers::Refuse).await;
    let ip: IpAddr = "192.0.2.7".parse().unwrap();
    for _ in 0..crate::accounts::passkeys::LOGIN_STARTS_PER_WINDOW {
        k.service
            .start_sign_in(&k.provider_id, Some(PUBLIC), Some(ip), None)
            .await
            .unwrap();
    }
    assert!(matches!(
        k.service
            .start_sign_in(&k.provider_id, Some(PUBLIC), Some(ip), None)
            .await,
        Err(Error::RateLimited(_))
    ));
    let other: IpAddr = "192.0.2.8".parse().unwrap();
    k.service
        .start_sign_in(&k.provider_id, Some(PUBLIC), Some(other), None)
        .await
        .unwrap();
}

#[test]
fn the_binding_is_read_from_the_cookie_header() {
    let mut headers = http::HeaderMap::new();
    headers.insert(
        http::header::COOKIE,
        "a=1; moss_signin_flow=xyz; b=2".parse().unwrap(),
    );
    assert_eq!(binding_from(&headers).as_deref(), Some("xyz"));
    headers.insert(http::header::COOKIE, "moss_signin_flow=".parse().unwrap());
    assert_eq!(binding_from(&headers), None);
}

#[tokio::test]
async fn starts_without_a_client_address_are_limited_too() {
    let k = kit(UnknownUsers::Refuse).await;
    for _ in 0..crate::accounts::passkeys::LOGIN_STARTS_PER_WINDOW {
        k.service
            .start_sign_in(&k.provider_id, Some(PUBLIC), None, None)
            .await
            .unwrap();
    }
    assert!(matches!(
        k.service
            .start_sign_in(&k.provider_id, Some(PUBLIC), None, None)
            .await,
        Err(Error::RateLimited(_))
    ));
}

fn flow_from(address: &str, created_at: Timestamp) -> Flow {
    Flow {
        provider_id: "p".into(),
        issuer: "https://id.example.com".into(),
        client_id: "moss".into(),
        provider_updated_at: Timestamp(1),
        binding_hash: [0; 32],
        verifier: "v".into(),
        nonce: "n".into(),
        intent: Intent::SignIn { next: "/".into() },
        created_at,
        address: address.into(),
    }
}

#[test]
fn one_address_keeps_only_so_many_flows_open() {
    let flows = Flows::default();
    let start = Timestamp(1_000_000);
    for n in 0..MAX_FLOWS_PER_ADDRESS {
        let at = Timestamp(start.0 + n as i64);
        flows
            .insert(at, &format!("s{n}"), flow_from("a", at))
            .unwrap();
    }
    let now = Timestamp(start.0 + 60_000);
    match flows.insert(now, "one-more", flow_from("a", now)) {
        // Until the oldest expires: 10 minutes after it started.
        Err(Error::RateLimited(wait)) => {
            assert_eq!(wait, std::time::Duration::from_millis(540_000))
        }
        other => panic!("{other:?}"),
    }
    flows.insert(now, "other", flow_from("b", now)).unwrap();
    // Once the oldest expired, the address may start again.
    let later = start.add(FLOW_TTL);
    flows.insert(later, "again", flow_from("a", later)).unwrap();
}
