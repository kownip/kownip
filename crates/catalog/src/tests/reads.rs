//! The read service called directly, without HTTP.

use std::collections::HashMap;
use std::sync::Arc;

use super::*;
use crate::reads::{
    Availability, EpisodeArt, ImageRef, ReadError, Reads, TitleRequest, TitleStart,
};
use moss_platform::identity::{self, User};

/// Each user sees the libraries listed for them.
struct Grants(HashMap<String, Vec<String>>);

#[async_trait::async_trait]
impl identity::Access for Grants {
    async fn libraries(&self, user_id: &str) -> std::result::Result<Vec<String>, identity::Error> {
        Ok(self.0.get(user_id).cloned().unwrap_or_default())
    }
}

fn user(id: &str) -> User {
    User {
        id: id.to_string(),
        username: id.to_string(),
        display_name: id.to_string(),
        is_admin: false,
    }
}

fn reads_for(store: &Arc<Store>, grants: &[(&str, &[&str])]) -> Reads {
    let grants = grants
        .iter()
        .map(|(user, ids)| {
            (
                user.to_string(),
                ids.iter().map(|id| id.to_string()).collect(),
            )
        })
        .collect();
    Reads::new(Arc::clone(store), Some(Arc::new(Grants(grants))))
}

fn is_not_found(result: &std::result::Result<impl std::fmt::Debug, ReadError>, resource: &str) {
    match result {
        Err(ReadError::NotFound { resource: got, .. }) => assert_eq!(*got, resource),
        other => panic!("want {resource} not found, got {other:?}"),
    }
}

#[tokio::test]
async fn a_movie_reads_with_its_art_files_and_ids() {
    let (store, db) = store().await;
    let films = library(&store).await;
    let mut dune = Movie {
        library_id: films.id.clone(),
        title: "Dune".to_string(),
        sort_title: "Dune".to_string(),
        year: 2021,
        overview: "Spice.".to_string(),
        runtime_s: 9300,
        genres: vec!["Science Fiction".to_string()],
        ratings: r#"[{"source":"tmdb","value":8.1,"votes":1234}]"#.to_string(),
        ..Movie::default()
    };
    store.create_movie(&mut dune).await.expect("movie");
    insert_external_id(&db, OWNER_MOVIE, &dune.id, "tmdb", "438631").await;
    let poster = insert_image(&db, OWNER_MOVIE, &dune.id, IMAGE_POSTER, "p.jpg").await;
    let file = probed_file(&store, &films, &dune, "dune.mkv").await;

    let reads = reads_for(&store, &[("viewer", &[films.id.as_str()])]);
    let detail = reads
        .movie(Some(&user("viewer")), &dune.id)
        .await
        .expect("movie");
    assert_eq!(detail.movie.title, "Dune");
    assert_eq!(detail.movie.year, 2021);
    assert_eq!(detail.movie.genres, vec!["Science Fiction".to_string()]);
    assert_eq!(detail.ratings.len(), 1);
    assert_eq!(detail.ratings[0].source, "tmdb");
    assert_eq!(detail.ratings[0].votes, 1234);
    assert_eq!(
        detail.external_ids.get("tmdb").map(String::as_str),
        Some("438631")
    );
    assert_eq!(
        detail.art.poster,
        Some(ImageRef {
            id: poster,
            kind: IMAGE_POSTER.to_string()
        })
    );
    assert_eq!(detail.art.backdrop, None);
    assert_eq!(detail.files.len(), 1);
    assert_eq!(detail.files[0].file.id, file.id);
    assert!(detail.files[0].playable());
}

#[tokio::test]
async fn a_hidden_library_reads_as_not_found() {
    let (store, _db) = store().await;
    let films = library(&store).await;
    let shows = show_library(&store).await;
    let dune = movie(&store, &films, "Dune", 2021).await;
    let dark = playable_series(&store, &shows, "Dark").await;
    let episode = store
        .find_episode(&store.find_season(&dark.id, 1).await.expect("season").id, 1)
        .await
        .expect("episode");

    // The viewer sees the films only.
    let reads = reads_for(&store, &[("viewer", &[films.id.as_str()])]);
    let viewer = user("viewer");
    reads.movie(Some(&viewer), &dune.id).await.expect("movie");
    is_not_found(&reads.series(Some(&viewer), &dark.id).await, "series");
    is_not_found(&reads.season(Some(&viewer), &dark.id, 1).await, "series");
    is_not_found(&reads.episode(Some(&viewer), &episode.id).await, "episode");
    is_not_found(
        &reads.series_episodes(Some(&viewer), &dark.id, None).await,
        "series",
    );

    // Someone with no grants sees nothing; no user sees nothing.
    is_not_found(&reads.movie(Some(&user("other")), &dune.id).await, "movie");
    is_not_found(&reads.movie(None, &dune.id).await, "movie");

    // An administrator sees every library.
    let admin = User {
        is_admin: true,
        ..user("root")
    };
    reads.series(Some(&admin), &dark.id).await.expect("series");

    // A missing row is not found too.
    is_not_found(&reads.movie(Some(&viewer), "nope").await, "movie");
}

#[tokio::test]
async fn a_series_reads_its_seasons_and_episodes() {
    let (store, db) = store().await;
    let shows = show_library(&store).await;
    let dark = series(&store, &shows, "Dark", 2017).await;
    let one = season(&store, &dark, 1).await;
    let pilot = episode(&store, &one, 1, "Secrets").await;
    let lies = episode(&store, &one, 2, "Lies").await;
    let file = file_of(&store, OWNER_EPISODE, &pilot.id, &shows, "s01e01.mkv", true).await;
    let thumb = insert_image(&db, OWNER_EPISODE, &pilot.id, IMAGE_THUMB, "t.jpg").await;
    let reads = reads_for(&store, &[("viewer", &[shows.id.as_str()])]);
    let viewer = user("viewer");

    let detail = reads.series(Some(&viewer), &dark.id).await.expect("series");
    assert_eq!(detail.seasons.len(), 1);
    assert_eq!(detail.seasons[0].season.number, 1);
    assert_eq!(detail.seasons[0].season.series_id, dark.id);
    assert_eq!(detail.seasons[0].episode_count, 2);
    assert_eq!(detail.seasons[0].available_count, 1);

    let season = reads
        .season(Some(&viewer), &dark.id, 1)
        .await
        .expect("season");
    assert_eq!(season.season.season.id, one.id);
    is_not_found(&reads.season(Some(&viewer), &dark.id, 9).await, "season");

    let episode = reads
        .episode(Some(&viewer), &pilot.id)
        .await
        .expect("episode");
    assert_eq!(episode.season.number, 1);
    assert_eq!(episode.series.id, dark.id);
    assert_eq!(episode.episode.number, 1);
    assert_eq!(episode.files.len(), 1);
    assert_eq!(episode.files[0].file.id, file.id);
    let thumb = ImageRef {
        id: thumb,
        kind: IMAGE_THUMB.to_string(),
    };
    assert_eq!(episode.thumb, Some(thumb.clone()));
    // No still: the thumb stands in.
    assert_eq!(episode.still, Some(thumb.clone()));

    let listed = reads
        .series_episodes(Some(&viewer), &dark.id, None)
        .await
        .expect("episodes");
    assert_eq!(listed.seasons.len(), 1);
    let numbers: Vec<i64> = listed.episodes.iter().map(|e| e.number).collect();
    assert_eq!(numbers, vec![1, 2]);
    let first = &listed.episodes[0];
    assert_eq!(first.id.as_deref(), Some(pilot.id.as_str()));
    assert_eq!(first.season_number, 1);
    assert_eq!(first.availability, Availability::Available);
    assert!(first.playable);
    assert_eq!(first.thumb, Some(EpisodeArt::Own(thumb.clone())));
    assert_eq!(first.still, Some(EpisodeArt::Own(thumb)));
    assert_eq!(listed.episodes[1].id.as_deref(), Some(lies.id.as_str()));
    assert!(listed.episodes[1].files.is_empty());

    let other = reads
        .series_episodes(Some(&viewer), &dark.id, Some(2))
        .await
        .expect("episodes of season 2");
    assert_eq!(other.seasons.len(), 1, "every season is listed");
    assert!(other.episodes.is_empty());
}

fn by_title(start: TitleStart, limit: Option<i64>, total: bool) -> TitleRequest {
    TitleRequest {
        filter: TitleFilter::default(),
        sort: TitleSort::Title,
        search: String::new(),
        start,
        limit,
        total,
    }
}

fn names(page: &crate::reads::TitlePage) -> Vec<String> {
    super::store::title_names(&page.items)
}

#[tokio::test]
async fn title_lists_page_by_offset_inside_the_grants() {
    let (store, _db) = clock_store().await;
    let films = library(&store).await;
    let more = library_named(&store, "More films", KIND_MOVIES).await;
    let shows = show_library(&store).await;
    for (library, title) in [(&films, "Alpha"), (&films, "Bravo"), (&more, "Charlie")] {
        let movie = movie(&store, library, title, 0).await;
        file(&store, library, &movie, &format!("{title}.mkv")).await;
    }
    playable_series(&store, &shows, "Delta").await;
    let reads = reads_for(&store, &[("viewer", &[films.id.as_str()])]);
    let viewer = user("viewer");

    let page = reads
        .titles(
            Some(&viewer),
            None,
            by_title(TitleStart::Offset(1), Some(1), true),
        )
        .await
        .expect("page");
    assert_eq!(names(&page), ["Bravo"]);
    assert!(!page.has_more);
    assert!(page.next.is_none());
    assert_eq!(page.total, Some(2), "only the films the viewer may see");

    let every = reads
        .titles(
            Some(&viewer),
            None,
            by_title(TitleStart::Offset(0), None, false),
        )
        .await
        .expect("every row");
    assert_eq!(names(&every), ["Alpha", "Bravo"]);
    assert_eq!(every.total, None);

    let count = reads
        .titles(
            Some(&viewer),
            None,
            by_title(TitleStart::Offset(0), Some(0), true),
        )
        .await
        .expect("count");
    assert!(count.items.is_empty());
    assert_eq!(count.total, Some(2));

    let admin = User {
        is_admin: true,
        ..user("root")
    };
    let all = reads
        .titles(
            Some(&admin),
            None,
            by_title(TitleStart::Offset(2), Some(1), true),
        )
        .await
        .expect("admin page");
    assert_eq!(names(&all), ["Charlie"]);
    assert!(all.has_more);
    assert_eq!(all.total, Some(4));
    let next = all.next.expect("a cursor after Charlie");
    let rest = reads
        .titles(
            Some(&admin),
            None,
            by_title(TitleStart::After(next.clone()), None, false),
        )
        .await
        .expect("after the cursor");
    assert_eq!(names(&rest), ["Delta"]);
    let wrong_sort = TitleRequest {
        sort: TitleSort::AddedDesc,
        ..by_title(TitleStart::After(next), None, false)
    };
    assert!(matches!(
        reads.titles(Some(&admin), None, wrong_sort).await,
        Err(ReadError::BadCursor)
    ));

    // A library's own list, inside the grants.
    let own = reads
        .titles(
            Some(&viewer),
            Some(&films.id),
            by_title(TitleStart::Offset(1), Some(5), true),
        )
        .await
        .expect("own list");
    assert_eq!(names(&own), ["Bravo"]);
    assert_eq!(own.total, Some(2));
    is_not_found(
        &reads
            .titles(
                Some(&viewer),
                Some(&more.id),
                by_title(TitleStart::Offset(0), None, false),
            )
            .await,
        "library",
    );
}
