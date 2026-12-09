//! Input types for the MP4 writer, from internal/mp4/writer.go.
use crate::media;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InitSegmentMode {
    #[default]
    Dash,
    HlsFmp4,
    MultiTrack,
}
#[derive(Clone, Debug, Default)]
pub struct InitSegmentParams {
    pub tracks: Vec<media::Track>,
    pub version: u32,
    pub duration_millis: u64,
    pub mode: InitSegmentMode,
}
#[derive(Clone, Debug, Default)]
pub struct FragmentTrack {
    pub info: media::MediaInfo,
    pub frames: Vec<media::Frame>,
    pub first_frame_index: u32,
    pub total_frame_count: u32,
    pub total_frame_size: u64,
    pub total_frames_duration: u64,
    pub earliest_presentation_time: u64,
}
#[derive(Clone, Debug, Default)]
pub struct FragmentParams {
    pub segment_index: u32,
    pub version: u32,
    pub tracks: Vec<FragmentTrack>,
    pub sample_description_index: u32,
    pub earliest_presentation_time: u64,
    pub initial_pts_delay: u32,
}
pub trait SampleReader {
    /// The bytes of `f`, borrowed from the reader.
    fn read_frame(&self, f: &media::Frame) -> Result<&[u8], crate::error::Error>;
}
