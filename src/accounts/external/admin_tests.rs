use super::*;
use crate::accounts::external::fetch::FetchError;
use crate::accounts::signin::SignIn;
use crate::mock::oidc::Provider as MockProvider;
use moss_platform::config::publicurl::PublicUrl;
use moss_platform::db::dbtest::{open_test_db, TestDb};

struct Fixture {
    _db: TestDb,
    service: Service,
}

async fn fixture(public_url: Option<&str>) -> Fixture {
    let db = open_test_db().await;
    let signin = Arc::new(SignIn::fixed(
        public_url.map(|u| PublicUrl::parse(u).unwrap()),
        None,
    ));
    db.query("INSERT INTO roles (id, name, created_at) VALUES ('r1', 'Family', 1)")
        .execute(&db)
        .await
        .unwrap();
    let users = Arc::new(crate::accounts::users::Service::new(
        crate::accounts::users::Store::new(db.db().clone()),
    ));
    Fixture {
        service: Service::new(
            db.db().clone(),
            signin,
            users,
            Arc::new(moss_platform::timestamp::Timestamp::now),
        ),
        _db: db,
    }
}

fn input(issuer: &str) -> Input {
    Input {
        label: "Pocket ID".into(),
        issuer: issuer.into(),
        client_id: "moss".into(),
        client_secret: Some(Secret::new("s3cret")),
        allow_http: true,
        ..Input::default()
    }
}

fn field_of(e: Error) -> &'static str {
    match e {
        Error::Invalid { field, .. } => field,
        e => panic!("not a field refusal: {e:?}"),
    }
}

#[tokio::test]
async fn provider_field_refusals() {
    let f = fixture(Some("https://media.example.com")).await;
    let ok = input("https://id.example.com");
    let cases: Vec<(&str, Input)> = vec![
        (
            "label",
            Input {
                label: "".into(),
                ..ok.clone()
            },
        ),
        (
            "label",
            Input {
                label: "x".repeat(41),
                ..ok.clone()
            },
        ),
        (
            "issuer",
            Input {
                issuer: "id.example.com".into(),
                ..ok.clone()
            },
        ),
        (
            "issuer",
            Input {
                issuer: "https://id.example.com/?a=b".into(),
                ..ok.clone()
            },
        ),
        (
            "issuer",
            Input {
                issuer: "https://id.example.com/#x".into(),
                ..ok.clone()
            },
        ),
        (
            "issuer",
            Input {
                issuer: "https://me:pw@id.example.com".into(),
                ..ok.clone()
            },
        ),
        (
            "issuer",
            Input {
                issuer: "ftp://id.example.com".into(),
                ..ok.clone()
            },
        ),
        (
            "issuer",
            Input {
                issuer: format!("https://id.example.com/{}", "a".repeat(2048)),
                ..ok.clone()
            },
        ),
        (
            "issuer",
            Input {
                issuer: "http://id.example.com".into(),
                allow_http: false,
                ..ok.clone()
            },
        ),
        (
            "issuer",
            Input {
                issuer: "http://203.0.113.5".into(),
                ..ok.clone()
            },
        ),
        (
            "issuer",
            Input {
                issuer: "https://169.254.169.254".into(),
                ..ok.clone()
            },
        ),
        (
            "client_id",
            Input {
                client_id: "x".repeat(256),
                ..ok.clone()
            },
        ),
        (
            "scopes",
            Input {
                scopes: Some("profile email".into()),
                ..ok.clone()
            },
        ),
        (
            "scopes",
            Input {
                scopes: Some("openid \"x\"".into()),
                ..ok.clone()
            },
        ),
        (
            "unknown_users",
            Input {
                unknown_users: Some("everyone".into()),
                ..ok.clone()
            },
        ),
        (
            "role_ids",
            Input {
                role_ids: vec!["nope".into()],
                ..ok.clone()
            },
        ),
        (
            "ca_cert",
            Input {
                ca_cert: Some("not a certificate".into()),
                ..ok.clone()
            },
        ),
        (
            "position",
            Input {
                position: Some(-1),
                ..ok.clone()
            },
        ),
        (
            "client_id",
            Input {
                client_id: "".into(),
                enabled: true,
                ..ok.clone()
            },
        ),
    ];
    for (field, case) in cases {
        let got = f.service.create(case.clone()).await.unwrap_err();
        assert_eq!(field_of(got), field, "{case:?}");
    }
    assert!(f.service.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_draft_is_saved_off_and_normalised() {
    let f = fixture(Some("https://media.example.com/kownip/")).await;
    let made = f
        .service
        .create(Input {
            label: "  Pocket ID ".into(),
            scopes: Some("openid  email openid".into()),
            role_ids: vec!["r1".into(), "r1".into()],
            unknown_users: Some("pending".into()),
            ca_cert: Some("  ".into()),
            ..input("https://id.example.com")
        })
        .await
        .unwrap();
    let p = &made.provider;
    assert_eq!(p.label, "Pocket ID");
    assert_eq!(p.scopes, "openid email");
    assert_eq!(p.role_ids, ["r1"]);
    assert_eq!(p.unknown_users, UnknownUsers::Pending);
    assert_eq!(p.ca_cert, None);
    assert!(!p.enabled);
    assert_eq!(
        made.redirect_uri.as_deref(),
        Some(
            format!(
                "https://media.example.com/kownip/auth/external/{}/callback",
                p.id
            )
            .as_str()
        )
    );
    let defaults = f
        .service
        .create(Input {
            label: "Other".into(),
            ..input("https://other.example.com")
        })
        .await
        .unwrap();
    assert_eq!(defaults.provider.scopes, DEFAULT_SCOPES);
    assert_eq!(defaults.provider.unknown_users, UnknownUsers::Refuse);
    assert_eq!(defaults.provider.position, p.position + 1);
}

#[tokio::test]
async fn enable_without_public_url_is_refused() {
    let mock = MockProvider::start("moss", "s3cret").await;
    let f = fixture(None).await;
    let draft = f.service.create(input(&mock.issuer)).await.unwrap();
    assert_eq!(draft.redirect_uri, None);
    let on = Input {
        enabled: true,
        ..input(&mock.issuer)
    };
    assert!(matches!(
        f.service.create(on.clone()).await,
        Err(Error::PublicUrlRequired)
    ));
    assert!(matches!(
        f.service.replace(&draft.provider.id, on).await,
        Err(Error::PublicUrlRequired)
    ));
}

#[tokio::test]
async fn enable_runs_discovery() {
    let mock = MockProvider::start("moss", "s3cret").await;
    let f = fixture(Some("https://media.example.com")).await;
    mock.faults(|x| x.discovery_status = Some(503));
    let on = Input {
        enabled: true,
        ..input(&mock.issuer)
    };
    assert!(matches!(
        f.service.create(on.clone()).await,
        Err(Error::Unreachable(FetchError::HttpStatus(503)))
    ));
    mock.faults(|x| x.discovery_status = None);
    let made = f.service.create(on.clone()).await.unwrap();
    assert!(made.provider.enabled);
    assert_eq!(made.status.error, None);
    assert!(made.status.checked_at.is_some());
    // No secret, and the provider does not take public clients.
    let no_secret = Input {
        client_secret: Some(Secret::default()),
        ..on
    };
    assert_eq!(
        field_of(
            f.service
                .replace(&made.provider.id, no_secret)
                .await
                .unwrap_err()
        ),
        "client_secret"
    );
}

#[tokio::test]
async fn the_test_reports_what_it_found_or_its_class() {
    let mock = MockProvider::start("moss", "s3cret").await;
    let f = fixture(Some("https://media.example.com")).await;
    let made = f.service.create(input(&mock.issuer)).await.unwrap();
    let found = f.service.test(&made.provider.id).await.unwrap();
    assert_eq!(found.issuer, mock.issuer);
    assert_eq!(found.signing_keys, 1);
    mock.faults(|x| x.discovery_issuer = Some("https://evil.example.com".into()));
    assert!(matches!(
        f.service.test(&made.provider.id).await,
        Err(Error::Unreachable(FetchError::IssuerMismatch))
    ));
    assert!(matches!(f.service.test("nope").await, Err(Error::NotFound)));
}

#[tokio::test]
async fn a_left_out_secret_is_kept_on_replace() {
    let f = fixture(Some("https://media.example.com")).await;
    let made = f
        .service
        .create(input("https://id.example.com"))
        .await
        .unwrap();
    let id = made.provider.id;
    f.service
        .replace(
            &id,
            Input {
                client_secret: None,
                label: "Home".into(),
                ..input("https://id.example.com")
            },
        )
        .await
        .unwrap();
    let got = f.service.get(&id).await.unwrap();
    assert_eq!(got.provider.secret.reveal(), "s3cret");
    assert_eq!(got.provider.position, made.provider.position);
}
