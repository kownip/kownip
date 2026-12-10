//! The scan against the metadata refresh: a show's rows as the scan makes
//! them and a refresh merges them (moved from the metadata tests, which
//! cannot reach the scan from their crate).

use std::sync::Arc;

use moss_metadata::testing::{breaking_bad_provider, outcome_of, Fixture};
use moss_metadata::Outcome;
use moss_platform::timestamp::Timestamp;

/// CT1: a second folder of a show that the scan could not put on the
/// show's row (another year in its name) gets a row of its own; when its
/// refresh matches the same title, that row merges into the first one, with
/// its episode and file.
#[tokio::test]
async fn a_second_folder_of_a_series_merges_into_the_first_row() {
    let fixture = Fixture::new(moss_catalog::KIND_SHOWS).await;
    let service = fixture.service(breaking_bad_provider());
    let file_at = |owner: String, rel: &'static str| {
        let lib = fixture.lib.id.clone();
        let store = Arc::clone(&fixture.store);
        async move {
            let mut file = moss_catalog::VideoFile {
                owner_kind: moss_catalog::OWNER_EPISODE.to_string(),
                owner_id: owner,
                library_id: lib,
                rel_path: rel.to_string(),
                size: 100,
                mtime: Timestamp(1_000),
                version: "v1".to_string(),
                ..moss_catalog::VideoFile::default()
            };
            store
                .save_video_file(&mut file, &mut [])
                .await
                .expect("file");
            file
        }
    };

    // The first folder, scanned and matched.
    let mut index = crate::scan::shows::ShowIndex::new(Arc::clone(&fixture.store), &fixture.lib.id);
    let first_rel = "Breaking Bad (2008)/Season 01/Breaking Bad - S01E01.mkv";
    let pilot = index
        .owner_for(first_rel)
        .await
        .expect("scan")
        .expect("owner");
    let first_file = file_at(pilot.id.clone(), first_rel).await;
    let first = index.created.first().cloned().expect("first series");
    assert_eq!(
        outcome_of(&service, &first, true)
            .await
            .expect("refresh first"),
        Outcome::Matched
    );

    // The second folder names another year: the scan makes a second row.
    let mut index = crate::scan::shows::ShowIndex::new(Arc::clone(&fixture.store), &fixture.lib.id);
    let second_rel = "Breaking Bad (2009)/Season 01/Breaking Bad - S01E02.mkv";
    let owner = index
        .owner_for(second_rel)
        .await
        .expect("scan")
        .expect("owner");
    let second_file = file_at(owner.id.clone(), second_rel).await;
    let second = index.created.first().cloned().expect("second series");
    assert_ne!(second, first);

    // Its refresh matches the same title: it merges into the first row.
    assert_eq!(
        outcome_of(&service, &second, true)
            .await
            .expect("refresh second"),
        Outcome::Matched
    );
    assert!(matches!(
        fixture.store.get_series(&second).await,
        Err(moss_catalog::Error::NotFound)
    ));
    let all = fixture
        .store
        .list_series(&fixture.lib.id)
        .await
        .expect("series");
    let ids: Vec<&str> = all.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, [first.as_str()], "one row for the show");
    for (file, number) in [(&first_file, 1), (&second_file, 2)] {
        let owner = fixture
            .store
            .get_video_file(&file.id)
            .await
            .expect("file")
            .owner_id;
        let episode = fixture.store.get_episode(&owner).await.expect("episode");
        assert_eq!(
            episode.series_id, first,
            "{} is on the first row",
            file.rel_path
        );
        assert_eq!(episode.number, number);
    }
    let seasons = fixture.store.list_seasons(&first).await.expect("seasons");
    assert_eq!(seasons.len(), 1);
    let episodes = fixture
        .store
        .list_episodes(&seasons[0].id)
        .await
        .expect("episodes");
    let titles: Vec<&str> = episodes.iter().map(|e| e.title.as_str()).collect();
    assert_eq!(titles, ["Pilot", "Cat's in the Bag..."]);

    // The scan that made the second row goes on in that folder after the
    // merge: the next file goes on the first row, and no row is made.
    let third_rel = "Breaking Bad (2009)/Season 01/Breaking Bad - S01E03.mkv";
    let owner = index
        .owner_for(third_rel)
        .await
        .expect("scan")
        .expect("owner");
    let episode = fixture.store.get_episode(&owner.id).await.expect("episode");
    assert_eq!(episode.series_id, first);
    assert_eq!(index.created, std::slice::from_ref(&second), "no third row");
    file_at(owner.id.clone(), third_rel).await;
    // So does a later scan.
    let mut later = crate::scan::shows::ShowIndex::new(Arc::clone(&fixture.store), &fixture.lib.id);
    let owner = later
        .owner_for("Breaking Bad (2009)/Season 01/Breaking Bad - S01E04.mkv")
        .await
        .expect("scan")
        .expect("owner");
    let episode = fixture.store.get_episode(&owner.id).await.expect("episode");
    assert_eq!(episode.series_id, first);
    assert!(later.created.is_empty(), "no new row");
    let _ = fixture.db;
}
