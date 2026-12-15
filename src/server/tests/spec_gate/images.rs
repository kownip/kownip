//! The artwork routes. The stand-in for TMDB has posters and backdrops; the
//! world adds the other kinds.

use serde_json::json;

use super::world::World;
use super::{get, patch, put, Report};

pub(super) async fn run() -> Report {
    let w = World::build().await;
    let g = &w.g;
    let of_episode = [
        "/images/series/{id}/episodes/{season}/{number}/thumb",
        "/images/series/{id}/episodes/{season}/{number}/still",
    ];
    let mut requests = vec![get("/images/people/{id}/profile").p("id", &w.person)];
    for (template, id) in [
        ("/images/movies/{id}/poster", &w.batman),
        ("/images/movies/{id}/backdrop", &w.batman),
        ("/images/movies/{id}/logo", &w.batman),
        ("/images/series/{id}/poster", &w.series),
        ("/images/series/{id}/backdrop", &w.series),
        ("/images/series/{id}/logo", &w.series),
        ("/images/seasons/{id}/poster", &w.season),
        ("/images/episodes/{id}/thumb", &w.episode),
        ("/images/episodes/{id}/still", &w.episode),
    ] {
        requests.push(get(template).p("id", id));
    }
    for template in of_episode {
        requests.push(
            get(template)
                .p("id", &w.series)
                .p("season", "1")
                .p("number", "1"),
        );
        g.send(
            get(template)
                .p("id", &w.series)
                .p("season", "one")
                .p("number", "1"),
            404,
        )
        .await;
    }
    for request in requests {
        g.send(request.clone(), 200).await;
        let small = g.send(request.clone().q("w=320"), 200).await;
        g.send(
            request
                .clone()
                .header("if-none-match", &small.header("etag"))
                .q("w=320"),
            304,
        )
        .await;
        g.send(request.q("w=0"), 400).await;
    }

    let poster = get("/images/signin/{slot}").p("slot", "0").anon();
    g.send(poster.clone(), 404).await;
    let on = json!({"KOWNIP_SIGNIN_ARTWORK": "posters"});
    g.send(patch("/api/v1/admin/config").json(on), 200).await;
    g.send(get("/api/v1/server").anon(), 200).await;
    // The page shows posters only from libraries every user may see, and
    // the viewer has no library yet.
    g.send(poster.clone(), 404).await;
    let libraries = g.env.app.store.list_libraries().await.expect("libraries");
    let ids: Vec<&str> = libraries.iter().map(|l| l.id.as_str()).collect();
    let viewer = g.env.user_id("viewer").await;
    g.send(
        put("/api/v1/admin/users/{id}/libraries")
            .p("id", &viewer)
            .json(json!({"library_ids": ids})),
        200,
    )
    .await;
    g.send(poster.clone(), 200).await;
    g.send(poster.q("w=0"), 400).await;
    g.send(get("/api/v1/admin/images/usage"), 200).await;
    w.g.report()
}
