//! Client registry tests.

use std::sync::{Arc, Mutex};

use super::*;
use crate::platform::db::dbtest;

struct Harness {
    clients: Clients,
    db: Db,
    clock: Arc<Mutex<Timestamp>>,
    _test_db: dbtest::TestDb,
}

impl Harness {
    async fn new() -> Harness {
        let test_db = dbtest::open_test_db().await;
        let clock = Arc::new(Mutex::new(Timestamp(1_772_600_767_000)));
        let read = Arc::clone(&clock);
        let now: users::Clock = Arc::new(move || *read.lock().expect("clock"));
        Harness {
            clients: Clients::new(test_db.db().clone(), now),
            db: test_db.db().clone(),
            clock,
            _test_db: test_db,
        }
    }

    fn advance_ms(&self, ms: i64) {
        let mut clock = self.clock.lock().expect("clock");
        *clock = Timestamp(clock.0 + ms);
    }

    async fn role(&self, id: &str) {
        self.db
            .query("INSERT INTO roles (id, name, created_at) VALUES (?, ?, ?)")
            .bind(id.to_string())
            .bind(format!("role {id}"))
            .bind(1_i64)
            .execute(&self.db)
            .await
            .expect("insert role");
    }

    async fn count(&self, sql: &str) -> i64 {
        self.db
            .query(sql)
            .fetch_one(&self.db)
            .await
            .expect("count")
            .get("n")
            .expect("n")
    }
}

fn input(name: &str) -> Input {
    Input {
        name: name.to_string(),
        redirect_uris: vec!["https://app.example.com/cb".to_string()],
        ..Input::default()
    }
}

fn with_uri(uri: &str) -> Input {
    Input {
        redirect_uris: vec![uri.to_string()],
        ..input("app")
    }
}

fn field_of(e: ClientError) -> &'static str {
    match e {
        ClientError::Invalid { field, .. } => field,
        other => panic!("want Invalid, got {other:?}"),
    }
}

#[tokio::test]
async fn confidential_create_returns_a_secret_and_stores_only_its_hash() {
    let h = Harness::new().await;
    let (client, secret) = h.clients.create(input("Grafana")).await.expect("create");
    let secret = secret.expect("a secret");
    assert_eq!(secret.secret.len(), 43);
    assert_eq!(secret.info.prefix, secret.secret[..4]);
    assert_eq!(client.id.len(), 32);
    assert_eq!(client.access_token_ttl_s, DEFAULT_ACCESS_TTL_S);
    assert_eq!(client.refresh_token_ttl_s, DEFAULT_REFRESH_TTL_S);
    let rows =
        h.db.query("SELECT secret_hash, prefix FROM oidc_client_secrets")
            .fetch_all(&h.db)
            .await
            .expect("rows");
    assert_eq!(rows.len(), 1);
    let hash: String = rows[0].get("secret_hash").unwrap();
    assert_eq!(hash, users::hash_token(&secret.secret));
    assert_ne!(hash, secret.secret);
    assert_eq!(
        h.count(&format!(
            "SELECT COUNT(*) AS n FROM oidc_client_secrets WHERE prefix = '{}' AND secret_hash = '{}'",
            secret.secret, secret.secret
        ))
        .await,
        0
    );
    let listed = h.clients.list_secrets(&client.id).await.unwrap();
    assert_eq!(listed, vec![secret.info.clone()]);
    assert!(!format!("{secret:?}").contains(&secret.secret));
}

#[tokio::test]
async fn public_create_has_no_secret_and_forces_pkce() {
    let h = Harness::new().await;
    let (client, secret) = h
        .clients
        .create(Input {
            is_public: true,
            require_pkce: false,
            ..input("Phone")
        })
        .await
        .unwrap();
    assert!(secret.is_none());
    assert!(client.is_public && client.require_pkce);
    assert!(h.clients.list_secrets(&client.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn list_get_and_delete() {
    let h = Harness::new().await;
    let (b, _) = h.clients.create(input("Beta")).await.unwrap();
    let (a, _) = h.clients.create(input("Alpha")).await.unwrap();
    let names: Vec<_> = h
        .clients
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(names, ["Alpha", "Beta"]);
    assert_eq!(h.clients.get(&a.id).await.unwrap(), a);
    h.clients.delete(&b.id).await.unwrap();
    assert!(matches!(
        h.clients.get(&b.id).await,
        Err(ClientError::NotFound)
    ));
    assert!(matches!(
        h.clients.delete(&b.id).await,
        Err(ClientError::NotFound)
    ));
    assert_eq!(
        h.count("SELECT COUNT(*) AS n FROM oidc_client_secrets")
            .await,
        1
    );
    h.clients.delete(&a.id).await.unwrap();
    assert_eq!(
        h.count("SELECT COUNT(*) AS n FROM oidc_client_secrets")
            .await,
        0
    );
}

#[tokio::test]
async fn redirect_uri_rules() {
    let h = Harness::new().await;
    for ok in [
        "https://app.example.com/cb",
        "http://localhost:3000/cb",
        "http://dev.localhost/cb",
        "http://127.0.0.1/cb",
        "http://[::1]:8000/cb",
        "com.example.app:/cb",
    ] {
        h.clients
            .create(with_uri(ok))
            .await
            .unwrap_or_else(|e| panic!("{ok}: {e}"));
    }
    for bad in [
        "http://grafana.lan/cb",
        "myapp:/cb",
        "javascript:alert(1)",
        "data:text/html,x",
        "file:///etc/passwd",
        "https://app.example.com/cb#frag",
        "https://user:pw@app.example.com/cb",
        "https://user@app.example.com/cb",
        "not a uri",
        "/relative",
        "",
    ] {
        let e = h.clients.create(with_uri(bad)).await.expect_err(bad);
        assert_eq!(field_of(e), "redirect_uris", "{bad}");
    }
    let long = format!("https://example.com/{}", "a".repeat(2048));
    assert_eq!(
        field_of(h.clients.create(with_uri(&long)).await.unwrap_err()),
        "redirect_uris"
    );
    let open = Input {
        allow_http_redirects: true,
        ..with_uri("http://grafana.lan/cb")
    };
    h.clients.create(open).await.expect("allowed with the flag");
}

#[tokio::test]
async fn uri_list_limits() {
    let h = Harness::new().await;
    let many = |n: usize| -> Vec<String> {
        (0..n)
            .map(|i| format!("https://e.example.com/{i}"))
            .collect()
    };
    let mut ok = input("app");
    ok.redirect_uris = many(MAX_URIS);
    ok.post_logout_redirect_uris = many(MAX_URIS);
    h.clients.create(ok).await.expect("20 is fine");

    let mut too_many = input("app");
    too_many.redirect_uris = many(MAX_URIS + 1);
    assert_eq!(
        field_of(h.clients.create(too_many).await.unwrap_err()),
        "redirect_uris"
    );

    let mut dup = input("app");
    dup.redirect_uris = vec![
        "https://a.example.com/".into(),
        "https://a.example.com/".into(),
    ];
    assert_eq!(
        field_of(h.clients.create(dup).await.unwrap_err()),
        "redirect_uris"
    );

    let mut none = input("app");
    none.redirect_uris.clear();
    assert_eq!(
        field_of(h.clients.create(none).await.unwrap_err()),
        "redirect_uris"
    );

    let mut logout = input("app");
    logout.post_logout_redirect_uris = vec!["http://grafana.lan/".into()];
    assert_eq!(
        field_of(h.clients.create(logout).await.unwrap_err()),
        "post_logout_redirect_uris"
    );
}

#[tokio::test]
async fn name_and_ttl_bounds() {
    let h = Harness::new().await;
    for name in ["", "   ", &"x".repeat(101)] {
        assert_eq!(
            field_of(h.clients.create(input(name)).await.unwrap_err()),
            "name"
        );
    }
    let (c, _) = h.clients.create(input("  padded  ")).await.unwrap();
    assert_eq!(c.name, "padded");

    let ttl = |a: Option<i64>, r: Option<i64>| Input {
        access_token_ttl_s: a,
        refresh_token_ttl_s: r,
        ..input("t")
    };
    for (a, r, field) in [
        (Some(MIN_ACCESS_TTL_S - 1), None, "access_token_ttl_s"),
        (Some(MAX_ACCESS_TTL_S + 1), None, "access_token_ttl_s"),
        (None, Some(MIN_REFRESH_TTL_S - 1), "refresh_token_ttl_s"),
        (None, Some(MAX_REFRESH_TTL_S + 1), "refresh_token_ttl_s"),
    ] {
        assert_eq!(
            field_of(h.clients.create(ttl(a, r)).await.unwrap_err()),
            field
        );
    }
    let (c, _) = h
        .clients
        .create(ttl(Some(MIN_ACCESS_TTL_S), Some(MAX_REFRESH_TTL_S)))
        .await
        .unwrap();
    assert_eq!(c.access_token_ttl_s, MIN_ACCESS_TTL_S);
    assert_eq!(c.refresh_token_ttl_s, MAX_REFRESH_TTL_S);
}

#[tokio::test]
async fn roles_are_checked_deduplicated_and_sorted() {
    let h = Harness::new().await;
    h.role("r-b").await;
    h.role("r-a").await;
    let mut bad = input("app");
    bad.role_ids = vec!["ghost".into()];
    assert_eq!(
        field_of(h.clients.create(bad).await.unwrap_err()),
        "role_ids"
    );
    let mut ok = input("app");
    ok.role_ids = vec!["r-b".into(), "r-a".into(), "r-b".into()];
    let (c, _) = h.clients.create(ok).await.unwrap();
    assert_eq!(c.role_ids, ["r-a", "r-b"]);
    assert_eq!(h.clients.list().await.unwrap()[0].role_ids, ["r-a", "r-b"]);
}

#[tokio::test]
async fn the_last_role_of_a_client_cannot_be_deleted() {
    let h = Harness::new().await;
    let db = h.db.clone();
    let access = crate::accounts::access::Service::new(
        crate::accounts::access::Store::new(db.clone()),
        Arc::new(users::Service::new(users::Store::new(db.clone()))),
    );
    let role = access.create_role("viewers").await.expect("role");
    let mut i = input("app");
    i.role_ids = vec![role.id.clone()];
    let (c, _) = h.clients.create(i).await.unwrap();
    assert_eq!(c.role_ids, std::slice::from_ref(&role.id));
    assert!(matches!(
        access.delete_role(&role.id).await,
        Err(crate::accounts::access::Error::RoleRestrictsClient)
    ));
    assert_eq!(
        h.clients.get(&c.id).await.unwrap().role_ids,
        std::slice::from_ref(&role.id)
    );
    // Once the app lists no role, the role can go.
    h.clients.update(&c.id, input("app")).await.unwrap();
    access.delete_role(&role.id).await.expect("delete role");
}

#[tokio::test]
async fn update_replaces_everything_and_public_drops_secrets() {
    let h = Harness::new().await;
    h.role("r1").await;
    let (c, _) = h.clients.create(input("Old")).await.unwrap();
    h.clients.add_secret(&c.id).await.unwrap();
    assert_eq!(h.clients.list_secrets(&c.id).await.unwrap().len(), 2);
    h.advance_ms(5000);
    let updated = h
        .clients
        .update(
            &c.id,
            Input {
                name: "New".into(),
                redirect_uris: vec!["https://n.example.com/".into()],
                role_ids: vec!["r1".into()],
                skip_consent: true,
                access_token_ttl_s: Some(120),
                ..Input::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.name, "New");
    assert_eq!(updated.role_ids, ["r1"]);
    assert!(updated.skip_consent);
    assert_eq!(updated.access_token_ttl_s, 120);
    assert_eq!(updated.created_at, c.created_at);
    assert!(updated.updated_at > c.updated_at);
    assert_eq!(h.clients.list_secrets(&c.id).await.unwrap().len(), 2);

    let public = h
        .clients
        .update(
            &c.id,
            Input {
                is_public: true,
                ..input("New")
            },
        )
        .await
        .unwrap();
    assert!(public.is_public && public.require_pkce);
    assert!(public.role_ids.is_empty());
    assert!(h.clients.list_secrets(&c.id).await.unwrap().is_empty());

    assert!(matches!(
        h.clients.update("ghost", input("x")).await,
        Err(ClientError::NotFound)
    ));
}

#[tokio::test]
async fn secret_management() {
    let h = Harness::new().await;
    let (c, _) = h.clients.create(input("app")).await.unwrap();
    for _ in 1..MAX_SECRETS {
        h.clients.add_secret(&c.id).await.unwrap();
    }
    assert_eq!(
        h.clients.list_secrets(&c.id).await.unwrap().len(),
        MAX_SECRETS
    );
    assert!(matches!(
        h.clients.add_secret(&c.id).await,
        Err(ClientError::TooManySecrets)
    ));
    let first = h.clients.list_secrets(&c.id).await.unwrap().remove(0);
    h.clients.delete_secret(&c.id, &first.id).await.unwrap();
    assert!(matches!(
        h.clients.delete_secret(&c.id, &first.id).await,
        Err(ClientError::SecretNotFound)
    ));
    h.clients.add_secret(&c.id).await.expect("room again");

    let (p, _) = h
        .clients
        .create(Input {
            is_public: true,
            ..input("pub")
        })
        .await
        .unwrap();
    assert!(matches!(
        h.clients.add_secret(&p.id).await,
        Err(ClientError::PublicClient)
    ));
    assert!(matches!(
        h.clients.add_secret("ghost").await,
        Err(ClientError::NotFound)
    ));
    assert!(matches!(
        h.clients.list_secrets("ghost").await,
        Err(ClientError::NotFound)
    ));
}

#[tokio::test]
async fn check_secret_matches_client_and_secret_and_records_use() {
    let h = Harness::new().await;
    let (a, secret) = h.clients.create(input("a")).await.unwrap();
    let (b, _) = h.clients.create(input("b")).await.unwrap();
    let secret = secret.unwrap().secret;
    assert!(h.clients.list_secrets(&a.id).await.unwrap()[0]
        .last_used_at
        .is_none());

    assert!(!h.clients.check_secret(&b.id, &secret).await.unwrap());
    assert!(!h.clients.check_secret(&a.id, "wrong").await.unwrap());
    assert!(!h.clients.check_secret("ghost", &secret).await.unwrap());
    assert!(h.clients.list_secrets(&a.id).await.unwrap()[0]
        .last_used_at
        .is_none());

    h.advance_ms(1000);
    assert!(h.clients.check_secret(&a.id, &secret).await.unwrap());
    let used = h.clients.list_secrets(&a.id).await.unwrap()[0].last_used_at;
    assert_eq!(used, Some(Timestamp(1_772_600_768_000)));
}
