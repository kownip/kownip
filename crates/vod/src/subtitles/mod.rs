//! Subtitle conversion and sidecar generation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Block {
    pub start_ms: i64,
    pub duration_ms: i64,
    pub data: Vec<u8>,
}
pub const MAX_CUES: usize = 20_000;
pub const MAX_CUE_BYTES: usize = 16 << 20;
mod pgs_file;
pub use pgs_file::*;
mod ass_file;
pub use ass_file::*;
mod vtt;
pub use vtt::*;
mod convert;
pub use convert::*;
