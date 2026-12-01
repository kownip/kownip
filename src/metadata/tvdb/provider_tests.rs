//! The TVDB provider against responses captured from the real API
//! (`testdata/tvdb/`).

use super::client_tests::{Seen, Server};
use super::{Client, Config};
use crate::metadata::{PosterResolver, Provider, Query, SeriesProvider};
use crate::platform::secrets::Secret;

const SEARCH_SERIES: &str = include_str!("../../../testdata/tvdb/search_series.json");
const SEARCH_MOVIE: &str = include_str!("../../../testdata/tvdb/search_movie.json");
const SERIES: &str = include_str!("../../../testdata/tvdb/series_extended.json");
const MOVIE: &str = include_str!("../../../testdata/tvdb/movie_extended.json");
const EPISODES: &str = include_str!("../../../testdata/tvdb/episodes.json");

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

fn query(title: &str) -> Query {
    Query {
        title: title.to_string(),
        ..Query::default()
    }
}

#[tokio::test]
async fn searching_series_gives_candidates_titled_in_the_query_language() {
    let (server, client) = served("en-US", "US").await;
    let found = client
        .search_series(&query("Jujutsu Kaisen"))
        .await
        .expect("search");
    let first = &found[0];
    assert_eq!(first.external_id, "377543");
    assert_eq!(first.year, 2020);
    assert_eq!(first.original_language, "ja");
    assert_eq!(first.original_title, "呪術廻戦");
    // The English name matches the query when normalised, so the matcher can
    // accept it.
    assert_eq!(
        crate::metadata::normalize_title(&first.title),
        crate::metadata::normalize_title("Jujutsu Kaisen")
    );
    assert!(first
        .poster_path
        .starts_with("https://artworks.thetvdb.com/"));
    let paths: Vec<String> = server.seen().into_iter().map(|s| s.path).collect();
    assert!(
        paths.contains(&"/search?query=Jujutsu%20Kaisen&type=series".to_string())
            || paths.contains(&"/search?query=Jujutsu+Kaisen&type=series".to_string()),
        "{paths:?}"
    );
}

#[tokio::test]
async fn searching_movies_gives_candidates() {
    let (_server, client) = served("", "").await;
    let found = client
        .search_movie(&query("The Matrix"))
        .await
        .expect("search");
    let matrix = found
        .iter()
        .find(|c| c.external_id == "169")
        .expect("the matrix");
    assert_eq!(matrix.year, 1999);
}

#[tokio::test]
async fn an_empty_query_searches_nothing() {
    let (server, client) = served("", "").await;
    assert!(client
        .search_movie(&query("  "))
        .await
        .expect("ok")
        .is_empty());
    assert!(server.seen().is_empty());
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

#[tokio::test]
async fn the_content_rating_follows_the_configured_country() {
    let (_server, client) = served("en-US", "GB").await;
    assert_eq!(
        client.movie("169").await.expect("movie").content_rating,
        "12"
    );
    let (_server, client) = served("en-US", "").await;
    assert_eq!(client.movie("169").await.expect("movie").content_rating, "");
}

#[tokio::test]
async fn a_series_maps_to_series_info() {
    let (_server, client) = served("en-US", "US").await;
    let s = client.series("377543").await.expect("series");
    assert_eq!(s.provider, "tvdb");
    assert_eq!(s.external_id, "377543");
    assert_eq!(s.title, "JUJUTSU KAISEN");
    assert_eq!(s.original_title, "呪術廻戦");
    assert_eq!(s.original_language, "ja");
    assert_eq!(s.year, 2020);
    assert_eq!(s.first_air_date, "2020-10-03");
    assert_eq!(s.status, "Continuing");
    assert_eq!(s.content_rating, "TV-14");
    assert!(s.overview.starts_with("With his days numbered"));
    assert!(s.networks.contains(&"MBS".to_string()));
    assert_eq!(
        s.other_ids.get("imdb").map(String::as_str),
        Some("tt12343534")
    );
    assert_eq!(s.other_ids.get("tmdb").map(String::as_str), Some("95479"));
    assert_eq!(s.homepage, "https://jujutsukaisen.jp");
    assert_eq!(
        s.seasons.iter().map(|x| x.number).collect::<Vec<_>>(),
        [0, 1, 2, 3, 4]
    );
    assert!(s.seasons.iter().all(|x| x.series_id == "377543"));
    assert!(s.seasons[1].posters[0].url.starts_with("https://"));
    assert!(s.aliases.iter().any(|a| a.title == "Sorcery Fight"));
    let credits = s.credits.expect("credits");
    assert!(credits
        .iter()
        .any(|c| c.name == "Junya Enoki" && c.kind == "cast"));
    assert!(credits
        .iter()
        .any(|c| c.name == "Gege Akutami" && c.kind == "crew"));
}

#[tokio::test]
async fn a_series_uses_the_configured_language_and_falls_back_to_english() {
    // The fixture has a Thai title but no Thai overview.
    let (_server, client) = served("th-TH", "").await;
    let s = client.series("377543").await.expect("series");
    assert_eq!(s.title, "มหาเวทย์ผนึกมาร");
    assert!(s.overview.starts_with("With his days numbered"));
}

#[tokio::test]
async fn a_season_is_a_slice_of_the_episode_list() {
    let (server, client) = served("en-US", "").await;
    let one = client.season("377543", 1).await.expect("season");
    assert_eq!(one.series_id, "377543");
    assert_eq!(one.number, 1);
    assert_eq!(
        one.episodes.iter().map(|e| e.number).collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(one.episodes[0].external_id, "7752235");
    assert_eq!(one.episodes[0].runtime_s, 24 * 60);
    assert_eq!(
        one.episodes[0].stills[0].url,
        "https://artworks.thetvdb.com/banners/series/377543/episodes/5f72c5c9dddf4.jpg"
    );
    let specials = client.season("377543", 0).await.expect("specials");
    assert_eq!(specials.episodes.len(), 1);
    // A second season reuses the fetched list.
    let lists = server
        .seen()
        .iter()
        .filter(|s| s.path.contains("/episodes/official/"))
        .count();
    assert_eq!(lists, 1);
    assert!(client.season("377543", 9).await.is_err());
}

#[tokio::test]
async fn bad_ids_are_not_found_without_a_request() {
    let (server, client) = served("", "").await;
    for id in ["", "0", "abc", "../x"] {
        assert!(client.movie(id).await.is_err(), "{id:?}");
        assert!(client.series(id).await.is_err(), "{id:?}");
    }
    assert!(server.seen().is_empty());
}

#[tokio::test]
async fn an_unknown_title_is_not_found() {
    let (_server, client) = served("", "").await;
    let err = client.movie("999").await.expect_err("missing");
    assert!(err.to_string().contains("not found"), "{err}");
}

#[tokio::test]
async fn poster_paths_resolve_to_absolute_urls() {
    let (_server, client) = served("", "").await;
    assert_eq!(
        client.poster_url("/banners/x.jpg").await.expect("url"),
        "https://artworks.thetvdb.com/banners/x.jpg"
    );
    assert_eq!(
        client
            .poster_url("https://a.test/x.jpg")
            .await
            .expect("url"),
        "https://a.test/x.jpg"
    );
}

#[tokio::test]
async fn tvdb_serves_series_and_posters_but_has_no_changes_feed() {
    let (_server, client) = served("", "").await;
    assert_eq!(Provider::name(&client), "tvdb");
    assert!(client.as_series().is_some());
    assert!(client.as_poster_resolver().is_some());
}
