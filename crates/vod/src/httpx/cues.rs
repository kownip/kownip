//! Cues-driven ("lazy") Matroska serving.
//!
//! The whole-file path (`load_container_tracks`) parses every cluster once to
//! build exact per-track frame tables. For a large Matroska file that is a read
//! of the whole file before the first byte is served (a 59 GB remux never
//! finishes probing). Above `Engine::set_mkv_cues_min_size` a Matroska file
//! with Cues is served the way nginx-vod-module serves Matroska instead:
//!
//! - **Load (probe, master and index playlists, DASH manifest, init):** the
//!   EBML header, SeekHead, Info, Tracks and Cues only. The tracks carry no
//!   frames; their timeline is the Info duration. A DTS track or an HEVC track
//!   without a usable configuration also reads the first two cue intervals,
//!   because their codec parameters come from the first frame.
//! - **Timeline constants (once per asset, on the first segment, init-free
//!   fMP4 index or transcode request):** the first two cue intervals are parsed
//!   as the whole-file path parses its window, and the per-track constants the
//!   whole-file path applies (the minimum presentation delay, `shift_tracks`'
//!   late start, `start_at_first_video_frame`'s shift and its dropped leading
//!   audio) are kept, so later windows land on the same timeline.
//! - **Segment:** the clusters from the cue at or before the segment start to
//!   the first cue at or after its end, plus the planner's extra bytes, planned
//!   through the Cues (`mkv_get_read_frames_request`). The extra bytes reach
//!   the frames after the end, which give the last frames their durations.
//!
//! Policy for the files this cannot serve exactly:
//!
//! - **No Cues, unknown duration or unknown Segment size:** always the
//!   whole-file scan (there is nothing to plan a window from). Fine on local
//!   disk; a huge remote file without Cues stays slow to load.
//! - **Small files (below the threshold):** always the whole-file scan, so
//!   every output stays byte-identical to the goldens.
//! - **An index-store hit** (B2) is a whole-file asset and still wins.
//!
//! What a Cues-loaded asset loses against the whole-file scan:
//!
//! - Track bitrates are estimates (Segment size over duration, split by
//!   track) instead of the frame-table sum; the probe frame rate is 0.
//! - Durations come from the Info element, not the frame tables; the segment
//!   count and the last segment's length can differ by a few milliseconds,
//!   and the init segments carry the Info durations and a 0 esds bitrate.
//! - The I-frames playlist needs every key frame: it answers 400.
//! - Embedded text subtitles (SRT, ASS, WebVTT) and raw PGS are not offered:
//!   their blocks live in the clusters.
//! - Exactness assumes every key frame of the first track starts a cue, closed
//!   GOPs, and the same minimum presentation delay as in the first two GOPs;
//!   a file that breaks these still plays, with boundaries on cue times.
use super::{FrameWindowReader, ReadCounters};
use crate::{error::Result, media, source::File};
use std::sync::OnceLock;

/// The default `Engine::set_mkv_cues_min_size`: Matroska files at or above
/// this size load through their Cues.
pub const DEFAULT_MKV_CUES_MIN_SIZE: u64 = 256 << 20;

/// The Cues-loaded state of a Matroska asset.
pub struct MkvLazy {
    pub base: Box<dyn media::BaseMetadata>,
    pub cues: crate::mkv::CueIndex,
    pub timeline: OnceLock<LazyTimeline>,
}

impl std::fmt::Debug for MkvLazy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MkvLazy")
            .field("cues", &self.cues)
            .field("timeline", &self.timeline.get())
            .finish()
    }
}

/// Per-track constants that put a window's raw cluster timeline on the
/// whole-file timeline (all in the track's ticks).
#[derive(Clone, Debug, Default)]
pub struct LazyTimeline {
    /// Added to a raw decode time: `timeline_late - shift - start_shift`.
    pub offsets: Vec<i64>,
    /// The first decode time on the final timeline; earlier frames (audio
    /// before the first video frame) are dropped, as the whole-file path does.
    pub first_dts: Vec<u64>,
    /// The minimum presentation delay the whole-file path subtracts.
    pub min_pts: Vec<i64>,
    /// `presentation_origin_millis` of the whole-file tracks.
    pub origin_ms: u64,
    /// `timeline_late` / `start_shift` per track, for the served tracks.
    pub late: Vec<u64>,
    pub start_shift: Vec<u64>,
}

fn av(track: &media::Track) -> bool {
    track.media_info.media_type == media::MediaType::Video
        || track.media_info.media_type == media::MediaType::Audio
}

fn needs_first_frame(track: &media::Track) -> bool {
    let info = &track.media_info;
    info.codec_id == media::CodecId::DTS
        || (info.codec_id == media::CodecId::HEVC
            && info.extra_data.len() == 23
            && info.extra_data[22] == 0)
}

/// Build the frameless tracks of a Cues load. `tracks` are the metadata tracks.
#[allow(clippy::too_many_arguments)]
pub fn load_lazy(
    counters: &ReadCounters,
    logger: &crate::transcode::log::Logger,
    file: &dyn File,
    base: Box<dyn media::BaseMetadata>,
    cues: crate::mkv::CueIndex,
    mut tracks: media::TrackArray,
    ignore_edit_list: bool,
) -> Result<(media::TrackArray, MkvLazy)> {
    let lazy = MkvLazy {
        base,
        cues,
        timeline: OnceLock::new(),
    };
    if tracks.tracks.iter().any(needs_first_frame) {
        let (timeline, mut first) = startup(counters, file, &lazy, ignore_edit_list)?;
        super::enrich_mkv_tracks(counters, logger, file, &mut first);
        for (out, track) in tracks.tracks.iter_mut().zip(&first) {
            if needs_first_frame(out) {
                out.media_info = track.media_info.clone();
            }
        }
        let _ = lazy.timeline.set(timeline);
    }
    for track in &mut tracks.tracks {
        track.frames.clear();
        track.subtitle_blocks.clear();
        track.subtitle_payloads = None;
        if av(track) {
            track.first_frame_time_offset = 0;
            track.total_frames_duration = lazy.cues.duration;
        }
    }
    estimate_bitrates(&mut tracks.tracks, &lazy.cues);
    Ok((tracks, lazy))
}

/// Split the Segment's average bitrate over the tracks that carry none.
fn estimate_bitrates(tracks: &mut [media::Track], cues: &crate::mkv::CueIndex) {
    if cues.duration == 0 || cues.timescale == 0 {
        return;
    }
    let total = (cues.segment_size as u128 * 8 * cues.timescale as u128 / cues.duration as u128)
        .min(u32::MAX as u128) as u64;
    let known: u64 = tracks
        .iter()
        .filter(|t| av(t))
        .map(|t| t.media_info.bitrate as u64)
        .sum();
    let mut rest = total.saturating_sub(known);
    // Audio without a declared rate: a nominal 128 kbit/s per channel pair.
    for track in tracks.iter_mut() {
        let info = &mut track.media_info;
        if info.media_type == media::MediaType::Audio && info.bitrate == 0 {
            let channels = info.audio.as_ref().map_or(2, |a| a.channels.max(1)) as u64;
            let guess = (128_000 * channels.div_ceil(2)).min(rest / 2);
            info.bitrate = guess as u32;
            rest -= guess;
        }
    }
    let unknown = tracks
        .iter()
        .filter(|t| t.media_info.media_type == media::MediaType::Video && t.media_info.bitrate == 0)
        .count() as u64;
    for track in tracks.iter_mut() {
        let info = &mut track.media_info;
        if info.media_type == media::MediaType::Video && info.bitrate == 0 {
            info.bitrate = (rest / unknown.max(1)) as u32;
        }
    }
}

fn reader<'a>(counters: &'a ReadCounters, file: &'a dyn File) -> FrameWindowReader<'a> {
    FrameWindowReader {
        counters,
        file,
        offset: 0,
        size: file.size().max(0) as u64,
        head: &[],
    }
}

/// Parse the first two cue intervals exactly as the whole-file path parses
/// its window, and derive the timeline constants from them.
fn startup(
    counters: &ReadCounters,
    file: &dyn File,
    lazy: &MkvLazy,
    ignore_edit_list: bool,
) -> Result<(LazyTimeline, Vec<media::Track>)> {
    let keys = &lazy.cues.key_times;
    let end = keys.get(2).copied().unwrap_or(lazy.cues.duration);
    let mut r = reader(counters, file);
    let window = crate::mkv::Demuxer
        .read_cue_window(
            lazy.base.as_ref(),
            &mut r,
            0,
            end,
            file.size().max(0) as u64,
            None,
            false,
        )
        .map_err(super::map_demuxer_error)?;
    let mut tracks = window.tracks;
    if super::start_at_first_video_frame_applies(ignore_edit_list) {
        media::start_at_first_video_frame(&mut tracks);
    }
    let mut tl = LazyTimeline {
        origin_ms: super::presentation_origin_millis(&tracks),
        ..Default::default()
    };
    for (i, t) in tracks.iter().enumerate() {
        let min = window.min_pts_delays.get(i).copied().unwrap_or(0);
        let shift = min.min(0).unsigned_abs();
        tl.min_pts.push(min);
        tl.offsets.push(
            (t.timeline_late as i64)
                .wrapping_sub(shift as i64)
                .wrapping_sub(t.start_shift as i64),
        );
        tl.first_dts.push(if t.frames.is_empty() {
            0
        } else {
            t.first_frame_time_offset
        });
        tl.late.push(t.timeline_late);
        tl.start_shift.push(t.start_shift);
    }
    Ok((tl, tracks))
}

impl MkvLazy {
    /// The timeline constants, parsing the first cue intervals once.
    pub fn timeline(
        &self,
        counters: &ReadCounters,
        file: &dyn File,
        ignore_edit_list: bool,
    ) -> Result<&LazyTimeline> {
        if let Some(tl) = self.timeline.get() {
            return Ok(tl);
        }
        let (tl, _) = startup(counters, file, self, ignore_edit_list)?;
        let _ = self.timeline.set(tl);
        Ok(self.timeline.get().expect("timeline was just set"))
    }

    /// The key-frame grid (`key_frame_grid`'s shape) from the cue times of
    /// the first video track, on the final timeline.
    pub fn key_frame_grid(&self, tracks: &[media::Track]) -> Option<(Vec<u32>, i64)> {
        let tl = self.timeline.get()?;
        let (vi, video) = tracks
            .iter()
            .enumerate()
            .find(|(_, t)| t.media_info.media_type == media::MediaType::Video)?;
        let scale = video.media_info.timescale as u64;
        let offset = *tl.offsets.get(vi)?;
        let at = |raw: u64| (raw as i64).wrapping_add(offset).max(0) as u64;
        let first = *self.cues.key_times.first()?;
        if scale == 0 || at(first) != 0 {
            return None;
        }
        let bounds: Vec<u64> = self
            .cues
            .key_times
            .iter()
            .map(|&k| at(k).wrapping_mul(1000) / scale)
            .collect();
        if bounds.len() < 2 {
            return None;
        }
        let mut durations: Vec<u32> = bounds
            .windows(2)
            .map(|p| p[1].wrapping_sub(p[0]) as u32)
            .collect();
        let end = at(self.cues.duration).wrapping_mul(1000) / scale;
        durations.push(end.saturating_sub(*bounds.last().unwrap()) as u32);
        Some((durations, bounds[0] as i64))
    }

    /// Read and normalise the frames of `[start_ms, end_ms)` (`None`: to the
    /// end) for every track. Tracks keep the metadata of `skeleton`.
    pub fn window_tracks(
        &self,
        counters: &ReadCounters,
        file: &dyn File,
        tl: &LazyTimeline,
        skeleton: &[media::Track],
        start_ms: u64,
        end_ms: Option<u64>,
    ) -> Result<Vec<media::Track>> {
        let scale = self.cues.timescale as u64;
        let to_ticks = |ms: u64| ms.wrapping_mul(scale) / 1000;
        let offsets: Vec<i64> = skeleton
            .iter()
            .enumerate()
            .filter(|(_, t)| av(t))
            .map(|(i, _)| tl.offsets.get(i).copied().unwrap_or(0))
            .collect();
        let max_off = offsets.iter().copied().max().unwrap_or(0);
        let min_off = offsets.iter().copied().min().unwrap_or(0);
        // The earliest raw time any track needs (`to_ticks` rounds down).
        let s_raw = (to_ticks(start_ms) as i64).wrapping_sub(max_off).max(0) as u64;
        let times = &self.cues.times;
        let at = times.iter().rposition(|&t| t <= s_raw);
        // The planner reads up to the first cue at or after the latest raw
        // time any track needs (rounded up), plus its extra bytes: enough for
        // the successor of the segment's last frame, which gives its duration.
        let end = match end_ms {
            None => u64::MAX,
            Some(e) => {
                let ticks = e.wrapping_mul(scale).div_ceil(1000) as i64;
                ticks.wrapping_sub(min_off).max(0) as u64
            }
        };
        let end = end.min(self.cues.duration);
        let mut r = reader(counters, file);
        let mut read = |start| {
            crate::mkv::Demuxer
                .read_cue_window(
                    self.base.as_ref(),
                    &mut r,
                    start,
                    end,
                    file.size().max(0) as u64,
                    Some(tl.min_pts.clone()),
                    true,
                )
                .map_err(super::map_demuxer_error)
        };
        let mut window = read(at.map_or(0, |i| times[i]))?;
        // A track other than the first whose window starts a frame or more
        // (and under a second) after the raw time the segment needs from it
        // lost frames stored before the start cue's cluster (a laced audio
        // block that began in the previous cluster): read once more from the
        // cue before.
        let late = |window: &crate::mkv::CueWindow| {
            let start = to_ticks(start_ms) as i64;
            let av_tracks = skeleton.iter().zip(&window.tracks).enumerate();
            av_tracks
                .filter(|(_, (t, _))| av(t))
                .skip(1)
                .any(|(i, (_, raw))| {
                    let need = start.wrapping_sub(tl.offsets.get(i).copied().unwrap_or(0));
                    let first = raw.first_frame_time_offset as i64;
                    raw.frames.first().is_some_and(|f| {
                        (f.duration as i64..scale as i64).contains(&first.wrapping_sub(need))
                    })
                })
        };
        if let Some(i) = at.filter(|&i| i > 0 && late(&window)) {
            window = read(times[i - 1])?;
        }
        let mut out = Vec::with_capacity(skeleton.len());
        for (i, (base, raw)) in skeleton.iter().zip(window.tracks).enumerate() {
            let mut track = base.clone();
            track.frames.clear();
            track.timeline_late = tl.late.get(i).copied().unwrap_or(0);
            track.start_shift = tl.start_shift.get(i).copied().unwrap_or(0);
            if !av(base) || raw.frames.is_empty() {
                track.total_frames_duration = 0;
                out.push(track);
                continue;
            }
            let offset = tl.offsets.get(i).copied().unwrap_or(0);
            let floor = tl.first_dts.get(i).copied().unwrap_or(0);
            let mut dts = (raw.first_frame_time_offset as i64).wrapping_add(offset);
            let mut frames = raw.frames.into_iter().peekable();
            while let Some(f) = frames.peek() {
                if dts >= floor as i64 {
                    break;
                }
                dts = dts.wrapping_add(f.duration as i64);
                frames.next();
            }
            track.frames = frames.collect();
            track.first_frame_time_offset = dts.max(0) as u64;
            track.total_frames_duration = track
                .frames
                .iter()
                .fold(0u64, |v, f| v.wrapping_add(f.duration as u64));
            track.frame_count = track.frames.len() as u32;
            track.key_frame_count = track.frames.iter().filter(|f| f.key_frame != 0).count() as u32;
            track.total_frames_size = track.frames.iter().map(|f| f.size as u64).sum();
            out.push(track);
        }
        Ok(out)
    }
}

/// `presentation_origin_millis` for any asset. A Cues-loaded asset has no
/// frames at load, and the value must not change once its timeline is read
/// (it is part of the transcode stream key), so it is the first key cue: the
/// first video frame to present, for a closed first GOP.
pub fn asset_presentation_origin_millis(asset: &super::Asset) -> u64 {
    match &asset.mkv_lazy {
        Some(lazy) if lazy.cues.timescale != 0 => lazy
            .cues
            .key_times
            .first()
            .map_or(0, |&t| media::rescale_time(t, lazy.cues.timescale, 1000)),
        Some(_) => 0,
        None => super::presentation_origin_millis(&asset.tracks),
    }
}
