use serde_json::json;

use super::*;
use crate::external::callback::{Kind, Refusal};
use crate::external::resolve::Done;
use crate::external::store::UnknownUsers;
use crate::external::testkit::{kit, Kit, PUBLIC};
use moss_platform::timestamp::HOUR;

/// A user with a password and an open session: (user id, session id).
async fn signed_in_user(k: &Kit, name: &str) -> (String, String) {
    let user = k
        .users
        .create(name, name, "correct horse battery", false)
        .await
        .unwrap();
    let session = k.users.create_session(&user.id, HOUR).await.unwrap();
    (user.id, session.session.id)
}

/// Records the users whose other sign-ins (the apps' refresh tokens) were
/// ended.
#[derive(Default)]
struct AppsSignedOut(std::sync::Mutex<Vec<String>>);

#[async_trait::async_trait]
impl crate::users::SessionsRevoked for AppsSignedOut {
    async fn sessions_revoked(&self, user_id: &str) -> crate::users::Result<()> {
        self.0.lock().unwrap().push(user_id.to_string());
        Ok(())
    }
}

/// Puts the recorder on the kit's users.
fn watch_apps(k: &Kit) -> std::sync::Arc<AppsSignedOut> {
    let hook = std::sync::Arc::new(AppsSignedOut::default());
    k.users.on_sessions_revoked(hook.clone());
    hook
}

/// A whole link flow of `sub` for the user and session.
async fn link(k: &Kit, user: &str, session: &str, sub: &str) -> std::result::Result<Done, Refusal> {
    let started = k
        .service
        .start_link(user, session, &k.provider_id, Some(PUBLIC), None)
        .await
        .unwrap();
    let params = k.at_provider(&started, sub, json!({"email": "a@example.com"}));
    let (kind, checked) = k.callback(&started, &params).await;
    assert_eq!(kind, Kind::Link);
    k.service.finish(checked?).await.unwrap()
}

#[tokio::test]
async fn unlinking_keeps_a_way_in() {
    let k = kit(UnknownUsers::Create).await;
    // Made by the provider: no password, only the link.
    let checked = k.checked("carol-sub", json!({})).await.unwrap();
    let carol = match k.service.finish(checked).await.unwrap() {
        Ok(Done::SignedIn { user, .. }) => user.id,
        other => panic!("{other:?}"),
    };
    let link_id = k.service.links_of(&carol).await.unwrap()[0].id.clone();
    assert!(matches!(
        k.service.unlink(&carol, &link_id, Remover::Owner).await,
        Err(Error::LastSignInMethod)
    ));
    assert_eq!(k.service.links_of(&carol).await.unwrap().len(), 1);
    // Another user cannot name it.
    let (dave, _) = signed_in_user(&k, "dave").await;
    assert!(matches!(
        k.service.unlink(&dave, &link_id, Remover::Owner).await,
        Err(Error::NotFound)
    ));
    // An admin may remove it; the user then needs a sign-in code.
    k.service
        .unlink(&carol, &link_id, Remover::Admin("root"))
        .await
        .unwrap();
    assert!(k.service.links_of(&carol).await.unwrap().is_empty());

    // With a password left, a person may unlink their own.
    let (erin, session) = signed_in_user(&k, "erin").await;
    link(&k, &erin, &session, "erin-sub").await.unwrap();
    let link_id = k.service.links_of(&erin).await.unwrap()[0].id.clone();
    k.service
        .unlink(&erin, &link_id, Remover::Owner)
        .await
        .unwrap();
    assert!(matches!(
        k.service.unlink(&erin, &link_id, Remover::Owner).await,
        Err(Error::NotFound)
    ));
}

fn prompt_of(url: &str) -> Option<String> {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == "prompt")
        .map(|(_, v)| v.into_owned())
}

#[tokio::test]
async fn only_a_link_asks_the_provider_to_pick_an_account() {
    let k = kit(UnknownUsers::Refuse).await;
    let (alice, session) = signed_in_user(&k, "alice").await;
    let link = k
        .service
        .start_link(&alice, &session, &k.provider_id, Some(PUBLIC), None)
        .await
        .unwrap();
    assert_eq!(
        prompt_of(&link.redirect_to).as_deref(),
        Some("select_account")
    );
    assert_eq!(prompt_of(&k.start().await.redirect_to), None);
}

#[tokio::test]
async fn an_admin_unlink_ends_the_sessions_the_link_made() {
    let k = kit(UnknownUsers::Create).await;
    let checked = k.checked("carol-sub", json!({})).await.unwrap();
    let (carol, link_id) = match k.service.finish(checked).await.unwrap() {
        Ok(Done::SignedIn { user, link_id, .. }) => (user.id, link_id),
        other => panic!("{other:?}"),
    };
    let through_link = k
        .users
        .create_session_through(&carol, HOUR, Some(&link_id))
        .await
        .unwrap();
    let other_way = k.users.create_session(&carol, HOUR).await.unwrap();
    let mut ended = k.users.subscribe_ended();

    let apps = watch_apps(&k);
    k.service
        .unlink(&carol, &link_id, Remover::Admin("root"))
        .await
        .unwrap();
    // The apps the account signed in to are signed out too.
    assert_eq!(*apps.0.lock().unwrap(), vec![carol.clone()]);
    assert!(!k
        .users
        .session_open(&through_link.session.id)
        .await
        .unwrap());
    assert!(k.users.session_open(&other_way.session.id).await.unwrap());
    assert_eq!(
        ended.try_recv().unwrap(),
        moss_platform::identity::SessionEnd::Session(through_link.session.id.clone())
    );
}

#[tokio::test]
async fn unlinking_ones_own_keeps_the_sessions() {
    let k = kit(UnknownUsers::Refuse).await;
    let (erin, session) = signed_in_user(&k, "erin").await;
    link(&k, &erin, &session, "erin-sub").await.unwrap();
    let link_id = k.service.links_of(&erin).await.unwrap()[0].id.clone();
    let through_link = k
        .users
        .create_session_through(&erin, HOUR, Some(&link_id))
        .await
        .unwrap();
    let apps = watch_apps(&k);
    k.service
        .unlink(&erin, &link_id, Remover::Owner)
        .await
        .unwrap();
    assert!(apps.0.lock().unwrap().is_empty(), "the apps stay signed in");
    assert!(k
        .users
        .session_open(&through_link.session.id)
        .await
        .unwrap());
    // It no longer points at the deleted link.
    let row =
        k.db.query("SELECT signin_link_id FROM auth_sessions WHERE id = ?")
            .bind(through_link.session.id.clone())
            .fetch_one(k.db.db())
            .await
            .unwrap();
    assert_eq!(row.get::<Option<String>>("signin_link_id").unwrap(), None);
}

#[tokio::test]
async fn deleting_the_provider_ends_the_sessions_its_links_made() {
    let k = kit(UnknownUsers::Refuse).await;
    let (erin, session) = signed_in_user(&k, "erin").await;
    link(&k, &erin, &session, "erin-sub").await.unwrap();
    let link_id = k.service.links_of(&erin).await.unwrap()[0].id.clone();
    let through_link = k
        .users
        .create_session_through(&erin, HOUR, Some(&link_id))
        .await
        .unwrap();
    let mut ended = k.users.subscribe_ended();

    // Erin keeps her password, so the delete needs no ?dependents=remove.
    let apps = watch_apps(&k);
    k.service
        .delete(&k.provider_id, false, "root")
        .await
        .unwrap();
    assert_eq!(*apps.0.lock().unwrap(), vec![erin.clone()]);
    assert!(!k
        .users
        .session_open(&through_link.session.id)
        .await
        .unwrap());
    assert!(k.users.session_open(&session).await.unwrap());
    assert_eq!(
        ended.try_recv().unwrap(),
        moss_platform::identity::SessionEnd::Session(through_link.session.id.clone())
    );
}
