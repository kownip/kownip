//! vod: a video-on-demand engine that serves HLS and DASH from MP4, MKV and
//! WebM files by remuxing. Rust port of the Go implementation.
#![forbid(unsafe_code)]
#![allow(non_upper_case_globals, non_snake_case, dead_code)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::type_complexity)]

#[macro_use]
pub mod error;
pub mod capability;
pub mod codec;
pub mod context;
pub mod ebml;
pub mod gofmt;
pub mod gotime;
pub mod media;
pub mod source;
pub mod verr;

pub mod mp4;

pub mod mkv;
pub mod segment;
