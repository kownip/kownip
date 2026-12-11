//! Request-hook media windows: what a segment/fragment response reports as its
//! `[start_ms, end_ms)`.
//!
//! Go fills the pair while the body is built (`response.startMS/endMS`, from
//! `(*Engine).SegmentWindow` for a remux and `httpx.TranscodeWindow` for a `-q`
//! stream) and reports zero when there is no response at all. The port used to
//! recompute the window after dispatch, always on the nominal grid, so an
//! aligned (fMP4 / non-AVC HLS) segment reported a window its bytes did not
//! cover, and a failed dispatch still reported one.
use super::*;
use crate::media;
use std::sync::{Arc, Mutex};

/// A synthetic video track: `frames` frames of 100 ms each (10 fps), with a
/// key frame every `key_frame_every` frames, so key frames land on exact
/// millisecond boundaries and a grid that snaps to them is visible directly.
fn synthetic_video(frames: usize, key_frame_every: usize) -> media::Track {
    let mut track = media::Track::default();
    track.media_info.media_type = media::MediaType::Video;
    track.media_info.codec_id = media::CodecId::AVC;
    track.media_info.timescale = 1000;
    track.media_info.duration = (frames as u64) * 100;
    track.media_info.full_duration = (frames as u64) * 100;
    track.frames = (0..frames)
        .map(|i| media::Frame {
            duration: 100,
            key_frame: u32::from(i % key_frame_every == 0),
            ..Default::default()
        })
        .collect();
    track.total_frames_duration = (frames as u64) * 100;
    track
}

fn asset_with(tracks: Vec<media::Track>, duration_millis: u64) -> Asset {
    Asset {
        id: "grid.mp4".into(),
        version: String::new(),
        file_size: 1,
        mod_time: crate::gotime::Time::zero(),
        data: Vec::new(),
        frame_window: Vec::new(),
        has_stss: true,
        format: media::FormatId::MP4,
        doc_type: Vec::new(),
        tracks,
        duration_millis,
        subtitle: None,
        subtitle_docs: std::collections::HashMap::new(),
        index_presence: Default::default(),
        mkv_lazy: None,
        frame_marks: Default::default(),
    }
}

fn engine() -> Arc<Engine> {
    struct Empty;
    impl crate::source::Source for Empty {
        fn open(
            &self,
            _: &crate::context::Context,
            _: &crate::source::Id,
        ) -> crate::error::Result<Box<dyn crate::source::File>> {
            Err(crate::source::ERR_NOT_FOUND.clone())
        }
    }
    Arc::new(Engine::new(Arc::new(Empty), 4000).unwrap())
}

fn engine_with_hook(
    corpus: &std::ffi::OsStr,
    events: Arc<Mutex<Vec<RequestEvent>>>,
) -> Arc<Engine> {
    let mut engine = Engine::new(
        Arc::new(crate::source::DirSource::new(
            corpus.to_string_lossy().into_owned(),
        )),
        4000,
    )
    .unwrap();
    engine.set_on_request(Arc::new(move |event| {
        events.lock().unwrap().push(event.clone())
    }));
    Arc::new(engine)
}
