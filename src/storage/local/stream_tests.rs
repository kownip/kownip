//! Reading an on-demand marker through the local source.
use std::sync::Arc;

use crate::storage::local;
use crate::storage::stream::{Marker, OpenError, Opener, Stream, Unavailable};
use crate::vodengine::Error;
use std::pin::Pin;

/// Serves a marker for file 3 of a torrent from `data` in memory.
pub(crate) struct CursorOpener {
    pub(crate) data: Vec<u8>,
    pub(crate) runtime: tokio::runtime::Handle,
}

#[async_trait::async_trait]
impl Opener for CursorOpener {
    async fn check(&self, _marker: &Marker) -> Result<(), Unavailable> {
        Ok(())
    }

    fn open(
        &self,
        marker: &Marker,
    ) -> Result<(Pin<Box<dyn Stream>>, tokio::runtime::Handle), OpenError> {
        assert!(matches!(marker, Marker::Torrent { file: 3, .. }));
        Ok((
            Box::pin(std::io::Cursor::new(self.data.clone())),
            self.runtime.clone(),
        ))
    }
}

#[test]
fn local_storage_reads_a_marker_through_the_opener() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let data: Vec<u8> = (0..5000u32).map(|i| (i % 199) as u8).collect();
    let root = tempfile::tempdir().unwrap();
    let marker = Marker::Torrent {
        hash: "abc".into(),
        file: 3,
        size: data.len() as u64,
        name: "x.mkv".into(),
    };
    std::fs::write(
        root.path().join("Film.kownip-stream"),
        serde_json::to_string(&marker).unwrap(),
    )
    .unwrap();
    let source = local::new(Arc::new(local::Fixed::new([(
        "f1".to_string(),
        root.path().to_str().unwrap().to_string(),
        "Film.kownip-stream".to_string(),
    )])))
    .with_opener(Arc::new(CursorOpener {
        data: data.clone(),
        runtime: rt.handle().clone(),
    }));
    let ctx = vod::context::Context::background();
    let file = vod::source::Source::open(&source, &ctx, &vod::source::Id::from("f1")).unwrap();
    assert_eq!(file.size(), data.len() as i64);
    assert_eq!(file.version(), marker.version());
    let mut buf = vec![0u8; 100];
    let (n, err) = file.read_at(&mut buf, 1000);
    assert_eq!((n, err.is_none()), (100, true));
    assert_eq!(buf, data[1000..1100]);
    let (n, err): (usize, Option<Error>) = file.read_at(&mut buf, 4950);
    assert_eq!(n, 50);
    assert!(err.is_some(), "a short read reports EOF");
}

/// A read made for vod stops when vod's read context for the thread is
/// cancelled, and only then: a load several requests share keeps reading
/// after the request that started it went away. Outside vod the thread's
/// read cancellation applies.
#[test]
fn reads_for_vod_follow_the_vod_read_context() {
    use crate::storage::stream::with_read_cancel;
    use vod::source::with_read_context;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let data: Vec<u8> = (0..5000u32).map(|i| (i % 199) as u8).collect();
    let root = tempfile::tempdir().unwrap();
    let marker = Marker::Torrent {
        hash: "abc".into(),
        file: 3,
        size: data.len() as u64,
        name: "x.mkv".into(),
    };
    std::fs::write(
        root.path().join("Film.kownip-stream"),
        serde_json::to_string(&marker).unwrap(),
    )
    .unwrap();
    let source = local::new(Arc::new(local::Fixed::new([(
        "f1".to_string(),
        root.path().to_str().unwrap().to_string(),
        "Film.kownip-stream".to_string(),
    )])))
    .with_opener(Arc::new(CursorOpener {
        data: data.clone(),
        runtime: rt.handle().clone(),
    }));
    let background = vod::context::Context::background();
    let file =
        vod::source::Source::open(&source, &background, &vod::source::Id::from("f1")).unwrap();
    let mut buf = vec![0u8; 100];
    let fired = tokio_util::sync::CancellationToken::new();
    fired.cancel();

    // A live vod read context reads, whatever the thread's cancellation.
    let (live, _cancel_live) = background.with_cancel();
    let (n, err) = with_read_cancel(fired.clone(), || {
        with_read_context(&live, || file.read_at(&mut buf, 1000))
    });
    assert_eq!((n, err.is_none()), (100, true));
    assert_eq!(buf, data[1000..1100]);

    // A cancelled one stops the read.
    let (gone, cancel_gone) = background.with_cancel();
    cancel_gone.cancel();
    let (n, err) = with_read_context(&gone, || file.read_at(&mut buf, 2000));
    assert_eq!(n, 0);
    assert!(err.unwrap().message().contains("the read was cancelled"));

    // Outside vod, the thread's cancellation applies.
    let (n, err) = with_read_cancel(fired, || file.read_at(&mut buf, 3000));
    assert_eq!(n, 0);
    assert!(err.unwrap().message().contains("the read was cancelled"));
}

/// A download that delivers 1 KiB every 5 ms and counts what it delivered.
struct SlowStream {
    pos: u64,
    read: Arc<std::sync::atomic::AtomicUsize>,
    sleep: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl tokio::io::AsyncRead for SlowStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let this = &mut *self;
        let sleep = this.sleep.get_or_insert_with(|| {
            Box::pin(tokio::time::sleep(std::time::Duration::from_millis(5)))
        });
        std::task::ready!(std::future::Future::poll(sleep.as_mut(), cx));
        this.sleep = None;
        let n = buf.remaining().min(1024);
        buf.put_slice(&vec![0u8; n]);
        this.pos += n as u64;
        this.read.fetch_add(n, std::sync::atomic::Ordering::SeqCst);
        std::task::Poll::Ready(Ok(()))
    }
}

impl tokio::io::AsyncSeek for SlowStream {
    fn start_seek(mut self: Pin<&mut Self>, to: std::io::SeekFrom) -> std::io::Result<()> {
        if let std::io::SeekFrom::Start(at) = to {
            self.pos = at;
        }
        Ok(())
    }
    fn poll_complete(
        self: Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<u64>> {
        std::task::Poll::Ready(Ok(self.pos))
    }
}

impl Stream for SlowStream {}

/// Opens a [`SlowStream`] for any marker; `read` counts the bytes delivered.
pub(crate) struct SlowOpener {
    pub(crate) read: Arc<std::sync::atomic::AtomicUsize>,
    pub(crate) runtime: tokio::runtime::Handle,
}

#[async_trait::async_trait]
impl Opener for SlowOpener {
    async fn check(&self, _marker: &Marker) -> Result<(), Unavailable> {
        Ok(())
    }

    fn open(
        &self,
        _marker: &Marker,
    ) -> Result<(Pin<Box<dyn Stream>>, tokio::runtime::Handle), OpenError> {
        Ok((
            Box::pin(SlowStream {
                pos: 0,
                read: Arc::clone(&self.read),
                sleep: None,
            }),
            self.runtime.clone(),
        ))
    }
}

/// When the client goes away, axum drops the request future; the vod build
/// behind it (still on its blocking thread) stops reading the download.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropping_a_serve_stops_reading_the_download() {
    use crate::vodengine::Engine as _;
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::Duration;

    let root = tempfile::tempdir().unwrap();
    let marker = Marker::Torrent {
        hash: "abc".into(),
        file: 0,
        size: 1 << 30,
        name: "Slow.mkv".into(),
    };
    std::fs::write(
        root.path().join("Slow.kownip-stream"),
        serde_json::to_string(&marker).unwrap(),
    )
    .unwrap();
    let read = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let source = local::new(Arc::new(local::Fixed::new([(
        "f1".to_string(),
        root.path().to_str().unwrap().to_string(),
        "Slow.kownip-stream".to_string(),
    )])))
    .with_opener(Arc::new(SlowOpener {
        read: Arc::clone(&read),
        runtime: tokio::runtime::Handle::current(),
    }));
    let engine = crate::vodengine::adapter::open_engine(crate::vodengine::adapter::EngineOptions {
        source: Arc::new(source),
        ..crate::vodengine::adapter::EngineOptions::default()
    })
    .unwrap();

    let request = crate::vodengine::VodRequest {
        method: "GET".into(),
        path: "/hls/f1/master.m3u8".into(),
        ..crate::vodengine::VodRequest::default()
    };
    // The client gives up before the answer is built: the future is dropped.
    let got = tokio::time::timeout(Duration::from_millis(100), engine.serve(request)).await;
    assert!(got.is_err(), "the answer was built");

    // The head read alone takes far longer than the wait, so a build that was
    // not stopped keeps the count rising.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let at = read.load(SeqCst);
    assert!(at > 0, "the build never read");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        read.load(SeqCst),
        at,
        "the download kept being read after the client went away"
    );
}
