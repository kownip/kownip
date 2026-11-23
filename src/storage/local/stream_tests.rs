//! Reading an on-demand marker through the local source.
use std::sync::Arc;

use crate::storage::local;
use crate::storage::stream::{Marker, Opener, Stream};
use crate::vodengine::Error;
use std::pin::Pin;

struct CursorOpener {
    data: Vec<u8>,
    runtime: tokio::runtime::Handle,
}

impl Opener for CursorOpener {
    fn open(
        &self,
        marker: &Marker,
    ) -> Result<(Pin<Box<dyn Stream>>, tokio::runtime::Handle), String> {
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
