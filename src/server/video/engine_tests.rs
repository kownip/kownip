//! The `/video/` mount over the real engine (moss_vodengine::adapter): it needs
//! the server and playback, so it lives here rather than in the engine crate.

use moss_vodengine::{adapter, Context, File, Id, Result, Source, ERR_NOT_FOUND};

/// A source with no media that records the ids vod asks for.
#[derive(Default)]
struct Asked(std::sync::Mutex<Vec<String>>);

impl Source for Asked {
    fn open(&self, _ctx: &Context, id: &Id) -> Result<Box<dyn File>> {
        self.0.lock().unwrap().push(format!("{id:?}"));
        Err((*ERR_NOT_FOUND).clone())
    }
}

/// The `/video/` mount over the real engine: a signed link makes vod open its
/// own file only, however the path steps away from it. Nothing before the
/// mount cleans a path.
#[tokio::test]
async fn a_signed_link_opens_only_its_own_file() {
    use moss_platform::timestamp::{Timestamp, HOUR};
    use std::sync::Arc;
    use tower::ServiceExt as _;

    let asked = Arc::new(Asked::default());
    let engine = adapter::engine_over_source(Arc::clone(&asked) as Arc<dyn Source>);
    let engine = Arc::new(adapter::VodAdapter::new(engine.expect("engine")));
    let key = moss_platform::secrets::Secret::new("test-signing-key-0123456789");
    let signer = Arc::new(crate::playback::signedlink::Signer::new(&key).expect("signer"));
    let counter = crate::playback::mediabytes::Counter::new(None);
    let mut mux = moss_platform::api::Mux::new();
    Arc::new(crate::server::video::VideoMount::new(
        Arc::clone(&signer),
        engine,
        counter,
        None,
    ))
    .routes(&mut mux);
    let router = mux.router();
    let token = signer.issue("own", HOUR, Timestamp::now());
    let get = |path: String| {
        let request = http::Request::builder()
            .uri(format!("/video/{token}{path}"))
            .body(axum::body::Body::empty())
            .expect("request");
        let router = router.clone();
        async move { router.oneshot(request).await.expect("response").status() }
    };

    assert_eq!(get("/hls/own/master.m3u8".to_string()).await, 404);
    let own = asked.0.lock().unwrap().clone();
    assert!(!own.is_empty(), "the good path reaches the source");
    asked.0.lock().unwrap().clear();

    for step in [
        "/../",
        "/%2e%2e/",
        "/..%2f",
        "%2f..%2f",
        "//../",
        "/./../",
        "/x/../../",
        "%2f%2e%2e%2f",
    ] {
        for path in [
            format!("/hls/own{step}other/master.m3u8"),
            format!("/hls{step}hls/other/master.m3u8"),
            format!("{step}hls/other/master.m3u8"),
        ] {
            let status = get(path.clone()).await;
            assert!(
                matches!(status.as_u16(), 401 | 403 | 404),
                "{path}: {status}"
            );
        }
    }
    assert_eq!(get("/hls/own//master.m3u8".to_string()).await, 404);
    assert_eq!(*asked.0.lock().unwrap(), Vec::<String>::new());
}
