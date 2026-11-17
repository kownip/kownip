//! The role, library-access and summary tests of `internal/server`:
//! `access_test.go` and `user_summary_test.go`.

use http::Method;
use serde_json::json;

use super::app_tests::{new_env, num_at, strs, Env};

/// `TestLibraryAccessAndAllowed`.
#[tokio::test]
async fn library_access_and_allowed() {
    let mut env = new_env().await;
    let (lib1, _) = env.new_library(&["a.mkv"]).await;
    let (lib2, _) = env.new_library(&["b.mkv"]).await;
    env.sign_in("nobody", false).await;
    env.sign_in("carol", false).await;
    env.sign_in("dave", false).await;
    let carol = env.user_id("carol").await;
    let dave = env.user_id("dave").await;
    let r1 = env.new_role("r1").await;
    let r2 = env.new_role("r2").await;

    // Default deny, admin implicit.
    assert!(!env.allowed("nobody", &lib1).await);
    assert!(!env.allowed("carol", &lib1).await);
    assert!(env.allowed("admin", &lib1).await);
    assert!(env.allowed("admin", &lib2).await);

    async fn put(env: &Env, library: &str, roles: Vec<String>, users: Vec<String>) {
        let (status, body, _) = env
            .call(
                Method::PUT,
                &format!("/api/v1/admin/libraries/{library}/access"),
                Some(json!({"role_ids": roles, "user_ids": users})),
            )
            .await;
        assert_eq!(status, 200, "put access: {body}");
    }

    env.call(
        Method::PUT,
        &format!("/api/v1/admin/users/{carol}/roles"),
        Some(json!({"role_ids": [r1, r2]})),
    )
    .await;
    put(&env, &lib1, vec![r1.clone()], vec![]).await;
    put(&env, &lib2, vec![r2.clone()], vec![]).await;

    // A user with two roles sees the union.
    let union = env.app.access.libraries(&carol).await.expect("libraries");
    assert_eq!(union.len(), 2, "union = {union:?}");

    // A direct grant adds access beyond roles.
    assert!(!env.allowed("dave", &lib1).await);
    put(&env, &lib1, vec![r1.clone()], vec![dave.clone()]).await;
    assert!(env.allowed("dave", &lib1).await);
    assert!(!env.allowed("dave", &lib2).await);

    // Removing a role membership takes its libraries away.
    env.call(
        Method::PUT,
        &format!("/api/v1/admin/users/{carol}/roles"),
        Some(json!({"role_ids": [r2.clone()]})),
    )
    .await;
    assert!(!env.allowed("carol", &lib1).await);
    assert!(env.allowed("carol", &lib2).await);

    // Replace semantics and unknown ids change nothing.
    let (status, _, _) = env
        .call(
            Method::PUT,
            &format!("/api/v1/admin/libraries/{lib1}/access"),
            Some(json!({"role_ids": ["ghost"], "user_ids": []})),
        )
        .await;
    assert_eq!(status, 404, "unknown role");
    let (status, _, _) = env
        .call(
            Method::PUT,
            &format!("/api/v1/admin/libraries/{lib1}/access"),
            Some(json!({"role_ids": [], "user_ids": ["ghost"]})),
        )
        .await;
    assert_eq!(status, 404, "unknown user");
    let (status, _, _) = env
        .call(
            Method::PUT,
            "/api/v1/admin/libraries/ghost/access",
            Some(json!({"role_ids": [], "user_ids": []})),
        )
        .await;
    assert_eq!(status, 404, "unknown library");

    let (_, body, _) = env
        .call(
            Method::GET,
            &format!("/api/v1/admin/libraries/{lib1}/access"),
            None,
        )
        .await;
    assert_eq!(strs(&body, "role_ids").len(), 1, "{body}");
    assert_eq!(strs(&body, "user_ids").len(), 1, "{body}");

    let (status, _, _) = env
        .call(
            Method::PUT,
            &format!("/api/v1/admin/libraries/{lib1}/access"),
            Some(json!({"role_ids": []})),
        )
        .await;
    assert_eq!(status, 400, "missing user_ids");

    put(&env, &lib1, vec![], vec![]).await;
    assert!(!env.allowed("dave", &lib1).await, "clearing revokes");

    put(&env, &lib1, vec![], vec![dave.clone()]).await;
    env.call(
        Method::PATCH,
        &format!("/api/v1/admin/users/{dave}"),
        Some(json!({"disabled": true})),
    )
    .await;
    assert!(
        !env.allowed("dave", &lib1).await,
        "a disabled user sees nothing"
    );
}

/// `TestDeletingALibraryRemovesItsGrants`.
#[tokio::test]
async fn deleting_a_library_removes_its_grants() {
    let mut env = new_env().await;
    let (library, _) = env.new_library(&["a.mkv"]).await;
    env.sign_in("carol", false).await;
    let role = env.new_role("r").await;
    let carol = env.user_id("carol").await;
    env.call(
        Method::PUT,
        &format!("/api/v1/admin/libraries/{library}/access"),
        Some(json!({"role_ids": [role], "user_ids": [carol]})),
    )
    .await;

    let (status, _, _) = env
        .call(
            Method::DELETE,
            &format!("/api/v1/libraries/{library}"),
            None,
        )
        .await;
    assert!(
        [204, 200, 202].contains(&status),
        "delete library = {status}"
    );
    let left = count_rows(&env, "access_grants").await;
    assert_eq!(left, 0, "grants left after the delete");
}

/// `TestDeletingARoleCleansUp`.
#[tokio::test]
async fn deleting_a_role_cleans_up() {
    let mut env = new_env().await;
    let (library, _) = env.new_library(&["a.mkv"]).await;
    env.sign_in("carol", false).await;
    let role = env.new_role("r").await;
    let carol = env.user_id("carol").await;
    env.call(
        Method::PUT,
        &format!("/api/v1/admin/users/{carol}/roles"),
        Some(json!({"role_ids": [role]})),
    )
    .await;
    env.call(
        Method::PUT,
        &format!("/api/v1/admin/libraries/{library}/access"),
        Some(json!({"role_ids": [role], "user_ids": []})),
    )
    .await;
    assert!(env.allowed("carol", &library).await);

    let (status, _, _) = env
        .call(Method::DELETE, &format!("/api/v1/admin/roles/{role}"), None)
        .await;
    assert_eq!(status, 204);
    for table in ["user_roles", "access_grants"] {
        assert_eq!(count_rows(&env, table).await, 0, "{table} rows left");
    }
    assert!(!env.allowed("carol", &library).await);
}

/// `TestRoleSummaries`.
#[tokio::test]
async fn role_summaries() {
    let mut env = new_env().await;
    let (library, _) = env.new_library(&["a.mkv"]).await;
    env.sign_in("carol", false).await;
    env.sign_in("dave", false).await;
    let role = env.new_role("kids").await;
    for name in ["carol", "dave"] {
        let id = env.user_id(name).await;
        env.call(
            Method::PUT,
            &format!("/api/v1/admin/users/{id}/roles"),
            Some(json!({"role_ids": [role]})),
        )
        .await;
    }
    env.call(
        Method::PUT,
        &format!("/api/v1/admin/libraries/{library}/access"),
        Some(json!({"role_ids": [role], "user_ids": []})),
    )
    .await;

    let (_, body, _) = env.call(Method::GET, "/api/v1/admin/roles", None).await;
    let found = body["items"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"] == json!(role)))
        .cloned()
        .unwrap_or_else(|| panic!("role not listed: {body}"));
    assert_eq!(num_at(&found, &["member_count"]), 2.0);
    assert_eq!(strs(&found, "library_ids"), vec![library.clone()]);

    let (status, created, _) = env
        .call(
            Method::POST,
            "/api/v1/admin/roles",
            Some(json!({"name": "guests"})),
        )
        .await;
    assert_eq!(status, 201, "{created}");
    assert_eq!(num_at(&created, &["member_count"]), 0.0);
    assert!(created.get("library_ids").is_some(), "{created}");
}

/// `TestUserAdminSummaries`.
#[tokio::test]
async fn user_admin_summaries() {
    let mut env = new_env().await;
    let (library, _) = env.new_library(&["a.mkv"]).await;
    env.sign_in("carol", false).await;
    // erin exists but has never signed in, so there is no last_seen_at.
    env.app
        .users
        .create("erin", "", "correct horse battery", false)
        .await
        .expect("erin");
    let carol = env.user_id("carol").await;
    let erin = env.user_id("erin").await;
    let role = env.new_role("kids").await;
    env.call(
        Method::PUT,
        &format!("/api/v1/admin/users/{carol}/roles"),
        Some(json!({"role_ids": [role]})),
    )
    .await;
    env.call(
        Method::PUT,
        &format!("/api/v1/admin/libraries/{library}/access"),
        Some(json!({"role_ids": [role], "user_ids": [erin]})),
    )
    .await;

    let carol_item = user_item(&env, "carol").await;
    assert!(
        carol_item.get("last_seen_at").is_some_and(|v| !v.is_null()),
        "carol signed in but last_seen_at is null: {carol_item}"
    );
    assert_eq!(strs(&carol_item, "role_ids"), vec![role.clone()]);
    assert!(
        strs(&carol_item, "library_ids").is_empty(),
        "carol's library reaches her through the role: {carol_item}"
    );

    let erin_item = user_item(&env, "erin").await;
    assert!(
        erin_item.get("last_seen_at").is_none_or(|v| v.is_null()),
        "erin never signed in but last_seen_at = {:?}",
        erin_item.get("last_seen_at")
    );
    assert!(strs(&erin_item, "role_ids").is_empty());
    assert_eq!(strs(&erin_item, "library_ids"), vec![library.clone()]);

    let (_, body, _) = env
        .call(Method::GET, &format!("/api/v1/admin/users/{erin}"), None)
        .await;
    assert_eq!(strs(&body, "library_ids"), vec![library]);
}

async fn user_item(env: &Env, username: &str) -> serde_json::Value {
    let (_, body, _) = env
        .call(Method::GET, "/api/v1/admin/users?limit=200", None)
        .await;
    body["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["username"] == json!(username))
                .cloned()
        })
        .unwrap_or_else(|| panic!("user {username} not in list"))
}

/// The row count of `table`, through the app's database.
async fn count_rows(env: &Env, table: &str) -> i64 {
    let row = env
        .app
        .db
        .query(&format!("SELECT COUNT(*) AS n FROM {table}"))
        .fetch_one(&env.app.db)
        .await
        .expect("count");
    row.get::<i64>("n").expect("count column")
}
