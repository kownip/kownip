use super::not_found;
use crate::{
    error::{Error, Result, EOF},
    media::READ_FLAG_ALLOW_EMPTY_READ,
    source::{File, ERR_CHANGED},
};
use std::sync::atomic::{AtomicU64, Ordering};

/// Counts bytes read for metadata and media samples independently.
#[derive(Default)]
pub struct ReadCounters {
    metadata: AtomicU64,
    sample: AtomicU64,
}
impl ReadCounters {
    pub fn read_at(
        &self,
        file: &dyn File,
        offset: u64,
        size: u64,
        sample: bool,
        flags: u32,
    ) -> Result<Vec<u8>> {
        let allow_empty = flags & READ_FLAG_ALLOW_EMPTY_READ != 0;
        if size == 0 {
            return if allow_empty {
                Ok(Vec::new())
            } else {
                Err(not_found(format!("empty read at offset {offset}")))
            };
        }
        let mut buf = vec![0; size as usize];
        let (n, error) = file.read_at(&mut buf, offset as i64);
        if let Some(error) = error.as_ref() {
            if !error.same(&EOF) {
                if error.is(&ERR_CHANGED) {
                    return Err(error.clone());
                }
                return Err(not_found(format!(
                    "failed to read at offset {offset}: {error}"
                )));
            }
            if n == 0 && !allow_empty {
                return Err(not_found(format!(
                    "failed to read at offset {offset}: end of file"
                )));
            }
        }
        buf.truncate(n);
        if sample {
            self.sample.fetch_add(n as u64, Ordering::Relaxed);
        } else {
            self.metadata.fetch_add(n as u64, Ordering::Relaxed);
        }
        Ok(buf)
    }
    /// Reads the identification head with the Go engine's short-read handling.
    pub fn read_head(&self, file: &dyn File, id: &crate::source::Id) -> Result<Vec<u8>> {
        let mut head = vec![0; file.size().min(64 << 10) as usize];
        if !head.is_empty() {
            let (n, error) = file.read_at(&mut head, 0);
            if n == 0 {
                if let Some(error) = error {
                    if error.is(&ERR_CHANGED) {
                        return Err(error);
                    }
                    return Err(not_found(format!(
                        "failed to open {}",
                        crate::gofmt::quote_bytes(id.as_bytes())
                    )));
                }
            }
            head.truncate(n);
        }
        self.metadata
            .fetch_add(head.len() as u64, Ordering::Relaxed);
        Ok(head)
    }
    pub fn read_bytes(&self) -> (u64, u64) {
        (
            self.metadata.load(Ordering::Relaxed),
            self.sample.load(Ordering::Relaxed),
        )
    }
    pub fn reset(&self) {
        self.metadata.store(0, Ordering::Relaxed);
        self.sample.store(0, Ordering::Relaxed);
    }
}

/// Supplies an MKV frame window while reusing bytes from the identification head.
pub struct FrameWindowReader<'a> {
    pub counters: &'a ReadCounters,
    pub file: &'a dyn File,
    pub offset: u64,
    pub size: u64,
    pub head: &'a [u8],
}
impl crate::mkv::WindowReader for FrameWindowReader<'_> {
    fn read_window(&mut self, dst: &mut [u8], offset: u64) -> Result<usize> {
        let end = self.offset.wrapping_add(self.size);
        if offset < self.offset || offset > end {
            return Err(not_found(format!(
                "frame window read at {offset} outside [{},+{})",
                self.offset, self.size
            )));
        }
        let size = (dst.len() as u64).min(end - offset) as usize;
        if size == 0 {
            return Ok(0);
        }
        let from_head = if offset < self.head.len() as u64 {
            size.min(self.head.len() - offset as usize)
        } else {
            0
        };
        if from_head > 0 {
            dst[..from_head]
                .copy_from_slice(&self.head[offset as usize..offset as usize + from_head]);
        }
        if from_head == size {
            return Ok(size);
        }
        let read_offset = offset + from_head as u64;
        let (n, error) = self
            .file
            .read_at(&mut dst[from_head..size], read_offset as i64);
        self.counters
            .metadata
            .fetch_add(n as u64, Ordering::Relaxed);
        if let Some(error) = error {
            if !error.same(&EOF) {
                if error.is(&ERR_CHANGED) {
                    return Err(error);
                }
                return Err(not_found(format!(
                    "failed to read at offset {read_offset}: {error}"
                )));
            }
            if n == 0 {
                return Err(not_found(format!(
                    "failed to read at offset {read_offset}: end of file"
                )));
            }
        }
        Ok(from_head + n)
    }
}

/// Classifies errors from either container demuxer as the Go engine does.
pub fn map_demuxer_error(error: Error) -> Error {
    if error.direct_value::<super::StatusError>().is_some() {
        error
    } else if error.is(&crate::mkv::ERR_BAD_REQUEST) || error.is(&crate::mp4::ERR_BAD_REQUEST) {
        super::bad_request(error.to_string())
    } else if error.is(&crate::mp4::ERR_FRAGMENTED) {
        super::unsupported_format(error.to_string())
    } else {
        super::not_found(error.to_string())
    }
}

/// Identify MP4 first and then MKV, leaving unknown input to the subtitle path.
pub fn identify_container(
    head: &[u8],
    max_metadata_size: u64,
) -> Result<
    Option<(
        crate::media::FormatId,
        Box<dyn crate::media::MetadataReader>,
    )>,
> {
    use crate::media::Demuxer;
    for demuxer in [&crate::mp4::Demuxer as &dyn Demuxer, &crate::mkv::Demuxer] {
        match demuxer.init_metadata_reader(head, max_metadata_size) {
            Ok(reader) => return Ok(Some((demuxer.id(), reader))),
            Err(error) if error.same(&crate::media::ERR_NOT_THIS_FORMAT) => {}
            Err(error) => return Err(map_demuxer_error(error)),
        }
    }
    Ok(None)
}

/// Drives a container metadata reader through its requested file windows.
pub fn read_container_metadata(
    counters: &ReadCounters,
    file: &dyn File,
    reader: &mut dyn crate::media::MetadataReader,
    head: &[u8],
    is_mkv: bool,
) -> Result<Vec<Vec<u8>>> {
    if is_mkv {
        if let Some(reader) = reader
            .as_any_mut()
            .downcast_mut::<crate::mkv::MetadataReader>()
        {
            reader.set_file_size(file.size());
        }
    }
    let mut offset = 0;
    let mut buf = head.to_vec();
    let mut previous_offset = 0;
    let mut previous_size: u64 = 0;
    let mut last_parts: Vec<Vec<u8>> = Vec::new();
    for i in 0..8 {
        let (parts, request, status) = reader.read_metadata(offset, &buf);
        let error = match status {
            Ok(()) => return Ok(parts),
            Err(error) => error,
        };
        last_parts = parts;
        if !error.same(&crate::media::ERR_AGAIN) {
            return Err(map_demuxer_error(error));
        }
        offset = request.offset;
        let mut size = if request.size == 0 {
            64 << 10
        } else {
            request.size
        };
        if is_mkv && i > 0 && offset == previous_offset {
            size = previous_size.wrapping_mul(2);
        }
        if offset >= file.size() as u64 {
            return Err(super::unsupported_format(
                "failed to identify the file format",
            ));
        }
        if offset.wrapping_add(size) > file.size() as u64 {
            size = file.size() as u64 - offset;
        }
        previous_offset = offset;
        previous_size = size;
        buf = counters.read_at(file, offset, size, false, request.flags)?;
    }
    // Go's ReadAt loaders (parseMP4Asset, parseMKVAsset in internal/httpx/
    // engine.go, loops at ~743 and ~852) reassign err from readAt, so a loop
    // that is still asking for more after round 8 leaves err nil and falls
    // through to ParseMetadata with the last (empty) parts. Mirror that; the
    // parse step then reports the Go error text. Only the whole-file loader
    // (parseAsset) ends in ErrAgain, and this port has no such caller.
    Ok(last_parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{error::EOF, gotime::Time};
    struct MemoryFile(Vec<u8>);
    impl File for MemoryFile {
        fn read_at(&self, buf: &mut [u8], off: i64) -> (usize, Option<Error>) {
            let off = off as usize;
            let n = self.0.len().saturating_sub(off).min(buf.len());
            if n > 0 {
                buf[..n].copy_from_slice(&self.0[off..off + n]);
            }
            (
                n,
                if n < buf.len() {
                    Some(EOF.clone())
                } else {
                    None
                },
            )
        }
        fn close(&self) -> Result<()> {
            Ok(())
        }
        fn size(&self) -> i64 {
            self.0.len() as i64
        }
        fn mod_time(&self) -> Time {
            Time::default()
        }
        fn version(&self) -> String {
            String::new()
        }
    }
    #[test]
    fn reads_and_counts_partial_eof() {
        let f = MemoryFile(b"abcdef".to_vec());
        let c = ReadCounters::default();
        assert_eq!(c.read_at(&f, 1, 3, false, 0).unwrap(), b"bcd");
        assert_eq!(c.read_at(&f, 4, 4, true, 0).unwrap(), b"ef");
        assert_eq!(c.read_bytes(), (3, 2));
        assert_eq!(
            super::super::status_code(&c.read_at(&f, 8, 2, false, 0).unwrap_err()),
            404
        );
        assert!(c
            .read_at(&f, 8, 2, false, READ_FLAG_ALLOW_EMPTY_READ)
            .unwrap()
            .is_empty());
        assert_eq!(
            super::super::status_code(&c.read_at(&f, 0, 0, false, 0).unwrap_err()),
            404
        );
        assert!(c
            .read_at(&f, 0, 0, false, READ_FLAG_ALLOW_EMPTY_READ)
            .unwrap()
            .is_empty());
        c.reset();
        assert_eq!(c.read_bytes(), (0, 0));
    }
    struct ScriptedReader {
        requests: Vec<crate::media::ReadRequest>,
        calls: Vec<(u64, usize)>,
    }
    impl crate::media::MetadataReader for ScriptedReader {
        fn read_metadata(
            &mut self,
            offset: u64,
            buf: &[u8],
        ) -> (Vec<Vec<u8>>, crate::media::ReadRequest, Result<()>) {
            self.calls.push((offset, buf.len()));
            if self.calls.len() <= self.requests.len() {
                (
                    vec![],
                    self.requests[self.calls.len() - 1],
                    Err(crate::media::ERR_AGAIN.clone()),
                )
            } else {
                (vec![buf.to_vec()], Default::default(), Ok(()))
            }
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
            self
        }
    }
    #[test]
    fn exhausted_metadata_rounds_fall_through_with_empty_parts() {
        // Go's ReadAt loaders (internal/httpx/engine.go parseMP4Asset ~743,
        // parseMKVAsset ~852) reassign err from readAt, so after 8 rounds
        // that still ask for more they continue into ParseMetadata with zero
        // parts instead of returning ErrAgain.
        let file = MemoryFile(vec![7; 200_000]);
        let counters = ReadCounters::default();
        let request = crate::media::ReadRequest {
            offset: 100,
            size: 10,
            flags: 0,
        };
        for is_mkv in [false, true] {
            let mut reader = ScriptedReader {
                requests: vec![request; 12],
                calls: vec![],
            };
            let parts =
                read_container_metadata(&counters, &file, &mut reader, &[], is_mkv).unwrap();
            assert!(parts.is_empty());
            assert_eq!(reader.calls.len(), 8);
        }
    }
    #[test]
    fn metadata_windows_probe_and_expand() {
        let file = MemoryFile(vec![7; 200_000]);
        let counters = ReadCounters::default();
        let request = crate::media::ReadRequest {
            offset: 100,
            size: 0,
            flags: 0,
        };
        let mut reader = ScriptedReader {
            requests: vec![request, request],
            calls: vec![],
        };
        let result = read_container_metadata(&counters, &file, &mut reader, &[1, 2], true).unwrap();
        assert_eq!(reader.calls, vec![(0, 2), (100, 65536), (100, 131072)]);
        assert_eq!(result[0].len(), 131072);
        assert_eq!(counters.read_bytes(), (196608, 0));
        let mut reader = ScriptedReader {
            requests: vec![crate::media::ReadRequest {
                offset: 199_998,
                size: 0,
                flags: 0,
            }],
            calls: vec![],
        };
        assert_eq!(
            read_container_metadata(&counters, &file, &mut reader, &[], false).unwrap()[0].len(),
            2
        );
    }
    #[test]
    fn metadata_errors_keep_go_status_classes() {
        let cause = Error::wrap("limit exceeded", &crate::mp4::ERR_BAD_REQUEST);
        assert_eq!(super::super::status_code(&map_demuxer_error(cause)), 400);
        let fragmented = map_demuxer_error(crate::mp4::ERR_FRAGMENTED.clone());
        assert!(fragmented.is(&crate::verr::ERR_UNSUPPORTED_FORMAT));
        let original = super::super::retryable(503, 4, "busy");
        assert!(map_demuxer_error(original.clone()).same(&original));
        let file = MemoryFile(vec![0; 10]);
        let mut reader = ScriptedReader {
            requests: vec![crate::media::ReadRequest {
                offset: 10,
                size: 1,
                flags: 0,
            }],
            calls: vec![],
        };
        let error =
            read_container_metadata(&ReadCounters::default(), &file, &mut reader, &[], false)
                .unwrap_err();
        assert!(error.is(&crate::verr::ERR_UNSUPPORTED_FORMAT));
    }
    #[test]
    fn identifies_container_before_reading_metadata() {
        let header = [0, 0, 0, 12, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm'];
        let (format, _) = identify_container(&header, 0).unwrap().unwrap();
        assert_eq!(format, crate::media::FormatId::MP4);
        assert!(identify_container(b"WEBVTT\n", 0).unwrap().is_none());
    }
    #[test]
    fn real_mp4_metadata_windows() {
        let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
            return;
        };
        let data = std::fs::read(std::path::PathBuf::from(corpus).join("avc_aac.mp4")).unwrap();
        let file = MemoryFile(data);
        let head = &file.0[..file.0.len().min(4096)];
        let (format, mut reader) = identify_container(head, 0).unwrap().unwrap();
        assert_eq!(format, crate::media::FormatId::MP4);
        let parts = read_container_metadata(
            &ReadCounters::default(),
            &file,
            reader.as_mut(),
            head,
            false,
        )
        .unwrap();
        assert_eq!(parts.len(), 2);
        assert!(!parts[1].is_empty());
    }
    #[test]
    fn frame_window_reuses_head_and_counts_only_new_bytes() {
        use crate::mkv::WindowReader;
        let file = MemoryFile(b"abcdefghij".to_vec());
        let counters = ReadCounters::default();
        let mut window = FrameWindowReader {
            counters: &counters,
            file: &file,
            offset: 2,
            size: 6,
            head: b"abcde",
        };
        let mut buf = [0; 8];
        assert_eq!(window.read_window(&mut buf, 2).unwrap(), 6);
        assert_eq!(&buf[..6], b"cdefgh");
        assert_eq!(counters.read_bytes(), (3, 0));
        assert_eq!(window.read_window(&mut buf, 8).unwrap(), 0);
        assert_eq!(
            super::super::status_code(&window.read_window(&mut buf, 1).unwrap_err()),
            404
        );
    }
    #[test]
    fn loads_real_container_frame_tables() {
        let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
            return;
        };
        for (name, format) in [
            ("avc_aac.mp4", crate::media::FormatId::MP4),
            ("avc_aac.mkv", crate::media::FormatId::MKV),
        ] {
            let data = std::fs::read(std::path::PathBuf::from(&corpus).join(name)).unwrap();
            let file = MemoryFile(data);
            let loaded = match super::super::load_file(
                &ReadCounters::default(),
                &crate::transcode::log::Logger::discard(),
                &file,
                &crate::source::Id::from(name),
                64 << 20,
            )
            .unwrap()
            {
                super::super::LoadedFile::Container(container) => container,
                _ => panic!("expected container"),
            };
            assert_eq!(loaded.format, format);
            assert!(!loaded.tracks.tracks.is_empty());
            assert!(loaded
                .tracks
                .tracks
                .iter()
                .any(|track| !track.frames.is_empty()));
        }
    }
    #[test]
    fn converts_subtitles_from_coalesced_or_captured_payloads() {
        let file = MemoryFile(b"one...two".to_vec());
        let counters = ReadCounters::default();
        let mut track = crate::media::Track::default();
        track.media_info.media_type = crate::media::MediaType::Subtitle;
        track.media_info.codec_id = crate::media::CodecId::SRT;
        track.subtitle_blocks = vec![
            crate::media::SubtitleBlock {
                offset: 6,
                size: 3,
                start_ms: 1000,
                duration_ms: 500,
            },
            crate::media::SubtitleBlock {
                offset: 0,
                size: 3,
                start_ms: 2000,
                duration_ms: 500,
            },
        ];
        let docs = super::super::extract_subtitle_docs(
            &counters,
            &crate::transcode::log::Logger::discard(),
            &file,
            &crate::source::Id::from("test.srt"),
            &[track.clone()],
        );
        assert_eq!(docs[&0].cues.len(), 2);
        assert!(docs[&0].cues[0].tail.windows(3).any(|v| v == b"two"));
        assert_eq!(counters.read_bytes(), (9, 0));
        track.subtitle_payloads = Some(vec![b"two".to_vec(), b"one".to_vec()]);
        let docs2 = super::super::extract_subtitle_docs(
            &counters,
            &crate::transcode::log::Logger::discard(),
            &file,
            &crate::source::Id::from("test.srt"),
            &[track.clone()],
        );
        assert_eq!(docs, docs2);
        assert_eq!(counters.read_bytes(), (9, 0));
        track.subtitle_truncated = true;
        assert!(super::super::extract_subtitle_docs(
            &counters,
            &crate::transcode::log::Logger::discard(),
            &file,
            &crate::source::Id::from("test.srt"),
            &[track]
        )
        .is_empty());
    }
    #[test]
    fn loads_webvtt_and_rejects_unknown_files() {
        let data = b"WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nhello\n";
        let file = MemoryFile(data.to_vec());
        let counters = ReadCounters::default();
        match super::super::load_file(
            &counters,
            &crate::transcode::log::Logger::discard(),
            &file,
            &crate::source::Id::from("test.vtt"),
            64 << 20,
        )
        .unwrap()
        {
            super::super::LoadedFile::WebVtt { doc, track, .. } => {
                assert_eq!(doc.cues.len(), 1);
                assert_eq!(
                    track.media_info.media_type,
                    crate::media::MediaType::Subtitle
                );
            }
            _ => panic!("expected WebVTT"),
        }
        assert_eq!(counters.read_bytes(), (data.len() as u64, 0));
        let err = match super::super::load_file(
            &counters,
            &crate::transcode::log::Logger::discard(),
            &MemoryFile(b"unknown".to_vec()),
            &crate::source::Id::from("x"),
            64 << 20,
        ) {
            Err(e) => e,
            Ok(_) => panic!("expected error"),
        };
        assert!(err.is(&crate::verr::ERR_UNSUPPORTED_FORMAT));
    }
}
