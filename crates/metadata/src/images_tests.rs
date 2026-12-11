//! The image download tests: ports of `images_test.go`, over the scripted
//! provider and a local media server.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::store::Store as MetadataStore;
use super::*;
use crate::testing::{dune_art_provider, fixed_now, MediaServer, ScriptedProvider};

// --- art shared through the metadata row ----------------------------------

fn token() -> CancellationToken {
    CancellationToken::new()
}

/// A service over the real catalog store of `env`, writing into its data
/// directory, with `provider` as its one provider.
fn env_service(env: &moss_catalog::testing::Env, provider: ScriptedProvider) -> Service {
    env_service_at(env, provider, fixed_now)
}

fn env_service_at(
    env: &moss_catalog::testing::Env,
    provider: ScriptedProvider,
    now: fn() -> Timestamp,
) -> Service {
    Service::new(
        Arc::clone(&env.store) as Arc<dyn MetadataStore>,
        vec![Arc::new(provider) as Arc<dyn Provider>],
        super::ServiceConfig {
            data_dir: env.data_dir.to_string_lossy().into_owned(),
            now: Some(Arc::new(now)),
            ..super::ServiceConfig::default()
        },
    )
    .expect("service")
}

// --- art of a requested title ---------------------------------------------

#[tokio::test]
async fn requested_title_art_failure_leaves_it_absent() {
    let env = moss_catalog::testing::env().await;
    let server = MediaServer::start().await;
    let mut provider = dune_art_provider(&server);
    provider.infos.get_mut("1").unwrap().posters = vec![ImageRef {
        url: format!("{}/missing", server.url),
        ..ImageRef::default()
    }];
    let service = env_service(&env, provider);
    let mut hit = moss_catalog::TitleMetadata {
        kind: moss_catalog::TITLE_MOVIE.into(),
        provider: "tmdb".into(),
        provider_id: "1".into(),
        title: "Dune".into(),
        ..moss_catalog::TitleMetadata::default()
    };
    env.store.upsert_title_metadata(&mut hit).await.unwrap();
    service
        .store_title_art(&hit.id, &token())
        .await
        .expect("a failed download is logged, not returned");
    let kinds = env
        .store
        .metadata_image_kinds(
            &[hit.id.as_str()],
            // The kinds store_title_art downloads.
            &[
                moss_catalog::IMAGE_POSTER,
                moss_catalog::IMAGE_BACKDROP,
                moss_catalog::IMAGE_LOGO,
            ],
        )
        .await
        .unwrap();
    assert_eq!(
        kinds.get(&hit.id).map(Vec::as_slice),
        Some(["backdrop".to_string(), "logo".into()].as_slice())
    );
    // A title the provider cannot describe is an error for the task to log.
    let service = env_service(&env, ScriptedProvider::new("tmdb"));
    let mut other = moss_catalog::TitleMetadata {
        kind: moss_catalog::TITLE_MOVIE.into(),
        provider: "tmdb".into(),
        provider_id: "2".into(),
        title: "Other".into(),
        ..moss_catalog::TitleMetadata::default()
    };
    env.store.upsert_title_metadata(&mut other).await.unwrap();
    assert!(service.store_title_art(&other.id, &token()).await.is_err());
}
