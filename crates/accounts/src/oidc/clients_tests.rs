//! Client registry tests.

use std::sync::{Arc, Mutex};

use super::*;
use moss_platform::db::dbtest;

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
