use crate::hls;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum RequestClass {
    Manifest = 1,
    Segment = 2,
    Thumb = 4,
    #[default]
    Other = 8,
}
pub const REQ_FLAG_SINGLE_TRACK: u32 = 0x01;
pub const REQ_FLAG_SINGLE_TRACK_PER_MEDIA_TYPE: u32 = 0x02;
pub const REQ_FLAG_TIME_DEPENDENT_ON_LIVE: u32 = 0x04;
pub const REQ_FLAG_PARSE_ALL_CLIPS: u32 = 0x08;
pub const REQ_FLAG_LOOK_AHEAD_SEGMENTS: u32 = 0x10;
pub const REQ_FLAG_NO_DISCONTINUITY: u32 = 0x20;
pub const REQ_FLAG_FORCE_PLAYLIST_TYPE_VOD: u32 = 0x40;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RequestDesc {
    pub flags: u32,
    pub parse_type: u32,
    pub class: RequestClass,
    pub codecs_mask: u64,
    pub timescale: u32,
}
impl From<hls::Descriptor> for RequestDesc {
    fn from(desc: hls::Descriptor) -> Self {
        Self {
            flags: desc.flags,
            parse_type: desc.parse_type,
            class: match desc.class {
                hls::RequestClass::Manifest => RequestClass::Manifest,
                hls::RequestClass::Segment => RequestClass::Segment,
                hls::RequestClass::Other => RequestClass::Other,
            },
            codecs_mask: desc.codecs_mask,
            timescale: desc.timescale,
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetaResponse {
    pub body: Vec<u8>,
    pub content_type: String,
    pub multi_part: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RequestParams {
    pub segment_index: u32,
    pub segment_index_shift: u32,
    pub clip_index: u32,
    pub sequence_index: u32,
    pub video_track_index: u32,
    pub audio_track_index: u32,
    pub subtitle_track_index: u32,
    pub has_segment_index: bool,
}
pub const PARSE_FILE_NAME_ALLOW_CLIP_INDEX: u32 = 0x01;
