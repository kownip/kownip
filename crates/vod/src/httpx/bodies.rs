//! Request bodies assembled from cached assets and the media writers.
use super::{Asset, Engine, Route};
use crate::{error::Result, media, mp4};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InitMode {
    Hls,
    Dash,
}

pub fn fragment_content_type(tracks: &[media::Track]) -> &'static str {
    if tracks
        .iter()
        .any(|track| track.media_info.media_type == media::MediaType::Video)
    {
        "video/mp4"
    } else {
        "audio/mp4"
    }
}
impl Engine {
    pub fn iframe_body(&self, route: &Route, asset: &Asset) -> Result<Vec<u8>> {
        if asset.mkv_lazy.is_some() {
            return Err(super::bad_request(
                "iframes playlist not supported for a file served through its cues",
            ));
        }
        if route.proto == super::Proto::HlsFmp4 {
            return Err(super::bad_request(
                "iframes playlist not supported with fmp4 container",
            ));
        }
        let tracks = super::serve_tracks(route, asset.format, &asset.tracks, &asset.subtitle_docs)?;
        let seq = if let Some((durations, offset)) = asset_key_frame_grid(asset) {
            crate::segment::SequenceInfo {
                first_key_frame_offset: offset,
                key_frame_durations: Some(durations),
                ..Default::default()
            }
        } else {
            Default::default()
        };
        let durations = crate::segment::estimate_for_set(
            &self.segment_conf,
            super::clip_timing(super::timeline_total_millis(
                self.segment_conf.segment_duration,
                &tracks,
            )),
            false,
            0,
            seq,
            0,
        )?;
        let sim_tracks: Vec<_> = tracks
            .iter()
            .map(|t| crate::mpegts::SimTrack {
                media_type: t.media_info.media_type,
                codec_id: t.media_info.codec_id,
                extra_data: t.media_info.extra_data.clone(),
                frames: t.frames.clone(),
                base: t.first_frame_time_offset,
                clip_from: t.clip_from_frame_offset as i64,
            })
            .collect();
        let segments: Vec<_> = durations
            .items
            .iter()
            .map(|s| crate::mpegts::SimSegment {
                index: s.segment_index,
                repeat: s.repeat_count,
                duration: s.duration,
            })
            .collect();
        let video_duration = tracks
            .iter()
            .filter(|t| t.media_info.media_type == media::MediaType::Video)
            .map(|t| media::rescale_time(t.total_frames_duration, t.media_info.timescale, 1000))
            .max()
            .unwrap_or(0) as u32;
        let points = crate::mpegts::simulate_iframes(
            &sim_tracks,
            &segments,
            durations.timescale,
            video_duration,
        )
        .map_err(|e| {
            if e.is(&crate::mpegts::ERR_SIMULATION_UNSUPPORTED) {
                super::bad_request(e.message())
            } else {
                e
            }
        })?;
        if hls_container(route, asset, &tracks) == crate::hls::ContainerFormat::Fmp4 {
            return Err(super::bad_request(
                "iframes playlist not supported with fmp4 container",
            ));
        }
        let entries: Vec<_> = points
            .iter()
            .map(|p| crate::hls::IframeEntry {
                segment_index: p.segment_index,
                duration_ms: p.duration_ms,
                offset: p.offset,
                size: p.size,
            })
            .collect();
        let converted = hls_tracks(asset, &tracks);
        let refs: Vec<_> = converted.iter().map(Some).collect();
        Ok(crate::hls::build_iframe_playlist(
            &crate::hls::IframeParams {
                conf: &crate::hls::Config::default(),
                target_duration: self.segment_conf.max_segment_duration.div_ceil(1000),
                tracks: &refs,
                multi_seq: false,
                entries: &entries,
            },
        ))
    }

    pub fn raw_subtitle_body(
        &self,
        route: &Route,
        lease: &super::AssetLease,
        pgs: bool,
    ) -> Result<(Vec<u8>, &'static str)> {
        let asset = lease.asset();
        let kind = if pgs { "PGS" } else { "ASS" };
        let id = crate::gofmt::quote_bytes(asset.id.as_bytes());
        if asset.format != media::FormatId::MKV {
            return Err(super::not_found(format!(
                "no {kind} subtitle track in {id}"
            )));
        }
        let number = route.subtitle_index;
        let track = asset
            .tracks
            .iter()
            .find(|t| {
                t.media_info.media_type == media::MediaType::Subtitle
                    && t.index as usize + 1 == number
            })
            .ok_or_else(|| super::not_found(format!("no subtitle track {number} in {id}")))?;
        let valid = if pgs {
            track.media_info.codec_id == media::CodecId::PGS
        } else {
            matches!(
                track.media_info.codec_id,
                media::CodecId::ASS | media::CodecId::SSA
            )
        };
        if !valid {
            return Err(super::not_found(format!(
                "subtitle track {number} of {id} is not {}",
                if pgs { "PGS" } else { "ASS or SSA" }
            )));
        }
        if track.subtitle_truncated || track.subtitle_blocks.len() > crate::subtitles::MAX_CUES {
            return Err(super::not_found(format!(
                "subtitle track {number} is over the {}-cue cap",
                crate::subtitles::MAX_CUES
            )));
        }
        if track
            .subtitle_blocks
            .iter()
            .map(|b| b.size as u64)
            .sum::<u64>()
            > crate::subtitles::MAX_CUE_BYTES as u64
        {
            return Err(super::not_found(format!(
                "subtitle track {number} is over the {}-byte cap",
                crate::subtitles::MAX_CUE_BYTES
            )));
        }
        let payloads = super::container::read_subtitle_blocks(
            &self.counters,
            lease.file(),
            &track.subtitle_blocks,
        )
        .ok_or_else(|| {
            crate::error::Error::new(format!(
                "subtitle track {number} of {id}: reading its payloads failed"
            ))
        })?;
        let blocks: Vec<_> = track
            .subtitle_blocks
            .iter()
            .zip(payloads)
            .map(|(b, data)| crate::subtitles::Block {
                start_ms: b.start_ms as i64,
                duration_ms: b.duration_ms as i64,
                data,
            })
            .collect();
        if pgs {
            Ok((
                crate::subtitles::build_pgs_file(&blocks),
                "application/octet-stream",
            ))
        } else {
            Ok((
                crate::subtitles::build_ass_file(&track.media_info.extra_data, &blocks),
                "text/x-ssa",
            ))
        }
    }

    fn subtitle_doc<'a>(
        &self,
        route: &Route,
        asset: &'a Asset,
    ) -> Result<&'a crate::subtitles::Doc> {
        let tracks = super::serve_tracks(route, asset.format, &asset.tracks, &asset.subtitle_docs)?;
        let track = tracks
            .iter()
            .find(|t| t.media_info.media_type == media::MediaType::Subtitle)
            .ok_or_else(|| super::not_found("no subtitle streams were found"))?;
        if let Some(doc) = &asset.subtitle {
            return Ok(doc);
        }
        asset
            .tracks
            .iter()
            .enumerate()
            .find(|(_, t)| {
                t.media_info.media_type == media::MediaType::Subtitle && t.index == track.index
            })
            .and_then(|(index, _)| asset.subtitle_docs.get(&index))
            .ok_or_else(|| super::not_found("no subtitle streams were found"))
    }

    pub fn subtitle_segment_body(
        &self,
        route: &Route,
        asset: &Asset,
    ) -> Result<(Vec<u8>, &'static str)> {
        let doc = self.subtitle_doc(route, asset)?;
        let tokens = route.tokens.as_ref().expect("subtitle route has tokens");
        let range = if asset.subtitle.is_some() {
            let total = asset
                .tracks
                .iter()
                .filter(|t| t.media_info.media_type == media::MediaType::Subtitle)
                .map(|t| t.media_info.duration_millis as u64)
                .max()
                .unwrap_or(0);
            self.segment_range(total, tokens.segment_index, None)
        } else if tokens.transcode.is_some() {
            let total = asset
                .tracks
                .iter()
                .find(|t| t.media_info.media_type == media::MediaType::Video)
                .map(|t| super::track_set_duration_millis(std::slice::from_ref(t)))
                .unwrap_or(0);
            let duration = self.segment_conf.segment_duration;
            super::transcode_window(total, duration, tokens.segment_index)
        } else {
            let mut media_route = route.clone();
            media_route.desc.flags = super::REQ_FLAG_SINGLE_TRACK_PER_MEDIA_TYPE;
            media_route.desc.class = super::RequestClass::Manifest;
            media_route.desc.codecs_mask = crate::hls::supported_codecs_mp4()
                | crate::hls::supported_codecs_ts()
                | media::codec_flag(media::CodecId::WebVTT);
            media_route.desc.timescale = media::HLS_TIMESCALE;
            let selection = &mut media_route.tokens.as_mut().unwrap().tracks;
            selection.masks = Default::default();
            media::track_mask_set_bit(&mut selection.masks[0], 0);
            media::track_mask_set_bit(&mut selection.masks[1], 0);
            selection.default_audio = 0;
            selection.default_subtitle = 0;
            let tracks: Vec<_> = super::serve_tracks(
                &media_route,
                asset.format,
                &asset.tracks,
                &asset.subtitle_docs,
            )
            .unwrap_or_default()
            .into_iter()
            .filter(|t| {
                matches!(
                    t.media_info.media_type,
                    media::MediaType::Video | media::MediaType::Audio
                )
            })
            .collect();
            let total = super::timeline_total_millis(self.segment_conf.segment_duration, &tracks);
            let total = if total == 0 {
                asset.duration_millis
            } else {
                total
            };
            let grid = if hls_segments_aligned(route, &tracks) {
                asset_key_frame_grid(asset)
            } else {
                None
            };
            self.segment_range(total, tokens.segment_index, grid)
        }
        .ok_or_else(|| {
            super::not_found("no matching streams were found, probably invalid segment index")
        })?;
        let mut body = crate::subtitles::segment_body(doc, range.0, range.1);
        if tokens.transcode.is_some() {
            body = crate::subtitles::with_mpegts_offset(&body, crate::subtitles::BASE_OFFSET_TICKS);
        }
        Ok((body, "text/vtt"))
    }

    pub fn subtitle_file_body(
        &self,
        route: &Route,
        asset: &Asset,
    ) -> Result<(Vec<u8>, &'static str)> {
        let doc = self.subtitle_doc(route, asset)?;
        if asset.subtitle.is_some() {
            return Ok((asset.data.clone(), "text/vtt"));
        }
        let mut out = doc.header.clone();
        for cue in &doc.cues {
            if !cue.id.is_empty() {
                out.extend_from_slice(&cue.id);
                out.push(b'\n');
            }
            out.extend_from_slice(crate::subtitles::format_timestamp(cue.start_ms).as_bytes());
            out.extend_from_slice(b" --> ");
            out.extend_from_slice(crate::subtitles::format_timestamp(cue.end_ms).as_bytes());
            out.extend_from_slice(&cue.tail);
        }
        out.resize(out.len().max(crate::subtitles::MIN_SEGMENT_SIZE), b'\n');
        Ok((out, "text/vtt"))
    }

    pub fn init_body(
        &self,
        mode: InitMode,
        route: &Route,
        asset: &Asset,
    ) -> Result<(Vec<u8>, &'static str)> {
        let tracks = super::serve_tracks(route, asset.format, &asset.tracks, &asset.subtitle_docs)?;
        let tokens = route.tokens.as_ref().expect("routable init has tokens");
        if tokens.clip_index != u32::MAX && tokens.clip_index != 0 {
            return Err(super::bad_request("invalid clip index"));
        }
        let content_type = fragment_content_type(&tracks);
        let duration_millis = super::track_set_duration_millis(&tracks);
        let body = mp4::build_init_segment(&mp4::InitSegmentParams {
            tracks,
            version: tokens.version,
            duration_millis,
            mode: match mode {
                InitMode::Hls => mp4::InitSegmentMode::HlsFmp4,
                InitMode::Dash => mp4::InitSegmentMode::Dash,
            },
        })?;
        Ok((body, content_type))
    }
}

/// The asset's key-frame grid: from its frame tables, or from the Cues for a
/// Cues-loaded Matroska asset (see `cues.rs`).
pub fn asset_key_frame_grid(asset: &Asset) -> Option<(Vec<u32>, i64)> {
    match &asset.mkv_lazy {
        Some(lazy) => lazy.key_frame_grid(&asset.tracks),
        None => key_frame_grid(&asset.tracks),
    }
}

/// Return key-frame intervals in milliseconds, truncated to keep boundaries inclusive.
pub fn key_frame_grid(tracks: &[media::Track]) -> Option<(Vec<u32>, i64)> {
    let video = tracks
        .iter()
        .find(|t| t.media_info.media_type == media::MediaType::Video)?;
    let scale = video.media_info.timescale as u64;
    // A leading empty edit shifts the track; the reference does not align then.
    if scale == 0 || video.frames.is_empty() || video.first_frame_time_offset != 0 {
        return None;
    }
    let mut bounds = Vec::new();
    let mut time = video.first_frame_time_offset;
    for frame in &video.frames {
        if frame.key_frame != 0 {
            bounds.push(time.wrapping_mul(1000) / scale);
        }
        time = time.wrapping_add(frame.duration as u64);
    }
    if bounds.len() < 2 {
        return None;
    }
    let mut durations = Vec::with_capacity(bounds.len());
    for pair in bounds.windows(2) {
        durations.push(pair[1].wrapping_sub(pair[0]) as u32);
    }
    durations.push((time.wrapping_mul(1000) / scale).wrapping_sub(*bounds.last().unwrap()) as u32);
    Some((durations, bounds[0] as i64))
}

pub fn slice_frames(
    track: &media::Track,
    start_tick: u64,
    end_tick: u64,
) -> (Vec<media::Frame>, u64, u32) {
    let mut dts = track.first_frame_time_offset;
    let mut result = Vec::new();
    let mut first_dts = 0;
    let mut first_index = 0;
    let mut empty_dts = None;
    for (index, frame) in track.frames.iter().enumerate() {
        let start = dts;
        dts = dts.wrapping_add(frame.duration as u64);
        if start >= start_tick && empty_dts.is_none() {
            empty_dts = Some(start);
        }
        if start < start_tick || start >= end_tick {
            continue;
        }
        if result.is_empty() {
            first_dts = start;
            first_index = index as u32;
        }
        result.push(*frame);
    }
    if result.is_empty() {
        // As the reference: an empty slice still sits at the first frame at or
        // after its start (mp4_parser.c:923), or at the track's end.
        first_dts = empty_dts.unwrap_or(dts);
    }
    (result, first_dts, first_index)
}

pub fn hls_segments_aligned(route: &Route, tracks: &[media::Track]) -> bool {
    if route.proto == super::Proto::HlsFmp4 {
        return true;
    }
    if route.proto != super::Proto::Hls || tracks.is_empty() {
        return false;
    }
    let first = &tracks[0].media_info;
    if first.media_type == media::MediaType::Video && first.codec_id != media::CodecId::AVC {
        return true;
    }
    tracks.iter().any(|t| {
        (t.media_info.media_type == media::MediaType::Video
            || t.media_info.media_type == media::MediaType::Audio)
            && !media::codec_in_mask(t.media_info.codec_id, crate::hls::supported_codecs_ts())
    })
}

impl Engine {
    pub fn segment_range(
        &self,
        total_millis: u64,
        index: u32,
        grid: Option<(Vec<u32>, i64)>,
    ) -> Option<(u64, u64)> {
        let (durations, offset) = grid.map_or((None, 0), |(d, o)| (Some(d), o));
        let aligned = durations.is_some();
        let mut timing = super::clip_timing(total_millis);
        timing.total_duration = total_millis;
        let params = crate::segment::ClipRangesParams {
            conf: &self.segment_conf,
            timing,
            segment_index: index,
            first_key_frame_offset: offset,
            key_frame_durations: durations,
            allow_last_segment: true,
            // The reference leaves the last segment unbounded (ngx_http_vod_module.c:1625);
            // the key-frame aligner compares it as i64, so aligned sets keep 0 (the end time).
            last_segment_end: if aligned { 0 } else { u64::MAX },
            initial_segment_index: 0,
            time: 0,
        };
        let ranges = crate::segment::start_end_ranges_no_discontinuity(&params).ok()?;
        if ranges.clip_count == 0 {
            return None;
        }
        ranges.ranges.first().map(|r| (r.start, r.end))
    }

    /// segment_window is Go's `(*Engine).SegmentWindow`: the media time a
    /// segment or fragment response covers, reported to the request hook.
    ///
    /// It is computed from the REQUEST's tracks (`request_tracks`, not the
    /// rescaled set: the total is the frame tables' own extent in ms) and from
    /// the grid the resolved container uses. A set that HLS serves as fMP4 —
    /// the hlsfmp4 location, or /hls/ for non-AVC video and for audio codecs
    /// the TS muxer cannot carry — segments on the ASSET's key-frame grid, so
    /// its windows must come from that grid; the nominal 4000 ms grid belongs
    /// to everything else.
    ///
    /// A route whose tracks cannot be selected, or an index past the end, has
    /// no window: both report `(0, 0)`, as Go does when it has no response to
    /// take the window from.
    pub fn segment_window(&self, route: &Route, asset: &Asset) -> (u64, u64) {
        let Ok(tracks) =
            super::request_tracks(route, asset.format, &asset.tracks, &asset.subtitle_docs)
        else {
            return (0, 0);
        };
        let total = super::timeline_total_millis(self.segment_conf.segment_duration, &tracks);
        let grid = if hls_segments_aligned(route, &tracks) {
            asset_key_frame_grid(asset)
        } else {
            None
        };
        let index = route
            .tokens
            .as_ref()
            .map_or(0, |tokens| tokens.segment_index);
        // The last segment is unbounded when unaligned; report where it really ends.
        self.segment_range(total, index, grid)
            .map_or((0, 0), |(start, end)| (start, end.min(total)))
    }

    /// The served tracks of one segment `[start_ms, end_ms)`. A whole-file
    /// asset already holds every frame (`tracks`, returned as is); a
    /// Cues-loaded Matroska asset reads just the clusters of the segment and
    /// serves those frames with the same selection and rescaling.
    pub fn segment_tracks(
        &self,
        route: &Route,
        lease: &super::AssetLease,
        tracks: Vec<media::Track>,
        start_ms: u64,
        end_ms: u64,
    ) -> Result<Vec<media::Track>> {
        let asset = lease.asset();
        let Some(lazy) = &asset.mkv_lazy else {
            return Ok(tracks);
        };
        let timeline = lazy.timeline(&self.counters, lease.file(), self.ignore_edit_list)?;
        let end = (end_ms > start_ms && end_ms < asset.duration_millis).then_some(end_ms);
        let window = lazy.window_tracks(
            &self.counters,
            lease.file(),
            timeline,
            &asset.tracks,
            start_ms,
            end,
        )?;
        super::serve_tracks(route, asset.format, &window, &asset.subtitle_docs)
    }

    /// Build one HLS fMP4 or DASH fragment from a leased source handle.
    pub fn fragment_body(
        &self,
        route: &Route,
        lease: &super::AssetLease,
    ) -> Result<(Vec<u8>, &'static str)> {
        let asset = lease.asset();
        let tracks = super::serve_tracks(route, asset.format, &asset.tracks, &asset.subtitle_docs)?;
        let tokens = route.tokens.as_ref().expect("routable fragment has tokens");
        let grid = if hls_segments_aligned(route, &tracks) {
            asset_key_frame_grid(asset)
        } else {
            None
        };
        let total_millis =
            super::timeline_total_millis(self.segment_conf.segment_duration, &tracks);
        let (start, end) = self
            .segment_range(total_millis, tokens.segment_index, grid)
            .ok_or_else(|| {
                super::not_found("no matching streams were found, probably invalid segment index")
            })?;
        let tracks = self.segment_tracks(route, lease, tracks, start, end)?;
        let start = start.wrapping_mul(route.desc.timescale as u64) / 1000;
        // The last segment takes every remaining frame, as the reference's
        // (`last_segment_end` ULLONG_MAX, ngx_http_vod_module.c:1625):
        // `segment_range` ends an aligned set's last one at the total only for
        // the aligner. A Cues window's decode time can pass the total by its
        // first key's open-GOP lead (its RASL pictures present before it).
        let end = if end >= total_millis {
            u64::MAX
        } else {
            end.wrapping_mul(route.desc.timescale as u64) / 1000
        };
        let mut fragment_tracks = Vec::with_capacity(tracks.len());
        let mut presentations = Vec::with_capacity(tracks.len());
        let mut initials = Vec::with_capacity(tracks.len());
        for track in &tracks {
            let (frames, dts, index) = slice_frames(track, start, end);
            let initial =
                if !frames.is_empty() && track.media_info.media_type == media::MediaType::Video {
                    track
                        .media_info
                        .video
                        .as_ref()
                        .map_or(0, |v| v.initial_pts_delay)
                } else {
                    0
                };
            let presentation = frames.first().map_or(0, |f| {
                dts.wrapping_add(f.pts_delay as u64)
                    .wrapping_sub(initial as u64)
            });
            let total_size = frames
                .iter()
                .fold(0u64, |v, f| v.wrapping_add(f.size as u64));
            let total_duration = frames
                .iter()
                .fold(0u64, |v, f| v.wrapping_add(f.duration as u64));
            presentations.push(presentation);
            initials.push(initial);
            fragment_tracks.push(mp4::FragmentTrack {
                info: track.media_info.clone(),
                first_frame_index: index,
                total_frame_count: frames.len() as u32,
                total_frame_size: total_size,
                total_frames_duration: total_duration,
                earliest_presentation_time: dts,
                frames,
            });
        }
        if fragment_tracks.is_empty() {
            return Err(super::not_found(
                "no matching streams were found, probably invalid segment index",
            ));
        }
        let earliest_presentation_time = fragment_tracks
            .iter()
            .zip(presentations)
            .find_map(|(t, p)| (!t.frames.is_empty()).then_some(p))
            .unwrap_or(0);
        let groups: Vec<&[media::Frame]> = fragment_tracks
            .iter()
            .map(|t| t.frames.as_slice())
            .collect();
        let (src, base) = self.sample_buffer(lease, &groups)?;
        struct Reader<'a> {
            src: &'a [u8],
            base: u64,
        }
        impl mp4::SampleReader for Reader<'_> {
            fn read_frame(&self, frame: &media::Frame) -> Result<Vec<u8>> {
                Ok(super::sample_frame(self.src, self.base, frame)?.to_vec())
            }
        }
        let params = mp4::FragmentParams {
            segment_index: tokens.segment_index,
            version: tokens.version,
            tracks: fragment_tracks,
            sample_description_index: 0,
            earliest_presentation_time,
            initial_pts_delay: initials[0],
        };
        let mut body = Vec::new();
        {
            let mut writer = media::SegmentWriter::with_tail(|p| {
                body.extend_from_slice(p);
                Ok(())
            });
            mp4::write_fragment(&mut writer, &params, &Reader { src: &src, base })?;
        }
        Ok((body, fragment_content_type(&tracks)))
    }
}

/// Reference key-frame bitrate estimate used by the HLS master iframe entry.
pub fn video_key_frame_bitrate(asset: &Asset, track: &media::Track) -> u32 {
    if track.media_info.media_type != media::MediaType::Video
        || track.media_info.video.is_none()
        || asset.format != media::FormatId::MP4
        || !asset.has_stss
        || track.media_info.full_duration == 0
    {
        return 0;
    }
    let keys: Vec<_> = track.frames.iter().filter(|f| f.key_frame != 0).collect();
    if keys.is_empty() {
        return 0;
    }
    let scale = track.media_info.timescale as u64;
    let full = track.media_info.full_duration;
    if keys.iter().all(|f| f.size == keys[0].size) {
        return (u64::from(keys[0].size)
            .wrapping_mul(keys.len() as u64)
            .wrapping_mul(scale)
            .wrapping_mul(8)
            / full) as u32;
    }
    let samples = keys.len().min(1000);
    let total = keys[..samples]
        .iter()
        .fold(0u64, |sum, f| sum.wrapping_add(f.size as u64));
    (total
        .wrapping_mul(keys.len() as u64)
        .wrapping_mul(scale)
        .wrapping_mul(8)
        / (samples as u64).wrapping_mul(full)) as u32
}

pub fn hls_tracks(asset: &Asset, tracks: &[media::Track]) -> Vec<crate::hls::Track> {
    tracks
        .iter()
        .map(|track| {
            let info = &track.media_info;
            let mut out = crate::hls::track_from_media_info(
                info,
                track.index,
                &info.codec_name,
                asset.format == media::FormatId::MKV,
            );
            out.forced = track.forced;
            out.embedded_subtitle = (asset.format == media::FormatId::MP4
                || asset.format == media::FormatId::MKV)
                && info.media_type == media::MediaType::Subtitle;
            if let Some(video) = &info.video {
                out.is_dovi = video.dovi_profile != 0 || video.dovi_level != 0;
                out.transfer_chr = if asset.format == media::FormatId::MP4
                    && (info.codec_id == media::CodecId::AVC
                        || info.codec_id == media::CodecId::HEVC)
                {
                    crate::codec::transfer_characteristics(info.codec_id, &info.extra_data)
                        .unwrap_or(0)
                } else if asset.format == media::FormatId::MKV {
                    if video.colour_transfer != 0 {
                        video.colour_transfer
                    } else {
                        video.transfer_chr
                    }
                } else {
                    0
                };
            }
            out
        })
        .collect()
}

pub fn hls_container(
    route: &Route,
    asset: &Asset,
    tracks: &[media::Track],
) -> crate::hls::ContainerFormat {
    use crate::hls::{ContainerFormat, EncryptionMethod};
    if route.proto == super::Proto::HlsFmp4 {
        return ContainerFormat::Fmp4;
    }
    crate::hls::select_container_for_tracks(
        ContainerFormat::Auto,
        &hls_tracks(asset, tracks),
        EncryptionMethod::None,
    )
}

impl Engine {
    pub fn hls_master_body(&self, route: &Route, asset: &Asset) -> Result<Vec<u8>> {
        use crate::hls::{self, ContainerFormat};
        let tracks = super::serve_tracks(route, asset.format, &asset.tracks, &asset.subtitle_docs)?;
        if !tracks.iter().any(|t| {
            t.media_info.media_type == media::MediaType::Video
                || t.media_info.media_type == media::MediaType::Audio
        }) {
            return Err(super::bad_request("no matching streams were found"));
        }
        let container = hls_container(route, asset, &tracks);
        let mut ht = hls_tracks(asset, &tracks);
        if container != ContainerFormat::Fmp4 {
            for (out, track) in ht.iter_mut().zip(&tracks) {
                if out.media_type == media::MediaType::Video && out.codec_id == media::CodecId::AVC
                {
                    out.key_frame_bitrate = video_key_frame_bitrate(asset, track);
                }
            }
        }
        let ht: Vec<_> = ht.into_iter().map(Some).collect();
        let tokens = route.tokens.as_ref().expect("master has tokens");
        hls::build_master_playlist(&hls::MasterParams {
            conf: &hls::Config::default(),
            base_url: "",
            media_uri: "",
            tracks: &ht,
            container,
            sample_aes_cenc: false,
            closed_captions_set: false,
            closed_captions: &[],
            media_type_vod: true,
            is_live_event: false,
            clip_count: 1,
            audio_filtering_needed: false,
            has_multi_sequences: false,
            default_audio: tokens.tracks.default_audio as i32,
            default_subtitle: tokens.tracks.default_subtitle as i32,
        })
        .map_err(crate::error::Error::new)
    }

    pub fn hls_index_body(&self, route: &Route, asset: &Asset) -> Result<Vec<u8>> {
        use crate::hls::{self, ContainerFormat, EncryptionMethod};
        let tracks = super::serve_tracks(route, asset.format, &asset.tracks, &asset.subtitle_docs)?;
        let subtitle_only = !tracks.is_empty()
            && tracks
                .iter()
                .all(|t| t.media_info.media_type == media::MediaType::Subtitle);
        let mut container = hls_container(route, asset, &tracks);
        let mut grid_tracks = tracks.clone();
        if subtitle_only {
            // Use the first audio and video tracks to match the companion rendition.
            let mut media_route = route.clone();
            media_route.desc.flags = super::REQ_FLAG_SINGLE_TRACK_PER_MEDIA_TYPE;
            media_route.desc.class = super::RequestClass::Manifest;
            media_route.desc.codecs_mask = hls::supported_codecs_mp4()
                | hls::supported_codecs_ts()
                | media::codec_flag(media::CodecId::WebVTT);
            media_route.desc.timescale = media::HLS_TIMESCALE;
            let selection = &mut media_route.tokens.as_mut().unwrap().tracks;
            selection.masks = Default::default();
            media::track_mask_set_bit(&mut selection.masks[0], 0);
            media::track_mask_set_bit(&mut selection.masks[1], 0);
            selection.default_audio = 0;
            selection.default_subtitle = 0;
            grid_tracks = super::serve_tracks(
                &media_route,
                asset.format,
                &asset.tracks,
                &asset.subtitle_docs,
            )
            .unwrap_or_default()
            .into_iter()
            .filter(|t| {
                t.media_info.media_type == media::MediaType::Video
                    || t.media_info.media_type == media::MediaType::Audio
            })
            .collect();
            container = if grid_tracks.is_empty() {
                ContainerFormat::MpegTs
            } else {
                hls_container(route, asset, &grid_tracks)
            };
        }
        let total = if subtitle_only && grid_tracks.is_empty() {
            asset.duration_millis
        } else {
            super::timeline_total_millis(self.segment_conf.segment_duration, &grid_tracks)
        };
        let grid = if container == ContainerFormat::Fmp4 {
            asset_key_frame_grid(asset)
        } else {
            None
        };
        let seq = if let Some((durations, offset)) = grid {
            crate::segment::SequenceInfo {
                first_key_frame_offset: offset,
                key_frame_durations: Some(durations),
                ..Default::default()
            }
        } else {
            Default::default()
        };
        let durations = crate::segment::estimate_for_set(
            &self.segment_conf,
            super::clip_timing(total),
            false,
            0,
            seq,
            0,
        )?;
        let set = hls::PlaylistSet {
            tracks: hls_tracks(asset, &tracks).into_iter().map(Some).collect(),
            media_type_vod: true,
            presentation_end: true,
            ..Default::default()
        };
        hls::build_index_playlist(&hls::IndexParams {
            conf: &hls::Config::default(),
            base_url: "",
            segments_base_url: "",
            container: if subtitle_only {
                ContainerFormat::MpegTs
            } else {
                container
            },
            set: &set,
            durations: &durations,
            max_segment_duration: self.segment_conf.max_segment_duration,
            encryption: EncryptionMethod::None,
        })
        .map_err(crate::error::Error::new)
    }
}

impl Engine {
    pub fn dash_manifest_body(&self, route: &Route, asset: &Asset) -> Result<Vec<u8>> {
        let tracks = super::serve_tracks(route, asset.format, &asset.tracks, &asset.subtitle_docs)?;
        let embedded = asset.format == media::FormatId::MP4 || asset.format == media::FormatId::MKV;
        let dt: Vec<_> = tracks
            .iter()
            .map(|track| {
                let raw = String::from_utf8_lossy(&track.media_info.tags.lang_str.0);
                let mut lang = raw.to_string();
                if track.media_info.media_type == media::MediaType::Subtitle {
                    let (short, _) = super::resolve_language(&raw, "");
                    if !short.is_empty() {
                        lang = short.into();
                    }
                }
                // A track that starts late (a shifted track, an empty edit)
                // ends at its offset plus its frames; the manifest must reach it.
                let mut info = track.media_info.clone();
                let mut total_frames_duration = track.total_frames_duration;
                if track.first_frame_time_offset != 0 {
                    total_frames_duration =
                        total_frames_duration.wrapping_add(track.first_frame_time_offset);
                    info.duration_millis = super::timeline_total_millis(
                        self.segment_conf.segment_duration,
                        std::slice::from_ref(track),
                    )
                    .try_into()
                    .unwrap_or(u32::MAX);
                }
                crate::dash::Track {
                    info,
                    index: track.index,
                    rfc5646_lang: lang,
                    subtitle_token: if embedded
                        && track.media_info.media_type == media::MediaType::Subtitle
                    {
                        format!("t{}", u64::from(track.index) + 1)
                    } else {
                        String::new()
                    },
                    frames: track.frames.clone(),
                    total_frames_duration,
                    ..Default::default()
                }
            })
            .collect();
        let selection = &route.tokens.as_ref().expect("manifest has tokens").tracks;
        let selected = |kind: media::MediaType, number: u32| -> i32 {
            if number == 0 {
                return -1;
            }
            tracks
                .iter()
                .position(|t| {
                    t.media_info.media_type == kind && u64::from(t.index) + 1 == u64::from(number)
                })
                .map_or(-1, |i| i as i32)
        };
        let mut duration =
            super::timeline_total_millis(self.segment_conf.segment_duration, &tracks);
        if duration == 0
            && tracks
                .iter()
                .all(|t| t.media_info.media_type == media::MediaType::Subtitle)
        {
            duration = asset.duration_millis;
        }
        if asset.format == media::FormatId::MKV
            || (asset.format == media::FormatId::MP4 && !asset.subtitle_docs.is_empty())
        {
            let av: Vec<_> = tracks
                .iter()
                .filter(|t| {
                    t.media_info.media_type == media::MediaType::Video
                        || t.media_info.media_type == media::MediaType::Audio
                })
                .cloned()
                .collect();
            duration = super::timeline_total_millis(self.segment_conf.segment_duration, &av);
            if duration == 0 {
                let av: Vec<_> = asset
                    .tracks
                    .iter()
                    .filter(|t| {
                        t.media_info.media_type == media::MediaType::Video
                            || t.media_info.media_type == media::MediaType::Audio
                    })
                    .cloned()
                    .collect();
                duration = super::timeline_total_millis(self.segment_conf.segment_duration, &av);
            }
            if duration == 0 {
                duration = asset.duration_millis;
            }
        }
        let input = crate::dash::Input {
            media_type: media::MediaSetType::VOD,
            timing: media::ClipTiming {
                total_duration: duration,
                ..Default::default()
            },
            clips: vec![dt],
            default_audio_track: selected(media::MediaType::Audio, selection.default_audio),
            default_subtitle_track: selected(
                media::MediaType::Subtitle,
                selection.default_subtitle,
            ),
            ..Default::default()
        };
        crate::dash::build_mpd(
            &crate::dash::Config::default(),
            &self.segment_conf,
            "",
            &input,
        )
    }
}

impl Engine {
    pub fn ts_body(
        &self,
        route: &Route,
        lease: &super::AssetLease,
    ) -> Result<(Vec<u8>, &'static str)> {
        let asset = lease.asset();
        let tracks = super::serve_tracks(route, asset.format, &asset.tracks, &asset.subtitle_docs)?;
        let index = route
            .tokens
            .as_ref()
            .expect("segment has tokens")
            .segment_index;
        let (start, end) = self
            .segment_range(
                super::timeline_total_millis(self.segment_conf.segment_duration, &tracks),
                index,
                None,
            )
            .ok_or_else(|| {
                super::not_found("no matching streams were found, probably invalid segment index")
            })?;
        let tracks = self.segment_tracks(route, lease, tracks, start, end)?;
        let start = start.wrapping_mul(route.desc.timescale as u64) / 1000;
        let end = end.wrapping_mul(route.desc.timescale as u64) / 1000;
        let sliced: Vec<_> = tracks.iter().map(|t| slice_frames(t, start, end)).collect();
        let groups: Vec<_> = sliced
            .iter()
            .map(|(frames, _, _)| frames.as_slice())
            .collect();
        let (src, base) = self.sample_buffer(lease, &groups)?;
        let read = |f: &media::Frame| -> Result<Vec<u8>> {
            Ok(super::sample_frame(&src, base, f)?.to_vec())
        };
        let input: Vec<_> = tracks
            .iter()
            .zip(sliced)
            .map(|(track, (frames, dts, _))| crate::mpegts::InTrack {
                info: track.media_info.clone(),
                frames,
                base: dts,
                read: Box::new(&read),
            })
            .collect();
        if input.is_empty() {
            return Err(super::not_found(
                "no matching streams were found, probably invalid segment index",
            ));
        }
        Ok((
            crate::mpegts::build_segment(&input, index)?,
            crate::hls::CONTENT_TYPE_TS,
        ))
    }

    pub fn webm_init_body(&self, route: &Route, asset: &Asset) -> Result<(Vec<u8>, &'static str)> {
        let tracks = super::serve_tracks(route, asset.format, &asset.tracks, &asset.subtitle_docs)?;
        if tracks.len() != 1 {
            return Err(super::bad_request(format!(
                "got {} streams while only a single stream is supported",
                tracks.len()
            )));
        }
        let tokens = route.tokens.as_ref().expect("webm init has tokens");
        if tokens.clip_index != u32::MAX && tokens.clip_index != 0 {
            return Err(super::bad_request("invalid clip index"));
        }
        let track = &tracks[0];
        let typ = if track.media_info.media_type == media::MediaType::Video {
            "video/webm"
        } else {
            "audio/webm"
        };
        let directory = match route.proto {
            super::Proto::Hls => "hls",
            super::Proto::HlsFmp4 => "hlsfmp4",
            super::Proto::Dash => "dash",
        };
        let clip = if tokens.clip_index == u32::MAX {
            String::new()
        } else {
            format!("-c{}", u64::from(tokens.clip_index) + 1)
        };
        let name = if track.media_info.media_type == media::MediaType::Video {
            format!("-v{}", u64::from(track.index) + 1)
        } else if track.media_info.media_type == media::MediaType::Audio {
            format!("-a{}", u64::from(track.index) + 1)
        } else {
            String::new()
        };
        // Go builds the canonical URI from the raw ID string and hashes its
        // bytes; a String here would replace a non-UTF-8 ID and change the
        // TrackUID embedded in the init segment.
        let mut uri = format!("/local/{directory}/content/").into_bytes();
        uri.extend_from_slice(asset.id.as_bytes());
        uri.extend_from_slice(
            format!("/init{clip}{name}-x{}.webm", u64::from(tokens.version) + 1).as_bytes(),
        );
        let body = crate::webm::build_init_segment(&crate::webm::InitParams {
            track: track.clone(),
            track_uid: crate::webm::track_uid_from_uri_bytes(&uri),
        })
        .map_err(|e| super::bad_request(e.to_string()))?;
        Ok((body, typ))
    }

    pub fn webm_fragment_body(
        &self,
        route: &Route,
        lease: &super::AssetLease,
    ) -> Result<(Vec<u8>, &'static str)> {
        let asset = lease.asset();
        let tracks = super::serve_tracks(route, asset.format, &asset.tracks, &asset.subtitle_docs)?;
        if tracks.len() != 1 {
            return Err(super::bad_request(format!(
                "got {} streams while only a single stream is supported",
                tracks.len()
            )));
        }
        let track = &tracks[0];
        let typ = if track.media_info.media_type == media::MediaType::Video {
            "video/webm"
        } else {
            "audio/webm"
        };
        let index = route
            .tokens
            .as_ref()
            .expect("webm fragment has tokens")
            .segment_index;
        let (start, end) = self
            .segment_range(
                super::timeline_total_millis(self.segment_conf.segment_duration, &tracks),
                index,
                None,
            )
            .ok_or_else(|| {
                super::not_found("no matching streams were found, probably invalid segment index")
            })?;
        let tracks = self.segment_tracks(route, lease, tracks, start, end)?;
        let track = &tracks[0];
        let (frames, dts, _) = slice_frames(
            track,
            start.wrapping_mul(route.desc.timescale as u64) / 1000,
            end.wrapping_mul(route.desc.timescale as u64) / 1000,
        );
        let (src, base) = self.sample_buffer(lease, &[&frames])?;
        let read = |f: &media::Frame| -> Result<Vec<u8>> {
            Ok(super::sample_frame(&src, base, f)?.to_vec())
        };
        let body = crate::webm::assemble_fragment(&crate::webm::FragmentParams {
            track,
            frames: &frames,
            first_dts: dts,
            timescale: route.desc.timescale,
            read: &read,
        })?;
        Ok((body, typ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn video_track(first_offset: u64, keys: &[u32]) -> media::Track {
        let mut track = media::Track::default();
        track.media_info.media_type = media::MediaType::Video;
        track.media_info.timescale = 1000;
        track.first_frame_time_offset = first_offset;
        track.frames = keys
            .iter()
            .map(|&k| media::Frame {
                key_frame: k,
                duration: 1000,
                size: 1,
                ..Default::default()
            })
            .collect();
        track
    }

    #[test]
    fn key_frame_grid_none_after_leading_empty_edit() {
        let keys = [1, 0, 1, 0];
        assert!(key_frame_grid(&[video_track(0, &keys)]).is_some());
        assert!(key_frame_grid(&[video_track(500, &keys)]).is_none());
    }

    #[test]
    fn empty_slice_sits_at_first_frame_at_or_after_start() {
        let track = video_track(0, &[1, 0, 1, 0]);
        // Frames start at 0, 1000, 2000, 3000. The slice [1500, 1900) holds none.
        let (frames, first_dts, _) = slice_frames(&track, 1500, 1900);
        assert!(frames.is_empty());
        assert_eq!(first_dts, 2000);
        // Past the end: the track's end.
        let (frames, first_dts, _) = slice_frames(&track, 9000, 9500);
        assert!(frames.is_empty());
        assert_eq!(first_dts, 4000);
        // A non-empty slice keeps its own first frame.
        let (frames, first_dts, _) = slice_frames(&track, 1000, 3000);
        assert_eq!(frames.len(), 2);
        assert_eq!(first_dts, 1000);
    }

    #[test]
    fn last_segment_end_unbounded_only_when_unaligned() {
        let engine = Engine::new(
            Arc::new(crate::source::DirSource::new(String::from("."))),
            4000,
        )
        .unwrap();
        let (_, end) = engine.segment_range(10_000, 2, None).unwrap();
        assert_eq!(end, u64::MAX);
        let (_, end) = engine
            .segment_range(10_000, 2, Some((vec![4000, 4000, 2000], 0)))
            .unwrap();
        assert_ne!(end, u64::MAX);
    }
    #[test]
    fn subtitle_bodies_match_go_server() {
        use std::io::{Read, Write};
        let Some(address) = std::env::var("VOD_TEST_GO_SERVER").ok() else {
            return;
        };
        let corpus = std::env::var_os("VOD_TEST_CORPUS").expect("VOD_TEST_CORPUS");
        let engine = Engine::new(
            Arc::new(crate::source::DirSource::new(
                corpus.to_string_lossy().into_owned(),
            )),
            4000,
        )
        .unwrap();
        for (file, path, whole) in [
            ("subs_en.vtt", "/hls/subs_en.vtt/seg-1.vtt", false),
            ("subs_en.vtt", "/hls/subs_en.vtt/seg-2.vtt", false),
            ("subs_en.vtt", "/dash/subs_en.vtt/sub.vtt", true),
            (
                "avc_aac_subs.mkv",
                "/hls/avc_aac_subs.mkv/seg-1-s1.vtt",
                false,
            ),
            (
                "avc_aac_subs.mkv",
                "/hls/avc_aac_subs.mkv/seg-2-s1.vtt",
                false,
            ),
            (
                "avc_aac_subs.mkv",
                "/dash/avc_aac_subs.mkv/sub-s1.vtt",
                true,
            ),
        ] {
            let lease = engine
                .load_asset(&crate::context::Context::background(), file)
                .unwrap();
            let route = super::super::parse_route(path).unwrap();
            let actual = if whole {
                engine.subtitle_file_body(&route, lease.asset())
            } else {
                engine.subtitle_segment_body(&route, lease.asset())
            }
            .unwrap()
            .0;
            let mut stream = std::net::TcpStream::connect(&address).unwrap();
            write!(stream, "GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n").unwrap();
            let mut response = Vec::new();
            stream.read_to_end(&mut response).unwrap();
            let end = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            assert!(
                response.starts_with(b"HTTP/1.0 200 "),
                "{path}: {}",
                String::from_utf8_lossy(&response[..end])
            );
            assert_eq!(actual, response[end..], "{path}");
        }
    }
    #[test]
    fn raw_subtitles_match_go_server() {
        use std::io::{Read, Write};
        let Some(address) = std::env::var("VOD_TEST_GO_SERVER").ok() else {
            return;
        };
        let corpus = std::env::var_os("VOD_TEST_CORPUS").expect("VOD_TEST_CORPUS");
        let engine = Engine::new(
            Arc::new(crate::source::DirSource::new(
                corpus.to_string_lossy().into_owned(),
            )),
            4000,
        )
        .unwrap();
        for (file, path, pgs) in [
            (
                "avc_aac_subs.mkv",
                "/hls/avc_aac_subs.mkv/sub-t3.ass",
                false,
            ),
            ("avc_aac_pgs.mkv", "/hls/avc_aac_pgs.mkv/sub-t1.sup", true),
        ] {
            let lease = engine
                .load_asset(&crate::context::Context::background(), file)
                .unwrap();
            let route = super::super::parse_route(path).unwrap();
            let actual = engine.raw_subtitle_body(&route, &lease, pgs).unwrap().0;
            let mut stream = std::net::TcpStream::connect(&address).unwrap();
            write!(stream, "GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n").unwrap();
            let mut response = Vec::new();
            stream.read_to_end(&mut response).unwrap();
            let end = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            assert!(
                response.starts_with(b"HTTP/1.0 200 "),
                "{path}: {}",
                String::from_utf8_lossy(&response[..end])
            );
            assert_eq!(actual, response[end..], "{path}");
        }
    }
    #[test]
    fn iframe_playlists_match_go_server() {
        use std::io::{Read, Write};
        let Some(address) = std::env::var("VOD_TEST_GO_SERVER").ok() else {
            return;
        };
        let corpus = std::env::var_os("VOD_TEST_CORPUS").expect("VOD_TEST_CORPUS");
        let engine = Engine::new(
            Arc::new(crate::source::DirSource::new(
                corpus.to_string_lossy().into_owned(),
            )),
            4000,
        )
        .unwrap();
        for (file, path) in [
            ("avc_aac.mp4", "/hls/avc_aac.mp4/iframes-v1-a1.m3u8"),
            (
                "avc_aac_allkey.mp4",
                "/hls/avc_aac_allkey.mp4/iframes-v1-a1.m3u8",
            ),
            ("avc_aac.mkv", "/hls/avc_aac.mkv/iframes-v1-a1.m3u8"),
        ] {
            let lease = engine
                .load_asset(&crate::context::Context::background(), file)
                .unwrap();
            let route = super::super::parse_route(path).unwrap();
            let actual = engine.iframe_body(&route, lease.asset()).unwrap();
            let mut stream = std::net::TcpStream::connect(&address).unwrap();
            write!(stream, "GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n").unwrap();
            let mut response = Vec::new();
            stream.read_to_end(&mut response).unwrap();
            let end = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            assert!(
                response.starts_with(b"HTTP/1.0 200 "),
                "{path}: {}",
                String::from_utf8_lossy(&response[..end])
            );
            assert_eq!(actual, response[end..], "{path}");
        }
    }
    #[test]
    fn init_body_loads_and_selects_tracks_from_a_real_file() {
        let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
            return;
        };
        let source = Arc::new(crate::source::DirSource::new(
            corpus.to_string_lossy().into_owned(),
        ));
        let engine = Engine::new(source, 4000).unwrap();
        let lease = engine
            .load_asset(&crate::context::Context::background(), "avc_aac.mp4")
            .unwrap();
        for (uri, mode, content_type) in [
            ("/dash/avc_aac.mp4/init-a1.mp4", InitMode::Dash, "audio/mp4"),
            (
                "/hlsfmp4/avc_aac.mp4/init-v1-a1.mp4",
                InitMode::Hls,
                "video/mp4",
            ),
        ] {
            let route = super::super::parse_route(uri).unwrap();
            let (body, got) = engine.init_body(mode, &route, lease.asset()).unwrap();
            assert_eq!(got, content_type);
            let boxes = super::super::walk_boxes(&body);
            assert_eq!(
                boxes.iter().map(|b| b.kind).collect::<Vec<_>>(),
                [*b"ftyp", *b"moov"]
            );
        }
        drop(lease);
        assert!(!engine.close(None));
    }
    #[test]
    fn mp4_bodies_match_go_server() {
        use std::io::{Read, Write};
        let Some(address) = std::env::var("VOD_TEST_GO_SERVER").ok() else {
            return;
        };
        let corpus = std::env::var_os("VOD_TEST_CORPUS").expect("VOD_TEST_CORPUS");
        let source = Arc::new(crate::source::DirSource::new(
            corpus.to_string_lossy().into_owned(),
        ));
        let engine = Engine::new(source, 4000).unwrap();
        for (file, path, mode) in [
            (
                "avc_aac.mp4",
                "/dash/avc_aac.mp4/init-a1.mp4",
                Some(InitMode::Dash),
            ),
            (
                "avc_aac.mp4",
                "/hlsfmp4/avc_aac.mp4/init-v1-a1.mp4",
                Some(InitMode::Hls),
            ),
            ("avc_aac.mp4", "/dash/avc_aac.mp4/fragment-1-v1.m4s", None),
            ("avc_aac.mp4", "/dash/avc_aac.mp4/fragment-2-a1.m4s", None),
            ("avc_aac.mp4", "/hlsfmp4/avc_aac.mp4/seg-2-v1-a1.m4s", None),
            ("avc_aac.mkv", "/hlsfmp4/avc_aac.mkv/seg-1-v1-a1.m4s", None),
            ("hevc_aac.mp4", "/dash/hevc_aac.mp4/fragment-2-v1.m4s", None),
            ("hevc_aac.mp4", "/hls/hevc_aac.mp4/seg-2-v1-a1.m4s", None),
            (
                "avc_aac_allkey.mp4",
                "/hlsfmp4/avc_aac_allkey.mp4/seg-3-v1-a1.m4s",
                None,
            ),
            (
                "avc_aac_vfr.mp4",
                "/hlsfmp4/avc_aac_vfr.mp4/seg-2-v1-a1.m4s",
                None,
            ),
            ("avc_flac.mkv", "/hls/avc_flac.mkv/seg-1-v1-a1.m4s", None),
            (
                "bunny_qt.mov",
                "/dash/bunny_qt.mov/init-a1.mp4",
                Some(InitMode::Dash),
            ),
        ] {
            let lease = engine
                .load_asset(&crate::context::Context::background(), file)
                .unwrap();
            let route = super::super::parse_route(path).unwrap();
            let (actual, _) = if let Some(mode) = mode {
                engine.init_body(mode, &route, lease.asset()).unwrap()
            } else {
                engine.fragment_body(&route, &lease).unwrap()
            };
            let mut stream = std::net::TcpStream::connect(&address).unwrap();
            write!(stream, "GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n").unwrap();
            let mut response = Vec::new();
            stream.read_to_end(&mut response).unwrap();
            let header_end = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            assert!(
                response.starts_with(b"HTTP/1.0 200 "),
                "{path}: {}",
                String::from_utf8_lossy(&response[..header_end])
            );
            let expected = &response[header_end..];
            let first_diff = actual.iter().zip(expected).position(|(a, b)| a != b);
            assert!(
                first_diff.is_none() && actual.len() == expected.len(),
                "{path}: Rust {} bytes, Go {} bytes, first difference {:?}",
                actual.len(),
                expected.len(),
                first_diff
            );
        }
    }
    #[test]
    fn hls_playlists_match_go_server() {
        use std::io::{Read, Write};
        let Some(address) = std::env::var("VOD_TEST_GO_SERVER").ok() else {
            return;
        };
        let corpus = std::env::var_os("VOD_TEST_CORPUS").expect("VOD_TEST_CORPUS");
        let source = Arc::new(crate::source::DirSource::new(
            corpus.to_string_lossy().into_owned(),
        ));
        let engine = Engine::new(source, 4000).unwrap();
        for (file, path, master) in [
            ("avc_aac.mp4", "/hls/avc_aac.mp4/master.m3u8", true),
            ("avc_aac.mp4", "/hls/avc_aac.mp4/index-v1-a1.m3u8", false),
            ("avc_aac.mp4", "/hlsfmp4/avc_aac.mp4/master.m3u8", true),
            (
                "avc_aac.mp4",
                "/hlsfmp4/avc_aac.mp4/index-v1-a1.m3u8",
                false,
            ),
            ("hevc_aac.mp4", "/hls/hevc_aac.mp4/master.m3u8", true),
            ("hevc_aac.mp4", "/hls/hevc_aac.mp4/index-v1-a1.m3u8", false),
            (
                "avc_aac_2audio.mp4",
                "/hls/avc_aac_2audio.mp4/master.m3u8",
                true,
            ),
            (
                "avc_aac.mkv",
                "/hlsfmp4/avc_aac.mkv/index-v1-a1.m3u8",
                false,
            ),
            ("subs_en.vtt", "/hls/subs_en.vtt/index.m3u8", false),
            (
                "avc_aac_movtext.mp4",
                "/hls/avc_aac_movtext.mp4/master.m3u8",
                true,
            ),
            (
                "avc_aac_movtext.mp4",
                "/hls/avc_aac_movtext.mp4/index-t1.m3u8",
                false,
            ),
        ] {
            let lease = engine
                .load_asset(&crate::context::Context::background(), file)
                .unwrap();
            let route = super::super::parse_route(path).unwrap();
            let actual = if master {
                engine.hls_master_body(&route, lease.asset()).unwrap()
            } else {
                engine.hls_index_body(&route, lease.asset()).unwrap()
            };
            let mut stream = std::net::TcpStream::connect(&address).unwrap();
            write!(stream, "GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n").unwrap();
            let mut response = Vec::new();
            stream.read_to_end(&mut response).unwrap();
            let header_end = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            assert!(
                response.starts_with(b"HTTP/1.0 200 "),
                "{path}: {}",
                String::from_utf8_lossy(&response[..header_end])
            );
            let expected = &response[header_end..];
            assert!(
                actual == expected,
                "{path}: Rust {} bytes, Go {} bytes, first difference {:?}",
                actual.len(),
                expected.len(),
                actual.iter().zip(expected).position(|(a, b)| a != b)
            );
        }
    }
    #[test]
    fn dash_manifests_match_go_server() {
        use std::io::{Read, Write};
        let Some(address) = std::env::var("VOD_TEST_GO_SERVER").ok() else {
            return;
        };
        let corpus = std::env::var_os("VOD_TEST_CORPUS").expect("VOD_TEST_CORPUS");
        let source = Arc::new(crate::source::DirSource::new(
            corpus.to_string_lossy().into_owned(),
        ));
        let engine = Engine::new(source, 4000).unwrap();
        for (file, path) in [
            ("avc_aac.mp4", "/dash/avc_aac.mp4/manifest.mpd"),
            ("avc_aac.mp4", "/dash/avc_aac.mp4/manifest-v1.mpd"),
            ("avc_aac.mp4", "/dash/avc_aac.mp4/manifest-a1.mpd"),
            ("avc_aac.mkv", "/dash/avc_aac.mkv/manifest.mpd"),
            ("hevc_aac.mp4", "/dash/hevc_aac.mp4/manifest.mpd"),
            (
                "avc_aac_2audio.mp4",
                "/dash/avc_aac_2audio.mp4/manifest-da2.mpd",
            ),
            ("subs_en.vtt", "/dash/subs_en.vtt/manifest.mpd"),
            (
                "avc_aac_movtext.mp4",
                "/dash/avc_aac_movtext.mp4/manifest.mpd",
            ),
        ] {
            let lease = engine
                .load_asset(&crate::context::Context::background(), file)
                .unwrap();
            let route = super::super::parse_route(path).unwrap();
            let actual = engine.dash_manifest_body(&route, lease.asset()).unwrap();
            let mut stream = std::net::TcpStream::connect(&address).unwrap();
            write!(stream, "GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n").unwrap();
            let mut response = Vec::new();
            stream.read_to_end(&mut response).unwrap();
            let header_end = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            assert!(
                response.starts_with(b"HTTP/1.0 200 "),
                "{path}: {}",
                String::from_utf8_lossy(&response[..header_end])
            );
            let expected = &response[header_end..];
            assert!(
                actual == expected,
                "{path}: Rust {} bytes, Go {} bytes, first difference {:?}\nRust: {}\nGo: {}",
                actual.len(),
                expected.len(),
                actual.iter().zip(expected).position(|(a, b)| a != b),
                String::from_utf8_lossy(&actual),
                String::from_utf8_lossy(expected)
            );
        }
    }
    #[test]
    fn ts_and_webm_bodies_match_go_server() {
        use std::io::{Read, Write};
        let Some(address) = std::env::var("VOD_TEST_GO_SERVER").ok() else {
            return;
        };
        let corpus = std::env::var_os("VOD_TEST_CORPUS").expect("VOD_TEST_CORPUS");
        let source = Arc::new(crate::source::DirSource::new(
            corpus.to_string_lossy().into_owned(),
        ));
        let engine = Engine::new(source, 4000).unwrap();
        for (file, path, kind) in [
            ("avc_aac.mp4", "/hls/avc_aac.mp4/seg-1-v1-a1.ts", 0),
            ("avc_aac.mp4", "/hls/avc_aac.mp4/seg-2-v1-a1.ts", 0),
            ("avc_aac.mkv", "/hls/avc_aac.mkv/seg-1-v1-a1.ts", 0),
            ("hevc_aac.mp4", "/hls/hevc_aac.mp4/seg-1-v1-a1.ts", 0),
            ("vp9_opus.mkv", "/dash/vp9_opus.mkv/init-v1.webm", 1),
            ("vp9_opus.mkv", "/dash/vp9_opus.mkv/fragment-1-v1.webm", 2),
            ("vp9_opus.mkv", "/dash/vp9_opus.mkv/init-a1.webm", 1),
            ("vp9_opus.mkv", "/dash/vp9_opus.mkv/fragment-2-a1.webm", 2),
        ] {
            let lease = engine
                .load_asset(&crate::context::Context::background(), file)
                .unwrap();
            let route = super::super::parse_route(path).unwrap();
            let actual = match kind {
                0 => engine.ts_body(&route, &lease),
                1 => engine.webm_init_body(&route, lease.asset()),
                _ => engine.webm_fragment_body(&route, &lease),
            }
            .unwrap()
            .0;
            let mut stream = std::net::TcpStream::connect(&address).unwrap();
            write!(stream, "GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n").unwrap();
            let mut response = Vec::new();
            stream.read_to_end(&mut response).unwrap();
            let header_end = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            assert!(
                response.starts_with(b"HTTP/1.0 200 "),
                "{path}: {}",
                String::from_utf8_lossy(&response[..header_end])
            );
            let expected = &response[header_end..];
            assert!(
                actual == expected,
                "{path}: Rust {} bytes, Go {} bytes, first difference {:?}",
                actual.len(),
                expected.len(),
                actual.iter().zip(expected).position(|(a, b)| a != b)
            );
        }
    }
}
