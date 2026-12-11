use super::*;
use crate::external::store::UnknownUsers;
use crate::external::testkit::{kit, PUBLIC};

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
    for _ in 0..crate::passkeys::LOGIN_STARTS_PER_WINDOW {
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
