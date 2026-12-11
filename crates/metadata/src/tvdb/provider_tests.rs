//! The TVDB provider against responses captured from the real API
//! (`testdata/tvdb/`).

use super::client_tests::{Seen, Server};
use super::{Client, Config};
use crate::Provider;
use moss_platform::secrets::Secret;

const SEARCH_SERIES: &str = include_str!("../../../../testdata/tvdb/search_series.json");
const SEARCH_MOVIE: &str = include_str!("../../../../testdata/tvdb/search_movie.json");
const SERIES: &str = include_str!("../../../../testdata/tvdb/series_extended.json");
const MOVIE: &str = include_str!("../../../../testdata/tvdb/movie_extended.json");
const EPISODES: &str = include_str!("../../../../testdata/tvdb/episodes.json");

fn route(seen: &Seen) -> (u16, String) {
    let path = seen.path.as_str();
    let body = if path == "/login" {
        r#"{"status":"success","data":{"token":"t"}}"#
    } else if path.starts_with("/search?") && path.contains("type=series") {
        SEARCH_SERIES
    } else if path.starts_with("/search?") && path.contains("type=movie") {
        SEARCH_MOVIE
    } else if path.starts_with("/series/377543/extended") {
        SERIES
    } else if path.starts_with("/movies/169/extended") {
        MOVIE
    } else if path.starts_with("/series/377543/episodes/official/") {
        EPISODES
    } else {
        return (404, String::new());
    };
    (200, body.to_string())
}

async fn served(language: &str, region: &str) -> (Server, Client) {
    let server = Server::start(route).await;
    let client = Client::new(Config {
        api_key: Secret::new("key"),
        base_url: server.url.clone(),
        language: language.to_string(),
        region: region.to_string(),
    })
    .expect("client");
    (server, client)
}

#[tokio::test]
async fn a_movie_maps_to_movie_info() {
    let (_server, client) = served("en-US", "US").await;
    let m = client.movie("169").await.expect("movie");
    assert_eq!(m.provider, "tvdb");
    assert_eq!(m.external_id, "169");
    assert_eq!(m.title, "The Matrix");
    assert_eq!(m.year, 1999);
    assert_eq!(m.release_date, "1999-03-31");
    assert_eq!(m.runtime_s, 136 * 60);
    assert_eq!(m.original_language, "en");
    assert_eq!(m.status, "Released");
    assert_eq!(m.content_rating, "R");
    assert!(
        !m.overview.is_empty(),
        "movie overview comes from translations"
    );
    assert_eq!(m.genres, ["Action", "Science Fiction"]);
    assert_eq!(m.homepage, "http://www.warnerbros.com/matrix");
    assert_eq!(
        m.other_ids.get("imdb").map(String::as_str),
        Some("tt0133093")
    );
    assert_eq!(m.other_ids.get("tmdb").map(String::as_str), Some("603"));
    assert_eq!(
        m.other_ids.get("wikidata").map(String::as_str),
        Some("Q83495")
    );
    assert!(m
        .production_companies
        .contains(&"Warner Bros. Pictures".to_string()));
    assert!(m
        .production_countries
        .contains(&"United States of America".to_string()));
    assert_eq!(m.spoken_languages, ["English"]);
    assert!(m.keywords.contains(&"Post-Apocalyptic".to_string()));
    assert!(!m.posters.is_empty() && !m.backdrops.is_empty());
    assert!(m.posters.iter().all(|p| p.url.starts_with("https://")));
    assert!(!m.raw.is_empty());

    let credits = m.credits.expect("credits");
    let neo = credits
        .iter()
        .find(|c| c.name == "Keanu Reeves")
        .expect("neo");
    assert_eq!(neo.kind, "cast");
    assert_eq!(neo.character, "Thomas A. Anderson / Neo");
    assert_eq!(neo.provider, "tvdb");
    assert_eq!(
        neo.profile_url, "https://artworks.thetvdb.com/banners/person/294100/64f31de21ef7a.jpg",
        "TVDB's absolute photo URL is kept"
    );
    let director = credits
        .iter()
        .find(|c| c.name == "Lana Wachowski" && c.job == "Director")
        .expect("director");
    assert_eq!(director.kind, "crew");
    assert_eq!(director.department, "Directing");
}
