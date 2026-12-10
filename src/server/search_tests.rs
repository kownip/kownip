//! The `internal/server/search_test.go` tests, ported: online search through
//! the real server against the TMDB stand-in, admin search, and the user
//! settings registry in the in-app search.

use std::sync::Arc;

use http::Method;
use serde_json::Value;

use moss_accounts::access;
use moss_accounts::auth;
use moss_accounts::preferences;
use moss_accounts::users;
use moss_admin::adminsearch;
use moss_catalog::Store;
use moss_platform::config;
use moss_platform::db::dbtest;
use moss_platform::metrics::Registry;
use moss_platform::registry;
use moss_search::{Online, OnlineProvider, OnlineResult};

use super::tests::{from_deps, TestServer};
use super::Deps;

/// The user settings registry as search entries, as `internal/server`'s
/// `userSettingEntries` built them.
fn user_setting_entries() -> Vec<registry::Entry> {
    preferences::REGISTRY
        .iter()
        .map(|s| registry::Entry {
            kind: "setting".to_string(),
            name: s.name.to_string(),
            label: s.label.to_string(),
            description: s.description.to_string(),
            page: s.page.to_string(),
        })
        .collect()
}

/// The admin settings registry as search entries.
fn admin_setting_entries() -> Vec<registry::Entry> {
    config::settings::settings()
        .into_iter()
        .map(|s| registry::Entry {
            kind: "setting".to_string(),
            name: s.name,
            label: s.label,
            description: s.description,
            page: s.page,
        })
        .collect()
}

/// A server with a search index, the admin search box, and an online search
/// over `providers` when they are given (an empty list serves the route with no
/// provider configured), as the app composition mounts them.
async fn search_server(providers: Option<Vec<Arc<dyn OnlineProvider>>>) -> TestServer {
    let db = dbtest::open_test_db().await;
    let users = Arc::new(users::Service::new(users::Store::new(db.db().clone())));
    let access_service = Arc::new(access::Service::new(
        access::Store::new(db.db().clone()),
        Arc::clone(&users),
    ));
    let auth_service = Arc::new(auth::Service::new(
        Arc::clone(&users),
        auth::Config::new(
            config::DEFAULT_AUTH_SESSION_TTL,
            config::DEFAULT_AUTH_SESSION_MAX_AGE,
            false,
        ),
    ));
    let prefs = Arc::new(preferences::Handler::new(preferences::Store::new(
        db.db().clone(),
        None,
    )));
    let mut catalog = Store::new(db.db().clone());
    let index = Arc::new(moss_search::Index::new(db.db().clone()));
    index.ensure_schema().await.expect("search schema");
    catalog.set_indexer(Some(Arc::clone(&index) as Arc<dyn moss_catalog::Indexer>));
    let store = Arc::new(catalog);
    let scheduler = Arc::new(moss_platform::tasks::Scheduler::new(
        Arc::new(moss_platform::tasks::Store::new(db.db().clone())),
        moss_platform::tasks::Options::default(),
    ));
    moss_search::tasks::register(&scheduler, &index).expect("register reindex");
    let access_trait = Arc::clone(&access_service) as Arc<dyn moss_platform::identity::Access>;
    let mut handler = moss_search::Handler::new(Arc::clone(&index))
        .with_access(Some(Arc::clone(&access_trait)))
        .with_titles(Arc::clone(&store) as Arc<dyn moss_search::Titles>)
        .with_settings(user_setting_entries())
        .with_admin_settings(admin_setting_entries());
    if let Some(providers) = providers {
        let online = Arc::new(Online::new(
            Arc::clone(&index),
            Arc::clone(&store) as Arc<dyn moss_search::OnlineStore>,
            providers,
            None,
        ));
        handler = handler.with_online(online);
    }
    let admin = adminsearch::Handler::new(moss_admin::adminsearch::Sources {
        settings: admin_setting_entries(),
        pages: adminsearch::pages(),
        files: Some(Arc::new({
            let store = Arc::clone(&store);
            move |query: &str, limit: i64| {
                let store = Arc::clone(&store);
                let query = query.to_string();
                Box::pin(async move {
                    let matches = store
                        .search_files(&query, limit)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(matches
                        .into_iter()
                        .map(|m| adminsearch::File {
                            id: m.id,
                            library_id: m.library_id,
                            library_name: m.library_name,
                            path: m.rel_path,
                            owner_kind: m.owner_kind,
                            owner_id: m.owner_id,
                            removed: m.removed,
                        })
                        .collect())
                })
                    as adminsearch::BoxFuture<'_, Result<Vec<adminsearch::File>, String>>
            }
        })),
        users: Some(Arc::new({
            let users = Arc::clone(&users);
            move || {
                let users = Arc::clone(&users);
                Box::pin(async move {
                    let list = users.list().await.map_err(|e| e.to_string())?;
                    Ok(list
                        .into_iter()
                        .map(|u| adminsearch::User {
                            id: u.id,
                            username: u.username,
                            display_name: u.display_name,
                            is_admin: u.is_admin,
                            disabled: u.disabled,
                        })
                        .collect())
                })
                    as adminsearch::BoxFuture<'static, Result<Vec<adminsearch::User>, String>>
            }
        })),
        roles: Some(Arc::new({
            let access = Arc::clone(&access_service);
            move || {
                let access = Arc::clone(&access);
                Box::pin(async move {
                    let list = access.list_roles().await.map_err(|e| e.to_string())?;
                    Ok(list
                        .into_iter()
                        .map(|r| adminsearch::Role {
                            id: r.id,
                            name: r.name,
                        })
                        .collect())
                })
                    as adminsearch::BoxFuture<'static, Result<Vec<adminsearch::Role>, String>>
            }
        })),
        jobs: None,
        library_name: Some(Arc::new({
            let store = Arc::clone(&store);
            move |id: &str| {
                let store = Arc::clone(&store);
                let id = id.to_string();
                Box::pin(async move {
                    match store.get_library(&id).await {
                        Ok(library) => library.name,
                        Err(_) => String::new(),
                    }
                }) as adminsearch::BoxFuture<'_, String>
            }
        })),
    });
    let passkeys_service = Arc::new(moss_accounts::passkeys::Service::new(
        db.db().clone(),
        Arc::clone(&users),
        Arc::new(moss_accounts::signin::SignIn::fixed(None, None)),
        Arc::new(moss_platform::timestamp::Timestamp::now),
    ));
    let login_codes_service = Arc::new(moss_accounts::logincodes::Service::new(
        db.db().clone(),
        Arc::clone(&users),
        Arc::new(moss_platform::timestamp::Timestamp::now),
    ));
    let deps = Deps {
        passkeys: passkeys_service,
        login_codes: login_codes_service,
        signin: Arc::new(moss_accounts::signin::SignIn::fixed(None, None)),
        oidc_clients: Arc::new(moss_accounts::oidc::clients::Clients::new(
            db.db().clone(),
            Arc::new(moss_platform::timestamp::Timestamp::now),
        )),
        external: Arc::new(moss_accounts::external::Service::new(
            db.db().clone(),
            Arc::new(moss_accounts::signin::SignIn::fixed(None, None)),
            Arc::clone(&users),
            Arc::new(moss_platform::timestamp::Timestamp::now),
        )),
        db: db.db().clone(),
        users: Arc::clone(&users),
        auth: auth_service,
        preferences: prefs,
        catalog: Some(Arc::clone(&store)),
        still_fetcher: None,
        scheduler: Some(Arc::clone(&scheduler)),
        metadata: None,
        search: Some(Arc::new(handler)),
        admin_search: Some(Arc::new(admin)),
        reindex: Some(Arc::new(crate::app::starters::Reindex(Arc::new(
            moss_search::Starter::new(scheduler),
        )))),
        strm: None,
        playback: None,
        progress: None,
        activity: None,
        video: None,
        downloads: None,
        exports: None,
        access: Some(access_service),
        data_dir: String::new(),
        web_dir: String::new(),
        server_name: Arc::new(String::new) as Arc<dyn Fn() -> String + Send + Sync>,
        started_at: moss_platform::timestamp::Timestamp::now(),
        metadata_providers: Arc::new(Vec::new),
        memory: None,
        settings: None,
        metrics_history: None,
        fs: false,
        schedules: None,
        hardware_source: None,
        streams_source: None,
        streams_positions: None,
        useradmin: false,
        lounges: None,
        accessadmin: false,
        libraries_busy: None,
        libraries_invalidator: None,
        library_scan_schedule: None,
        diagnostics: None,
        segments: None,
        attributions: Vec::new(),
        download_clients_changed: None,
        fast_start: None,
        requests: None,
        usenet_health: None,
        poll_waker: moss_acquisition::poll::PollWaker::default(),
        background: moss_platform::background::Background::new(),
        issues: None,
        version: "test".to_string(),
        metrics: Arc::new(Registry::new()),
        tls: Arc::default(),
        trusted_proxies: Arc::new(moss_platform::http::client_addr::TrustedProxies::from_text(
            moss_platform::http::client_addr::DEFAULT_TRUSTED_PROXIES,
        )),
        scrape_access: Arc::new(moss_platform::metrics::scrape::ScrapeAccess::new(
            moss_platform::secrets::Secret::default(),
        )),
    };
    from_deps(deps, users, db)
}

/// A provider that answers online searches from the TMDB stand-in catalogue:
/// the same three Dune films Go's test expects, most popular first.
struct StubProvider {
    stub: Arc<moss_mock::tmdb::Server>,
}

#[async_trait::async_trait]
impl OnlineProvider for StubProvider {
    fn name(&self) -> &str {
        "tmdb"
    }

    async fn search(
        &self,
        kind: &str,
        query: &str,
        _year: i64,
    ) -> Result<Vec<OnlineResult>, moss_search::ProviderError> {
        let client = moss_metadata::tmdb::new_client("stub", self.stub.url()).expect("client");
        let q = moss_metadata::Query {
            title: query.to_string(),
            ..moss_metadata::Query::default()
        };
        let candidates = match kind {
            moss_search::KIND_MOVIE => client.search_movie(&q).await,
            _ => client.search_series(&q).await,
        }
        .map_err(|e| moss_search::ProviderError::Failed(e.to_string()))?;
        // Go's adapter turns each poster path into an absolute URL through the
        // provider's resolver; a missing poster costs the result nothing.
        use moss_metadata::Provider as _;
        let resolver = client.as_poster_resolver();
        let mut out = Vec::with_capacity(candidates.len());
        for c in candidates {
            let mut poster_url = String::new();
            if let Some(resolver) = &resolver {
                if !c.poster_path.is_empty() {
                    poster_url = resolver
                        .poster_url(&c.poster_path)
                        .await
                        .unwrap_or_default();
                }
            }
            out.push(OnlineResult {
                provider_id: c.external_id,
                title: c.title,
                original_title: c.original_title,
                original_language: c.original_language,
                year: c.year,
                date: c.date,
                overview: c.overview,
                poster_url,
                popularity: c.popularity,
            });
        }
        Ok(out)
    }
}

fn items(body: &Value) -> Vec<Value> {
    body["items"].as_array().cloned().unwrap_or_default()
}

#[tokio::test]
async fn online_search() {
    let stub = Arc::new(moss_mock::tmdb::Server::start(Vec::new()).await);
    let server = search_server(Some(vec![Arc::new(StubProvider {
        stub: Arc::clone(&stub),
    }) as Arc<dyn OnlineProvider>]))
    .await;
    let user = server.create_user("bob", false).await;
    let user_token = server.token("bob").await;
    let admin = server.create_user("root", true).await;
    let admin_token = server.token("root").await;
    let _ = (user, admin);

    let reply = server
        .get("/api/v1/search/online?q=dune&kind=movie", Some(&user_token))
        .await;
    let body = reply.json();
    assert_eq!(reply.status, 200, "online = {body}");
    let hits = items(&body);
    assert_eq!(hits.len(), 3, "online dune = {hits:?}");
    for hit in &hits {
        assert_eq!(hit["discovery"], true, "online hit = {hit}");
        assert_eq!(hit["provider"], "tmdb", "online hit = {hit}");
        assert!(hit.get("library_id").is_none(), "online hit = {hit}");
        assert!(hit.get("poster_url").is_some(), "online hit = {hit}");
    }
    assert_eq!(hits[0]["title"], "Dune: Part Two", "most popular first");
    let providers = body["providers"].as_array().cloned().unwrap_or_default();
    assert_eq!(providers.len(), 1, "providers = {providers:?}");
    assert_eq!(providers[0]["ok"], true);
    assert_eq!(providers[0]["cached"], false);

    // The same query is answered from memory.
    let calls = stub.calls("/search/movie");
    let reply = server
        .get("/api/v1/search/online?q=Dune&kind=movie", Some(&user_token))
        .await;
    let body = reply.json();
    assert_eq!(reply.status, 200, "repeat online = {body}");
    assert_eq!(
        stub.calls("/search/movie"),
        calls,
        "repeat asked the provider"
    );
    assert_eq!(body["providers"][0]["cached"], true, "providers = {body}");

    // Type-ahead now finds the stored rows, without asking the provider.
    let reply = server.get("/api/v1/search?q=dune", Some(&user_token)).await;
    let body = reply.json();
    assert_eq!(reply.status, 200, "type-ahead after online = {body}");
    assert_eq!(items(&body).len(), 3, "type-ahead after online = {body}");
    assert_eq!(
        stub.calls("/search/movie"),
        calls,
        "type-ahead asked the provider"
    );
    let first = &items(&body)[0];
    assert_eq!(
        first["discovery"], true,
        "type-ahead discovery hit = {first}"
    );
    assert!(!first["subtitle"].as_str().unwrap_or_default().is_empty());

    // A discovery hit opens as stored metadata, claiming no library.
    let id = first["id"].as_str().expect("id");
    let reply = server
        .get(&format!("/api/v1/metadata/{id}"), Some(&user_token))
        .await;
    let title = reply.json();
    assert_eq!(reply.status, 200, "metadata = {title}");
    assert_eq!(title["provider"], "tmdb");
    assert_eq!(title["library_items"].as_array().map(|a| a.len()), Some(0));
    assert_eq!(
        server
            .get("/api/v1/metadata/missing", Some(&user_token))
            .await
            .status,
        404,
        "missing metadata"
    );

    // Errors.
    for (target, want) in [
        ("/api/v1/search/online", 400),
        ("/api/v1/search/online?q=%20", 400),
        ("/api/v1/search/online?q=a&kind=person", 400),
        ("/api/v1/search/online?q=a&year=99", 400),
    ] {
        assert_eq!(
            server.get(target, Some(&user_token)).await.status,
            want,
            "GET {target}"
        );
    }
    assert_eq!(
        server
            .get("/api/v1/search/online?q=dune", None)
            .await
            .status,
        401,
        "anonymous online"
    );
    let _ = admin_token;
}

#[tokio::test]
async fn online_search_without_providers() {
    let server = search_server(Some(Vec::new())).await;
    let token = server
        .token(&server.create_user("root", true).await.username)
        .await;
    let reply = server
        .get("/api/v1/search/online?q=dune", Some(&token))
        .await;
    assert_eq!(reply.status, 503, "without providers = {}", reply.json());
    assert_eq!(reply.error_code(), "no_providers");
}

#[tokio::test]
async fn admin_search() {
    let server = search_server(None).await;
    server.create_user("bob", false).await;
    server.create_user("carol", false).await;
    let root = server.create_user("root", true).await;
    let admin = server.token(&root.username).await;
    let bob = server.token("bob").await;

    let reply = server
        .get("/api/v1/admin/search?q=usres", Some(&admin))
        .await;
    assert_eq!(reply.status, 200, "admin search = {}", reply.json());
    let hits = items(&reply.json());
    assert!(
        !hits.is_empty() && hits[0]["kind"] == "page" && hits[0]["id"] == "admin.pages.users",
        "usres = {hits:?}"
    );
    let body = server
        .get(
            "/api/v1/admin/search?q=concurrency&kind=setting",
            Some(&admin),
        )
        .await
        .json();
    let hits = items(&body);
    assert!(
        !hits.is_empty() && hits[0]["id"] == "admin.settings.transcode.max_concurrent",
        "concurrency = {hits:?}"
    );
    let body = server
        .get("/api/v1/admin/search?q=car&kind=user", Some(&admin))
        .await
        .json();
    let hits = items(&body);
    assert!(
        hits.len() == 1 && hits[0]["title"] == "carol",
        "car = {hits:?}"
    );
    // Setting values are not searched: the default log level "info" finds
    // nothing.
    let body = server
        .get("/api/v1/admin/search?q=info&kind=setting", Some(&admin))
        .await
        .json();
    assert!(items(&body).is_empty(), "value search = {body}");
    assert_eq!(
        server
            .get("/api/v1/admin/search?q=users", Some(&bob))
            .await
            .status,
        403,
        "non-admin admin search"
    );
    assert_eq!(
        server
            .get("/api/v1/admin/search", Some(&admin))
            .await
            .status,
        400,
        "empty admin search"
    );
    // The in-app search never returns admin kinds.
    let body = server
        .get("/api/v1/search?q=users", Some(&bob))
        .await
        .json();
    for hit in items(&body) {
        assert!(
            hit["kind"] != "page" && hit["kind"] != "user",
            "in-app search returned an admin hit: {hit}"
        );
    }
}

#[tokio::test]
async fn user_settings_registry() {
    let server = search_server(None).await;
    let bob = server.create_user("bob", false).await;
    let token = server.token(&bob.username).await;

    let reply = server
        .call(
            Method::PUT,
            "/api/v1/me/preferences/user.settings.playback.audio_language",
            Some(r#"{"value":{"version":1,"language":"fr"}}"#),
            Some(&token),
            None,
        )
        .await;
    let body = reply.json();
    assert_eq!(reply.status, 200, "put by name = {body}");
    assert_eq!(body["key"], "audio-language");
    let reply = server
        .get("/api/v1/me/preferences/audio-language", Some(&token))
        .await;
    assert_eq!(reply.status, 200, "get by key = {}", reply.json());
    assert_eq!(reply.json()["value"]["language"], "fr");
    let body = server.get("/api/v1/me/settings", Some(&token)).await.json();
    let mut set: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
    for item in items(&body) {
        set.insert(
            item["name"].as_str().unwrap_or_default().to_string(),
            item["set"].as_bool().unwrap_or(false),
        );
    }
    assert_eq!(
        set.get("user.settings.playback.audio_language"),
        Some(&true),
        "settings = {body}"
    );
    assert_eq!(
        set.get("user.settings.subtitles.style"),
        Some(&false),
        "settings = {body}"
    );

    // The in-app search finds user settings, typos tolerated, after the titles.
    let reply = server
        .get("/api/v1/search?q=audo%20language", Some(&token))
        .await;
    assert_eq!(reply.status, 200, "search = {}", reply.json());
    let hits = items(&reply.json());
    assert!(
        hits.len() == 1
            && hits[0]["kind"] == "setting"
            && hits[0]["id"] == "user.settings.playback.audio_language",
        "setting hits = {hits:?}"
    );
    let body = server
        .get("/api/v1/search?q=language&kind=movie", Some(&token))
        .await
        .json();
    assert!(
        items(&body).is_empty(),
        "kind=movie returned settings: {body}"
    );
    // Paging continues from titles into settings.
    let body = server
        .get("/api/v1/search?q=language&limit=1", Some(&token))
        .await
        .json();
    let next = body["next_cursor"].as_str().unwrap_or_default().to_string();
    assert_eq!(items(&body).len(), 1, "first settings page = {body}");
    assert!(!next.is_empty(), "first settings page = {body}");
    let reply = server
        .get(
            &format!("/api/v1/search?q=language&limit=1&cursor={next}"),
            Some(&token),
        )
        .await;
    let hits = items(&reply.json());
    assert!(
        hits.len() == 1 && hits[0]["kind"] == "setting",
        "second settings page = {}",
        reply.json()
    );
}

#[tokio::test]
async fn app_search_finds_server_settings_for_an_admin_only() {
    let server = search_server(None).await;
    server.create_user("bob", false).await;
    let root = server.create_user("root", true).await;
    let admin = server.token(&root.username).await;
    let bob = server.token("bob").await;

    let ids = |body: &serde_json::Value| -> Vec<String> {
        items(body)
            .iter()
            .filter(|h| h["kind"] == "setting")
            .map(|h| h["id"].as_str().unwrap_or("").to_string())
            .collect()
    };
    let find = |token: &str, q: &str| {
        let path = format!("/api/v1/search?kind=setting&limit=50&q={q}");
        let server = &server;
        let token = token.to_string();
        async move { server.get(&path, Some(&token)).await.json() }
    };

    // One query finds a user key and a server key for an admin.
    let body = find(&admin, "playback").await;
    let got = ids(&body);
    assert!(
        got.iter()
            .any(|id| id.starts_with("user.settings.playback.")),
        "admin playback = {got:?}"
    );
    assert!(
        got.iter()
            .any(|id| id.starts_with("admin.settings.playback.")),
        "admin playback = {got:?}"
    );
    let hit = items(&body)
        .into_iter()
        .find(|h| h["id"].as_str().is_some_and(|id| id.starts_with("admin.")))
        .expect("a server hit");
    assert!(
        hit["subtitle"]
            .as_str()
            .unwrap_or("")
            .starts_with("Server settings"),
        "scope in the subtitle: {hit}"
    );

    // A non-admin gets no server key, for any form of the query.
    for q in [
        "playback",
        "playback.",
        "admin.",
        "KOWNIP_PLAYBACK_LINK_TTL",
    ] {
        let got = ids(&find(&bob, q).await);
        assert!(
            got.iter().all(|id| id.starts_with("user.")),
            "bob {q:?} = {got:?}"
        );
    }

    // Area, trailing dot, scope and the product prefix.
    let got = ids(&find(&admin, "playback.").await);
    assert!(
        got.iter().all(|id| registry::area_of(id) == "playback") && got.len() > 1,
        "playback. = {got:?}"
    );
    let got = ids(&find(&admin, "user.").await);
    assert!(
        !got.is_empty() && got.iter().all(|id| id.starts_with("user.")),
        "user. = {got:?}"
    );
    let a = ids(&find(&admin, "KOWNIP_PLAYBACK_LINK_TTL").await);
    let b = ids(&find(&admin, "playback%20link%20ttl").await);
    assert!(a == b && !a.is_empty(), "env form {a:?} vs words {b:?}");
    // A typo is allowed after the area, not in it.
    let got = ids(&find(&admin, "playback.langauge").await);
    assert!(
        got.contains(&"user.settings.playback.audio_language".to_string()),
        "typo after the area = {got:?}"
    );
    assert!(ids(&find(&admin, "playbak.language").await).is_empty());
}

#[tokio::test]
async fn setting_areas_differ_for_admin_and_user() {
    let server = search_server(None).await;
    server.create_user("bob", false).await;
    let root = server.create_user("root", true).await;
    let admin = server.token(&root.username).await;
    let bob = server.token("bob").await;

    let areas = |body: &serde_json::Value| -> Vec<serde_json::Value> {
        body["items"].as_array().cloned().unwrap_or_default()
    };
    let user = server.get("/api/v1/search/areas", Some(&bob)).await.json();
    let all = server
        .get("/api/v1/search/areas", Some(&admin))
        .await
        .json();
    let (user, all) = (areas(&user), areas(&all));
    assert!(
        !user.is_empty() && all.len() > user.len(),
        "{user:?} vs {all:?}"
    );
    for area in &user {
        for key in area["keys"].as_array().expect("keys") {
            assert_eq!(key["scope"], "user", "non-admin key {key}");
        }
    }
    assert!(
        all.iter().any(|a| a["keys"]
            .as_array()
            .is_some_and(|k| k.iter().any(|k| k["scope"] == "admin"))),
        "admin list has server keys"
    );
    let playback = user
        .iter()
        .find(|a| a["area"] == "playback")
        .expect("playback");
    assert!(
        playback["keys"]
            .as_array()
            .expect("keys")
            .iter()
            .any(|k| k["key"] == "audio_language"
                && k["id"] == "user.settings.playback.audio_language"),
        "{playback}"
    );
    assert_eq!(
        server.get("/api/v1/search/areas", None).await.status,
        401,
        "signed out"
    );
}
