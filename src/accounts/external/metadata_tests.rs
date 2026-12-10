use std::sync::atomic::{AtomicI64, Ordering};

use super::*;
use crate::accounts::external::store::UnknownUsers;
use crate::mock::oidc::Provider as MockProvider;
use crate::platform::secrets::Secret;

pub(crate) fn provider_for(issuer: &str) -> Provider {
    Provider {
        id: "p1".into(),
        label: "Home".into(),
        enabled: true,
        issuer: issuer.into(),
        client_id: "moss".into(),
        secret: Secret::new("s3cret"),
        secret_unreadable: false,
        scopes: "openid profile email".into(),
        unknown_users: UnknownUsers::Refuse,
        allow_http: true,
        ca_cert: None,
        position: 1,
        role_ids: Vec::new(),
        created_at: Timestamp(1),
        updated_at: Timestamp(1),
    }
}

struct Clocked {
    at: Arc<AtomicI64>,
    metadata: Metadata,
}

impl Clocked {
    fn new() -> Clocked {
        let at = Arc::new(AtomicI64::new(1_000_000));
        let read = Arc::clone(&at);
        Clocked {
            metadata: Metadata::new(Arc::new(move || Timestamp(read.load(Ordering::SeqCst)))),
            at,
        }
    }

    fn advance(&self, d: Duration) {
        self.at.fetch_add(d.0 / 1_000_000, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn discovery_and_keys_are_fetched_once_and_kept() {
    let mock = MockProvider::start("moss", "s3cret").await;
    let c = Clocked::new();
    let p = provider_for(&mock.issuer);
    let found = c.metadata.get(&p).await.unwrap();
    assert_eq!(found.issuer, mock.issuer);
    assert_eq!(
        found.token_endpoint.as_str(),
        format!("{}/token", mock.issuer)
    );
    assert_eq!(found.keys.len(), 1);
    // ES256 and RS256 are kept; HS256 and none never are.
    assert_eq!(
        found.algs,
        [
            CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
            CoreJwsSigningAlgorithm::EcdsaP256Sha256
        ]
    );
    c.metadata.get(&p).await.unwrap();
    assert_eq!((mock.hits("discovery"), mock.hits("jwks")), (1, 1));
    let status = c.metadata.status("p1");
    assert_eq!(status.error, None);
    assert!(status.checked_at.is_some());
}

#[tokio::test]
async fn keys_follow_max_age_and_discovery_lasts_a_day() {
    let mock = MockProvider::start("moss", "s3cret").await;
    mock.faults(|f| f.jwks_cache_control = Some("public, max-age=600".into()));
    let c = Clocked::new();
    let p = provider_for(&mock.issuer);
    c.metadata.get(&p).await.unwrap();
    c.advance(Duration(9 * MINUTE.0));
    c.metadata.get(&p).await.unwrap();
    assert_eq!(mock.hits("jwks"), 1);
    c.advance(Duration(2 * MINUTE.0));
    c.metadata.get(&p).await.unwrap();
    assert_eq!((mock.hits("discovery"), mock.hits("jwks")), (1, 2));
    c.advance(DISCOVERY_TTL);
    c.metadata.get(&p).await.unwrap();
    assert_eq!((mock.hits("discovery"), mock.hits("jwks")), (2, 3));
}

#[tokio::test]
async fn discovery_issuer_mismatch_is_refused() {
    let mock = MockProvider::start("moss", "s3cret").await;
    mock.faults(|f| f.discovery_issuer = Some("http://evil.example.com".into()));
    let c = Clocked::new();
    let p = provider_for(&mock.issuer);
    assert_eq!(
        c.metadata.get(&p).await.unwrap_err(),
        FetchError::IssuerMismatch
    );
    assert_eq!(
        c.metadata.status("p1").error,
        Some(FetchError::IssuerMismatch)
    );
}

#[tokio::test]
async fn failed_refresh_keeps_keys() {
    let mock = MockProvider::start("moss", "s3cret").await;
    let c = Clocked::new();
    let p = provider_for(&mock.issuer);
    let first = c.metadata.get(&p).await.unwrap();
    mock.faults(|f| f.discovery_status = Some(500));
    c.advance(DISCOVERY_TTL);
    let kept = c.metadata.get(&p).await.unwrap();
    assert_eq!(kept.keys, first.keys);
    assert_eq!(
        c.metadata.status("p1").error,
        Some(FetchError::HttpStatus(500))
    );
    assert_eq!(
        c.metadata.status("p1").error.unwrap().class(),
        "http_status 500"
    );
    // At most one refresh a minute after a failure.
    c.metadata.get(&p).await.unwrap();
    assert_eq!(mock.hits("discovery"), 2);
    c.advance(RETRY_AFTER);
    mock.faults(|f| f.discovery_status = None);
    c.metadata.get(&p).await.unwrap();
    assert_eq!(mock.hits("discovery"), 3);
    assert_eq!(c.metadata.status("p1").error, None);
}

#[tokio::test]
async fn the_test_reports_this_fetch_not_the_cached_copy() {
    let mock = MockProvider::start("moss", "s3cret").await;
    let c = Clocked::new();
    let p = provider_for(&mock.issuer);
    c.metadata.get(&p).await.unwrap();
    mock.faults(|f| f.discovery_status = Some(404));
    assert_eq!(
        c.metadata.test(&p).await.unwrap_err(),
        FetchError::HttpStatus(404)
    );
    // Sign-ins still use the good copy.
    assert!(c.metadata.get(&p).await.is_ok());
}

#[tokio::test]
async fn unknown_kid_refetches_once() {
    let mock = MockProvider::start("moss", "s3cret").await;
    let c = Clocked::new();
    let p = provider_for(&mock.issuer);
    c.metadata.get(&p).await.unwrap();
    mock.rotate_key("k2");
    let fresh = c.metadata.refetch_keys(&p).await.unwrap();
    assert_eq!(
        fresh.keys[0].key_id().map(|k| k.as_str().to_string()),
        Some("k2".to_string())
    );
    assert!(c.metadata.refetch_keys(&p).await.is_none());
    assert_eq!(mock.hits("jwks"), 2);
    c.advance(RETRY_AFTER);
    assert!(c.metadata.refetch_keys(&p).await.is_some());
    assert_eq!(mock.hits("jwks"), 3);
}

#[tokio::test]
async fn a_changed_issuer_starts_over() {
    let a = MockProvider::start("moss", "s3cret").await;
    let b = MockProvider::start("moss", "s3cret").await;
    let c = Clocked::new();
    c.metadata.get(&provider_for(&a.issuer)).await.unwrap();
    let found = c.metadata.get(&provider_for(&b.issuer)).await.unwrap();
    assert_eq!(found.issuer, b.issuer);
}

#[test]
fn keys_ttl_is_clamped() {
    let ttl = |cc: Option<&str>| {
        let mut headers = http::HeaderMap::new();
        if let Some(cc) = cc {
            headers.insert(http::header::CACHE_CONTROL, cc.parse().unwrap());
        }
        keys_ttl(&headers)
    };
    assert_eq!(ttl(None), DEFAULT_KEYS_TTL);
    assert_eq!(ttl(Some("max-age=1")), MIN_KEYS_TTL);
    assert_eq!(ttl(Some("public, max-age=999999999")), MAX_KEYS_TTL);
    assert_eq!(ttl(Some("max-age=3000")), Duration(3000 * 1_000_000_000));
}

#[test]
fn discovery_url_handles_issuers_with_paths() {
    assert_eq!(
        discovery_url("https://kc.example.com/realms/home"),
        "https://kc.example.com/realms/home/.well-known/openid-configuration"
    );
    assert_eq!(
        discovery_url("https://ak.example.com/application/o/kownip/"),
        "https://ak.example.com/application/o/kownip/.well-known/openid-configuration"
    );
}
