//! Matroska demuxing and codec helpers.
mod dts_derive;
mod hevc;

pub use dts_derive::derive_dts;
pub use hevc::complete_hevc_config;

mod defs;
pub use defs::*;

mod lacing;
sentinel!(pub ERR_BAD_DATA, "mkv: bad data");
sentinel!(pub ERR_BAD_REQUEST, "mkv: bad request");
sentinel!(pub ERR_UNKNOWN_SEGMENT_SIZE, "mkv_get_file_layout: segment size is unknown");
mod reader;
pub use reader::{get_file_layout, get_file_layout_size, FileLayout, SectionPos};
mod frames;
pub use frames::parse_all;

mod window_stream;
pub use window_stream::WindowReader;
mod demuxer;
pub use demuxer::{Demuxer, MemoryReader, MkvBaseMetadata};
pub use reader::MetadataReader;
mod extras;
#[cfg(test)]
mod metadata_tests;
pub use extras::{read_extra, Attachment, Chapter, Extra, SimpleTag, Tag};
#[cfg(test)]
mod c1_tests;
#[cfg(test)]
mod nocues_tests;
#[cfg(test)]
mod subtitle_tests;
