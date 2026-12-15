use std::collections::BTreeMap;

use super::*;
use moss_platform::identity::User;
use moss_platform::timestamp::Duration;

fn user(id: &str) -> CurrentUser {
    CurrentUser(User {
        id: id.to_string(),
        username: id.to_string(),
        ..User::default()
    })
}

fn open(registry: &Registry, user: &str, file: &str, mode: &str, now: Timestamp) -> String {
    let mut session = sessions::Session::default();
    session.user.id = user.to_string();
    session.file_id = file.to_string();
    session.mode = mode.to_string();
    session.expires_at = now.add(Duration(3600 * 1_000_000_000));
    registry.start(session, now)
}

/// The last viewer of a transcoded file releases its runs; a viewer with
/// company, a remux and another user's session do not.
#[tokio::test]
async fn stop_releases_only_after_the_last_transcode_viewer() {
    let now = Timestamp(1_793_275_200_000);
    let registry = Arc::new(Registry::new(
        Duration(30 * 1_000_000_000),
        Duration(300 * 1_000_000_000),
    ));
    let engine = Arc::new(moss_mock::vod::new(BTreeMap::new()).build());
    let h = Arc::new(
        PlaybackStop::new(Arc::clone(&registry), engine.clone()).with_clock(Arc::new(move || now)),
    );
    let ada_1 = open(&registry, "ada", "f1", "transcode", now);
    let ada_2 = open(&registry, "ada", "f1", "transcode", now);
    let bo = open(&registry, "bo", "f2", "remux", now);

    let status = |r: Result<Response, Failure>| match r {
        Ok(response) => response.status().as_u16(),
        Err(failure) => axum::response::IntoResponse::into_response(failure)
            .status()
            .as_u16(),
    };
    let call = |who: &str, id: &str| stop(State(Arc::clone(&h)), user(who), Path(id.to_string()));

    assert_eq!(
        status(call("bo", &ada_1).await),
        404,
        "another user's session"
    );
    assert_eq!(status(call("ada", &ada_1).await), 204);
    assert!(engine.released().is_empty(), "ada still plays f1 elsewhere");
    assert_eq!(status(call("ada", &ada_1).await), 404, "already stopped");
    assert_eq!(status(call("ada", &ada_2).await), 204);
    assert_eq!(engine.released(), vec!["f1".to_string()]);
    assert_eq!(status(call("bo", &bo).await), 204);
    assert_eq!(
        engine.released(),
        vec!["f1".to_string()],
        "a remux has no runs"
    );
}
