use std::sync::Arc;

use super::*;
use crate::progress::testenv::Env;
use crate::progress::KIND_MOVIE;

fn service(env: &Env) -> Service {
    Service::new(
        Arc::clone(&env.store),
        Arc::clone(&env.items) as Arc<dyn Items>,
    )
}

fn user() -> identity::User {
    identity::User {
        id: "local".to_string(),
        ..identity::User::default()
    }
}

fn save(position_ms: i64) -> Save {
    Save {
        position_ms,
        duration_ms: 10_000,
        ..Save::default()
    }
}

fn report(position_ms: Option<i64>) -> Report {
    Report {
        position_ms,
        duration_ms: 10_000,
        ..Report::default()
    }
}

#[tokio::test]
async fn a_save_is_watched_from_the_threshold_on() {
    let env = Env::new().await;
    let service = service(&env);
    // (position, watched) with the built-in 90 %.
    for (position, watched) in [(8_999, false), (9_000, true), (9_500, true), (10_000, true)] {
        let stored = service
            .save(&user(), "m1", save(position))
            .await
            .expect("save");
        assert_eq!(stored.position_ms, position);
        assert_eq!(stored.watched, watched, "save at {position}");
    }
}

#[tokio::test]
async fn a_report_is_watched_from_the_threshold_on() {
    let env = Env::new().await;
    let service = service(&env);
    for (position, watched) in [(8_999, false), (9_000, true), (9_500, true)] {
        let stored = service
            .report(&user(), "m1", report(Some(position)))
            .await
            .expect("report")
            .expect("stored");
        assert_eq!(stored.position_ms, position);
        assert_eq!(stored.watched, watched, "report at {position}");
    }
}

#[tokio::test]
async fn the_threshold_follows_the_settings() {
    let env = Env::new().await;
    let service = service(&env).with_thresholds(Some(Thresholds::new(5, 80)));
    let stored = service
        .report(&user(), "m1", report(Some(8_000)))
        .await
        .expect("report")
        .expect("stored");
    assert!(stored.watched);
    let stored = service
        .save(&user(), "m1", save(7_999))
        .await
        .expect("save");
    assert!(!stored.watched);
}

#[tokio::test]
async fn an_explicit_watched_wins_over_the_threshold() {
    let env = Env::new().await;
    let service = service(&env);
    let mut early = save(1_000);
    early.watched = Some(true);
    assert!(
        service
            .save(&user(), "m1", early)
            .await
            .expect("save")
            .watched
    );
    let mut late = save(9_500);
    late.watched = Some(false);
    assert!(
        !service
            .save(&user(), "m1", late)
            .await
            .expect("save")
            .watched
    );
}

#[tokio::test]
async fn a_report_without_a_position_keeps_the_bookmark() {
    let env = Env::new().await;
    let service = service(&env);
    service
        .save(&user(), "m1", save(4_000))
        .await
        .expect("save");
    env.advance(1_000);

    for position in [Some(0), None] {
        let stored = service
            .report(&user(), "m1", report(position))
            .await
            .expect("report")
            .expect("stored");
        assert_eq!(stored.position_ms, 4_000, "{position:?}");
        assert_eq!(stored.updated_at.0, 1_000, "{position:?}: nothing written");
    }
    let kept = env
        .store
        .get("local", KIND_MOVIE, "m1")
        .await
        .expect("stored");
    assert_eq!(kept.position_ms, 4_000);
}

#[tokio::test]
async fn a_report_without_a_position_keeps_watched() {
    let env = Env::new().await;
    let service = service(&env);
    service
        .save(&user(), "m1", save(10_000))
        .await
        .expect("save");
    let stored = service
        .report(&user(), "m1", report(Some(0)))
        .await
        .expect("report")
        .expect("stored");
    assert!(stored.watched);
    assert_eq!(stored.position_ms, 10_000);
}

#[tokio::test]
async fn a_later_low_report_keeps_watched_only_when_asked() {
    let env = Env::new().await;
    let service = service(&env);
    service
        .save(&user(), "m1", save(10_000))
        .await
        .expect("save");
    let kept = service
        .report(
            &user(),
            "m1",
            Report {
                keep_watched: true,
                ..report(Some(2_000))
            },
        )
        .await
        .expect("report")
        .expect("stored");
    assert!(kept.watched);
    assert_eq!(kept.position_ms, 2_000);

    let cleared = service
        .report(&user(), "m1", report(Some(3_000)))
        .await
        .expect("report")
        .expect("stored");
    assert!(!cleared.watched);

    // Nothing stored: the threshold decides.
    let fresh = service
        .report(
            &user(),
            "m2",
            Report {
                keep_watched: true,
                ..report(Some(2_000))
            },
        )
        .await
        .expect("report")
        .expect("stored");
    assert!(!fresh.watched);
}

#[tokio::test]
async fn clear_removes_the_bookmark_and_the_mark() {
    let env = Env::new().await;
    let service = service(&env);
    service
        .save(&user(), "m1", save(10_000))
        .await
        .expect("save");
    service.clear(&user(), "m1").await.expect("clear");
    assert!(matches!(
        env.store.get("local", KIND_MOVIE, "m1").await,
        Err(super::super::Error::NotFound)
    ));
    // Clearing nothing is fine; an unknown item is not found.
    service.clear(&user(), "m1").await.expect("clear again");
    assert!(matches!(
        service.clear(&user(), "nope").await,
        Err(ServiceError::ItemNotFound(_))
    ));
}

#[tokio::test]
async fn a_report_without_a_position_and_no_bookmark_stores_nothing() {
    let env = Env::new().await;
    let service = service(&env);
    let stored = service
        .report(&user(), "m1", report(Some(0)))
        .await
        .expect("report");
    assert!(stored.is_none());
    assert!(matches!(
        env.store.get("local", KIND_MOVIE, "m1").await,
        Err(super::super::Error::NotFound)
    ));
}

#[tokio::test]
async fn a_report_past_the_duration_is_the_end() {
    let env = Env::new().await;
    let service = service(&env);
    let stored = service
        .report(&user(), "m1", report(Some(10_400)))
        .await
        .expect("report")
        .expect("stored");
    assert_eq!(stored.position_ms, 10_000);
    assert!(stored.watched);
}

#[tokio::test]
async fn writes_check_the_request_the_item_and_the_file() {
    let env = Env::new().await;
    let service = service(&env);
    let refused = |result: Result<Entry, ServiceError>| result.expect_err("refused");

    let mut no_duration = save(0);
    no_duration.duration_ms = 0;
    assert!(matches!(
        refused(service.save(&user(), "m1", no_duration).await),
        ServiceError::InvalidDuration
    ));
    assert!(matches!(
        refused(service.save(&user(), "m1", save(10_001)).await),
        ServiceError::InvalidPosition
    ));
    assert!(matches!(
        service.report(&user(), "m1", report(Some(-1))).await,
        Err(ServiceError::InvalidPosition)
    ));
    assert!(matches!(
        service.report(&user(), "nope", report(Some(1_000))).await,
        Err(ServiceError::ItemNotFound(id)) if id == "nope"
    ));
    let mut other_file = report(Some(1_000));
    other_file.file_id = "ef1".to_string();
    assert!(matches!(
        service.report(&user(), "m1", other_file).await,
        Err(ServiceError::FileNotFound { .. })
    ));
    let mut own_file = report(Some(1_000));
    own_file.file_id = "f1".to_string();
    let stored = service
        .report(&user(), "m1", own_file)
        .await
        .expect("report")
        .expect("stored");
    assert_eq!(stored.video_file_id, "f1");
}

/// Lets user "local" see no library at all.
struct SeesNothing;

#[async_trait::async_trait]
impl identity::Access for SeesNothing {
    async fn libraries(&self, _: &str) -> Result<Vec<String>, identity::Error> {
        Ok(Vec::new())
    }
}

/// Puts every item in the library `lib`.
struct OneLibrary;

#[async_trait::async_trait]
impl OwnerLibraries for OneLibrary {
    async fn owner_library_id(&self, _: &str, _: &str) -> moss_catalog::Result<String> {
        Ok("lib".to_string())
    }
}

#[tokio::test]
async fn an_item_in_a_library_the_user_may_not_see_is_not_found() {
    let env = Env::new().await;
    let service = service(&env).with_access(Arc::new(SeesNothing), Arc::new(OneLibrary));
    assert!(matches!(
        service.report(&user(), "m1", report(Some(1_000))).await,
        Err(ServiceError::ItemNotFound(_))
    ));
    assert!(matches!(
        service.save(&user(), "m1", save(1_000)).await,
        Err(ServiceError::ItemNotFound(_))
    ));
}
