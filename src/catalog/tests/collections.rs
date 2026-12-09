//! `internal/catalog/collections` tests, ported one for one.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::*;
use crate::platform::identity;

/// Lets a user see the libraries listed for them, as Go's `grantFake`.
#[derive(Clone, Default)]
struct GrantFake(Arc<Mutex<HashMap<String, Vec<String>>>>);

impl GrantFake {
    fn set(&self, user: &str, libraries: Vec<String>) {
        self.0
            .lock()
            .expect("access lock")
            .insert(user.to_string(), libraries);
    }
}

#[async_trait::async_trait]
impl identity::Access for GrantFake {
    async fn libraries(&self, user_id: &str) -> std::result::Result<Vec<String>, identity::Error> {
        Ok(self
            .0
            .lock()
            .expect("access lock")
            .get(user_id)
            .cloned()
            .unwrap_or_default())
    }
}

/// One library with a two-movie collection "Alpha" and another with "Beta".
async fn two_libraries(env: &Env) -> (Library, Library) {
    let mut libraries = Vec::new();
    for (name, collection, provider_id) in [("Films", "Alpha", "1"), ("Archive", "Beta", "2")] {
        let library = library_named(&env.store, name, KIND_MOVIES).await;
        let id = format!("col-{collection}");
        insert_collection(&env.db, &id, &library.id, provider_id, collection, "").await;
        for title in [format!("{collection} one"), format!("{collection} two")] {
            let movie = super::movie(&env.store, &library, &title, 0).await;
            link_collection(&env.db, &movie.id, &id).await;
        }
        libraries.push(library);
    }
    (libraries[0].clone(), libraries[1].clone())
}

fn names(reply: &Reply) -> Vec<String> {
    reply
        .json()
        .get("items")
        .and_then(|items| items.as_array())
        .map(|items| {
            items
                .iter()
                .map(|item| item["name"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn collections_across_libraries_follow_access() {
    let access = GrantFake::default();
    let env = env_with(Some(Arc::new(access.clone()))).await;
    let (films, _) = two_libraries(&env).await;
    access.set("viewer", vec![films.id.clone()]);

    let reply = env.get_as("viewer", "/api/v1/collections").await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(names(&reply), vec!["Alpha"], "viewer of Films");

    let reply = env.get_as("nobody", "/api/v1/collections").await;
    assert_eq!(reply.json()["items"], serde_json::json!([]));

    let reply = env.get_as_admin("/api/v1/collections").await;
    assert_eq!(names(&reply), vec!["Alpha", "Beta"], "admin");
}

#[tokio::test]
async fn collections_across_libraries_page() {
    let env = env().await;
    two_libraries(&env).await;

    let reply = env.get_as_admin("/api/v1/collections?limit=1").await;
    assert_eq!(names(&reply), vec!["Alpha"], "first page");
    let cursor = reply.next_cursor().expect("cursor");
    let reply = env
        .get_as_admin(&format!("/api/v1/collections?limit=1&cursor={cursor}"))
        .await;
    assert_eq!(names(&reply), vec!["Beta"], "second page");
    assert!(reply.next_cursor().is_none());
}

// --- the per-library endpoints ------------------------------------------

/// One library with two collections: "Saga" holds three movies, "Pair" two and
/// "Loner" one.
struct Fixture {
    library_id: String,
    saga_id: String,
    members: Vec<String>,
}

async fn add_movie(env: &Env, library: &Library, title: &str, year: i64, release: &str) -> String {
    let movie = super::movie(&env.store, library, title, year).await;
    set_movie_fields(&env.db, &movie.id, release, None, &[], true).await;
    movie.id
}

async fn fixture(env: &Env) -> Fixture {
    let library = library_named(&env.store, "Films", KIND_MOVIES).await;
    // Saga's first film has no release date and is added first, so release
    // order must put the dated ones before it.
    let undated = add_movie(env, &library, "Saga Undated", 0, "").await;
    let two = add_movie(env, &library, "Saga Two", 2002, "2002-05-01").await;
    let one = add_movie(env, &library, "Saga One", 2001, "2001-05-01").await;
    add_movie(env, &library, "Pair A", 1990, "1990-01-01").await;
    add_movie(env, &library, "Pair B", 1991, "1991-01-01").await;
    add_movie(env, &library, "Loner", 1980, "1980-01-01").await;
    add_movie(env, &library, "Standalone", 1970, "1970-01-01").await;
    let members = vec![one, two, undated];
    fixture_collections(env, &library, &members).await;

    let page = env
        .store
        .collections_page(&library.id, 1, "", "", 50)
        .await
        .expect("page");
    let saga = page
        .iter()
        .find(|collection| collection.name == "Saga")
        .expect("Saga");
    Fixture {
        library_id: library.id.clone(),
        saga_id: saga.id.clone(),
        members,
    }
}

/// Links the fixture's collections: Saga holds the three members in release
/// order, Pair two dated movies, Loner one.
async fn fixture_collections(env: &Env, library: &Library, members: &[String]) {
    for (id, provider_id, name) in [
        ("col-Saga", "1", "Saga"),
        ("col-Pair", "2", "Pair"),
        ("col-Loner", "3", "Loner"),
    ] {
        insert_collection(&env.db, id, &library.id, provider_id, name, "").await;
    }
    for member in members {
        link_collection(&env.db, member, "col-Saga").await;
    }
    let movies = env.store.list_movies(&library.id).await.expect("movies");
    for movie in movies {
        if movie.title.starts_with("Pair") {
            link_collection(&env.db, &movie.id, "col-Pair").await;
        }
        if movie.title == "Loner" {
            link_collection(&env.db, &movie.id, "col-Loner").await;
        }
    }
}

#[tokio::test]
async fn list_library_collections_min_items() {
    let env = env().await;
    let f = fixture(&env).await;
    let target = format!("/api/v1/libraries/{}/collections", f.library_id);
    let reply = env.get(&target).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let items = reply.json()["items"].clone();
    let items = items.as_array().expect("items");
    assert_eq!(items.len(), 2, "default min_items 2: Pair and Saga");
    assert_eq!(items[0]["name"], "Pair");
    assert_eq!(items[0]["source"], "provider");
    assert_eq!(items[0]["item_count"], 2);
    assert!(reply.next_cursor().is_none(), "next_cursor, want null");

    let reply = env.get(&format!("{target}?min_items=1")).await;
    assert_eq!(reply.item_count(), 3);
    let reply = env.get(&format!("{target}?min_items=0")).await;
    assert_eq!(reply.status, 400, "min_items=0");
}

#[tokio::test]
async fn collections_of_an_unknown_library_are_a_404() {
    let access = GrantFake::default();
    let env = env_with(Some(Arc::new(access.clone()))).await;
    let (films, archive) = two_libraries(&env).await;
    access.set("viewer", vec![films.id]);

    let unknown = "/api/v1/libraries/unknown/collections";
    assert_eq!(env.get_as_admin(unknown).await.status, 404, "admin");

    // A normal user cannot tell a hidden library from an unknown one.
    let reply = env.get_as("viewer", unknown).await;
    assert_eq!(reply.status, 404, "{}", reply.text());
    let hidden = format!("/api/v1/libraries/{}/collections", archive.id);
    let hidden = env.get_as("viewer", &hidden).await;
    assert_eq!(hidden.status, 404, "{}", hidden.text());
    assert_eq!(hidden.text().replace(&archive.id, "unknown"), reply.text());
}

#[tokio::test]
async fn list_library_collections_paging() {
    let env = env().await;
    let f = fixture(&env).await;
    let target = format!(
        "/api/v1/libraries/{}/collections?min_items=1&limit=2",
        f.library_id
    );
    let reply = env.get(&target).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let cursor = reply.next_cursor().expect("first page cursor");
    let reply = env
        .get(&format!(
            "/api/v1/libraries/{}/collections?min_items=1&limit=2&cursor={cursor}",
            f.library_id
        ))
        .await;
    let items = reply.json()["items"].clone();
    let items = items.as_array().expect("items");
    assert_eq!(items.len(), 1, "second page");
    assert_eq!(items[0]["name"], "Saga");
    assert!(reply.next_cursor().is_none(), "last page next_cursor");

    let reply = env
        .get(&format!(
            "/api/v1/libraries/{}/collections?cursor=!!",
            f.library_id
        ))
        .await;
    assert_eq!(reply.status, 400, "bad cursor");
}

#[tokio::test]
async fn get_collection_members_in_release_order() {
    let env = env().await;
    let f = fixture(&env).await;
    let reply = env.get(&format!("/api/v1/collections/{}", f.saga_id)).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let body = reply.json();
    assert_eq!(body["item_count"], 3);
    assert_eq!(body["name"], "Saga");
    assert_eq!(body["library_id"], f.library_id);
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 3);
    let order: Vec<&str> = items
        .iter()
        .map(|item| item["id"].as_str().unwrap_or_default())
        .collect();
    // Oldest release first; the undated movie is last.
    assert_eq!(
        order,
        vec![
            f.members[0].as_str(),
            f.members[1].as_str(),
            f.members[2].as_str()
        ],
        "want One, Two, Undated"
    );
    assert!(
        items[2]
            .get("release_date")
            .is_none_or(|value| value.is_null()),
        "undated release_date = {:?}, want null",
        items[2].get("release_date")
    );

    let reply = env.get("/api/v1/collections/ghost").await;
    assert_eq!(reply.status, 404, "missing collection");
}
