use std::sync::Arc;

use serde_json::{json, Map, Value};

use super::*;
use crate::accounts::external::store::UnknownUsers;
use crate::accounts::external::testkit::{kit, Kit};

fn claims(
    change: impl Fn(&mut Map<String, Value>) + Send + Sync + 'static,
) -> crate::mock::oidc::ClaimsFn {
    Arc::new(change)
}

fn now_s() -> i64 {
    Timestamp::now().0 / 1000
}

async fn refused_with(
    k: &Kit,
    change: impl Fn(&mut Map<String, Value>) + Send + Sync + 'static,
) -> Refusal {
    k.mock.faults(|f| f.claims = Some(claims(change)));
    k.checked("alice-sub", json!({})).await.unwrap_err()
}

#[tokio::test]
async fn a_good_answer_gives_the_outside_account() {
    let k = kit(UnknownUsers::Refuse).await;
    let got = k
        .checked(
            "alice-sub",
            json!({"email": "Alice@Example.com", "email_verified": true, "name": "Alice", "preferred_username": "alice"}),
        )
        .await
        .unwrap();
    assert_eq!(got.account.issuer, k.mock.issuer);
    assert_eq!(got.account.subject, "alice-sub");
    assert_eq!(got.account.email.as_deref(), Some("Alice@Example.com"));
    assert!(got.account.email_verified);
    assert_eq!(got.account.name.as_deref(), Some("Alice"));
    assert_eq!(
        got.intent,
        Intent::SignIn {
            next: "/library".into()
        }
    );
    // Basic auth, because the provider lists it.
    assert_eq!(k.mock.token_auth(), ["basic"]);
    // Everything was in the ID token: no userinfo read.
    assert_eq!(k.mock.hits("userinfo"), 0);
}

#[tokio::test]
async fn post_auth_is_used_when_basic_is_not_listed() {
    let k = kit(UnknownUsers::Refuse).await;
    k.mock
        .faults(|f| f.auth_methods = Some(vec!["client_secret_post".into()]));
    k.service.metadata().forget(&k.provider_id);
    k.checked("alice-sub", json!({"email": "a@example.com", "name": "A"}))
        .await
        .unwrap();
    assert_eq!(k.mock.token_auth(), ["post"]);
}

#[tokio::test]
async fn a_state_works_once() {
    let k = kit(UnknownUsers::Refuse).await;
    let started = k.start().await;
    let params = k.at_provider(&started, "alice-sub", json!({}));
    assert!(k.callback(&started, &params).await.1.is_ok());
    let (kind, again) = k.callback(&started, &params).await;
    assert_eq!(kind, Kind::SignIn);
    assert_eq!(again.unwrap_err(), Refusal::Expired);
    let unknown = Params {
        state: Some("made-up".into()),
        ..params
    };
    assert_eq!(
        k.callback(&started, &unknown).await.1.unwrap_err(),
        Refusal::Expired
    );
}

#[tokio::test]
async fn another_browser_cannot_finish_the_flow() {
    let k = kit(UnknownUsers::Refuse).await;
    let started = k.start().await;
    let params = k.at_provider(&started, "alice-sub", json!({}));
    for binding in [None, Some("someone-else")] {
        let state = params.state.clone();
        let (_, got) = k
            .service
            .check_callback(&k.provider_id, &params, binding)
            .await;
        assert_eq!(got.unwrap_err(), Refusal::Expired);
        // The state is gone even so.
        assert!(k.service.flows().take(state.as_deref().unwrap()).is_none());
    }
}

#[tokio::test]
async fn the_callback_path_must_be_the_flows_provider() {
    let k = kit(UnknownUsers::Refuse).await;
    let started = k.start().await;
    let params = k.at_provider(&started, "alice-sub", json!({}));
    let (_, got) = k
        .service
        .check_callback("other", &params, Some(&started.binding))
        .await;
    assert_eq!(got.unwrap_err(), Refusal::InvalidResponse);
}

#[tokio::test]
async fn the_iss_parameter_is_checked_before_an_error() {
    let k = kit(UnknownUsers::Refuse).await;
    let started = k.start().await;
    let mut params = k.at_provider(&started, "alice-sub", json!({}));
    params.iss = Some("https://evil.example.com".into());
    params.error = Some("access_denied".into());
    assert_eq!(
        k.callback(&started, &params).await.1.unwrap_err(),
        Refusal::InvalidResponse
    );

    // Left out is fine unless the provider says it sends it.
    let started = k.start().await;
    let mut params = k.at_provider(&started, "alice-sub", json!({}));
    params.iss = None;
    assert!(k.callback(&started, &params).await.1.is_ok());
    k.mock.faults(|f| f.iss_parameter_supported = true);
    k.service.metadata().forget(&k.provider_id);
    let started = k.start().await;
    let mut params = k.at_provider(&started, "alice-sub", json!({}));
    params.iss = None;
    assert_eq!(
        k.callback(&started, &params).await.1.unwrap_err(),
        Refusal::InvalidResponse
    );
}

#[tokio::test]
async fn a_cancel_and_a_provider_error() {
    let k = kit(UnknownUsers::Refuse).await;
    for (error, want) in [
        ("access_denied", Refusal::Cancelled),
        ("server_error", Refusal::ProviderError),
    ] {
        let started = k.start().await;
        let mut params = k.at_provider(&started, "alice-sub", json!({}));
        params.code = None;
        params.error = Some(error.into());
        params.error_description = Some("token=abc and more".into());
        assert_eq!(k.callback(&started, &params).await.1.unwrap_err(), want);
    }
    k.mock.faults(|f| f.token_status = Some(500));
    assert_eq!(
        k.checked("alice-sub", json!({})).await.unwrap_err(),
        Refusal::ProviderError
    );
}

#[tokio::test]
async fn a_provider_changed_during_the_flow_ends_it() {
    let k = kit(UnknownUsers::Refuse).await;
    let started = k.start().await;
    let params = k.at_provider(&started, "alice-sub", json!({}));
    k.db.query("UPDATE signin_providers SET updated_at = updated_at + 1")
        .execute(k.db.db())
        .await
        .unwrap();
    assert_eq!(
        k.callback(&started, &params).await.1.unwrap_err(),
        Refusal::ProviderOff
    );
}

#[tokio::test]
async fn wrong_nonce() {
    let k = kit(UnknownUsers::Refuse).await;
    let got = refused_with(&k, |c| {
        c.insert("nonce".into(), json!("another"));
    })
    .await;
    assert_eq!(got, Refusal::InvalidResponse);
    let got = refused_with(&k, |c| {
        c.remove("nonce");
    })
    .await;
    assert_eq!(got, Refusal::InvalidResponse);
}

#[tokio::test]
async fn wrong_issuer() {
    let k = kit(UnknownUsers::Refuse).await;
    let got = refused_with(&k, |c| {
        c.insert("iss".into(), json!("https://evil.example.com"));
    })
    .await;
    assert_eq!(got, Refusal::InvalidResponse);
}

#[tokio::test]
async fn expired_token() {
    let k = kit(UnknownUsers::Refuse).await;
    let got = refused_with(&k, |c| {
        c.insert("exp".into(), json!(now_s() - 120));
    })
    .await;
    assert_eq!(got, Refusal::InvalidResponse);
    // Inside the leeway still works.
    k.mock.faults(|f| {
        f.claims = Some(claims(|c| {
            c.insert("exp".into(), json!(now_s() - 30));
        }))
    });
    assert!(k.checked("alice-sub", json!({})).await.is_ok());
}

#[tokio::test]
async fn audience_and_azp() {
    let k = kit(UnknownUsers::Refuse).await;
    let got = refused_with(&k, |c| {
        c.insert("aud".into(), json!("another-client"));
    })
    .await;
    assert_eq!(got, Refusal::InvalidResponse);
    let got = refused_with(&k, |c| {
        c.insert("aud".into(), json!(["moss", "another-client"]));
        c.insert("azp".into(), json!("another-client"));
    })
    .await;
    assert_eq!(got, Refusal::InvalidResponse);
}

#[tokio::test]
async fn issue_times_out_of_range() {
    let k = kit(UnknownUsers::Refuse).await;
    let got = refused_with(&k, |c| {
        c.insert("iat".into(), json!(now_s() + 600));
    })
    .await;
    assert_eq!(got, Refusal::InvalidResponse);
    let got = refused_with(&k, |c| {
        c.insert("iat".into(), json!(now_s() - 3600));
    })
    .await;
    assert_eq!(got, Refusal::InvalidResponse);
}

#[tokio::test]
async fn subject_length() {
    let k = kit(UnknownUsers::Refuse).await;
    let got = refused_with(&k, |c| {
        c.insert("sub".into(), json!("x".repeat(256)));
    })
    .await;
    assert_eq!(got, Refusal::InvalidResponse);
}

#[tokio::test]
async fn unsigned_hmac_and_foreign_signatures_are_refused() {
    let k = kit(UnknownUsers::Refuse).await;
    for alg in ["none", "HS256"] {
        k.mock.faults(|f| f.alg = Some(alg));
        assert_eq!(
            k.checked("alice-sub", json!({})).await.unwrap_err(),
            Refusal::InvalidResponse,
            "{alg}"
        );
    }
    k.mock.faults(|f| {
        f.alg = None;
        f.foreign_key = true;
    });
    assert_eq!(
        k.checked("alice-sub", json!({})).await.unwrap_err(),
        Refusal::InvalidResponse
    );
    k.mock.faults(|f| {
        f.foreign_key = false;
        f.duplicate_kid = true;
    });
    k.service.metadata().forget(&k.provider_id);
    assert_eq!(
        k.checked("alice-sub", json!({})).await.unwrap_err(),
        Refusal::InvalidResponse
    );
}

#[tokio::test]
async fn a_rotated_key_is_fetched_once() {
    let k = kit(UnknownUsers::Refuse).await;
    k.checked("alice-sub", json!({})).await.unwrap();
    let before = k.mock.hits("jwks");
    k.mock.rotate_key("key-2");
    k.checked("alice-sub", json!({})).await.unwrap();
    assert_eq!(k.mock.hits("jwks"), before + 1);
    // An unknown kid does not fetch again within the minute.
    k.mock.faults(|f| f.kid = Some("key-3".into()));
    assert_eq!(
        k.checked("alice-sub", json!({})).await.unwrap_err(),
        Refusal::InvalidResponse
    );
    assert_eq!(k.mock.hits("jwks"), before + 1);
}

#[tokio::test]
async fn userinfo_fills_what_the_id_token_lacks_for_the_same_sub_only() {
    let k = kit(UnknownUsers::Refuse).await;
    k.mock.faults(|f| {
        f.userinfo = Some(json!({"sub": "alice-sub", "email": "a@example.com", "email_verified": true, "name": "Alice"}))
    });
    let got = k.checked("alice-sub", json!({})).await.unwrap();
    assert_eq!(got.account.email.as_deref(), Some("a@example.com"));
    assert!(got.account.email_verified);
    assert_eq!(got.account.name.as_deref(), Some("Alice"));
    k.mock
        .faults(|f| f.userinfo = Some(json!({"sub": "mallory", "email": "m@example.com"})));
    let got = k.checked("alice-sub", json!({})).await.unwrap();
    assert_eq!(got.account.email, None);
    assert_eq!(got.account.subject, "alice-sub");
}

#[derive(Clone, Default)]
struct Lines(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Lines {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// What the sign-in logs while a provider fails: its error text is
/// scrubbed, and no line carries the code, the client secret or the
/// browser binding. The test runs on one thread, so the capture sees the
/// whole flow.
#[tokio::test]
async fn token_error_log_is_scrubbed() {
    let k = kit(UnknownUsers::Refuse).await;
    let lines = Lines::default();
    let writer = lines.clone();
    let _guard = crate::platform::testlog::capture(
        tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(move || writer.clone())
            .finish(),
    );

    let started = k.start().await;
    let mut params = k.at_provider(&started, "alice-sub", json!({}));
    let code = params.code.take().unwrap();
    params.error = Some("server_error".into());
    params.error_description = Some(
        "failed: token=t0kenVALUE -----BEGIN PRIVATE KEY-----\nk3yVALUE\n-----END PRIVATE KEY-----"
            .into(),
    );
    k.callback(&started, &params).await.1.unwrap_err();

    k.mock.faults(|f| f.token_status = Some(500));
    let started = k.start().await;
    let params = k.at_provider(&started, "alice-sub", json!({}));
    let code_2 = params.code.clone().unwrap();
    assert_eq!(
        k.callback(&started, &params).await.1.unwrap_err(),
        Refusal::ProviderError
    );

    let text = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
    assert!(
        text.contains("sign-in provider answered an error"),
        "{text}"
    );
    assert!(
        text.contains("the token endpoint refused the code"),
        "{text}"
    );
    for secret in [
        "t0kenVALUE",
        "k3yVALUE",
        "s3cret",
        code.as_str(),
        code_2.as_str(),
        started.binding.as_str(),
    ] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
}
