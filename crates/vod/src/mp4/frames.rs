//! Sample-table validation and frame parsing from internal/mp4/frames.go.
use super::atoms::*;
use crate::{error::Error, media};

fn validate_table(p: &[u8], label: &str, size: u64, nonzero: bool) -> Result<u32, Error> {
    if p.len() < 8 {
        return Err(bad_data!("{}: atom size {} too small", label, p.len()));
    }
    let n = be32(&p[4..8]);
    if nonzero && n == 0 {
        return Err(bad_data!("{}: zero entries", label));
    }
    if n as u64 >= (i32::MAX as u64 - 8) / size {
        return Err(bad_data!("{}: number of entries {} too big", label, n));
    }
    if (p.len() as u64) < 8 + n as u64 * size {
        return Err(bad_data!(
            "{}: atom size {} too small to hold {} entries",
            label,
            p.len(),
            n
        ));
    }
    Ok(n)
}
// port of mp4_parser_validate_stts_data (vod/mp4/mp4_parser_base.c:141)
pub(super) fn validate_stts(p: &[u8]) -> Result<u32, Error> {
    validate_table(p, "validate_stts_data", 8, false)
}
// port of mp4_parser_validate_stss_atom (vod/mp4/mp4_parser_base.c:172)
pub(super) fn validate_stss(p: &[u8]) -> Result<u32, Error> {
    validate_table(p, "validate_stss_atom", 4, false)
}
// port of mp4_parser_validate_ctts_atom (vod/mp4/mp4_parser_base.c:205)
pub(super) fn validate_ctts(p: &[u8]) -> Result<u32, Error> {
    validate_table(p, "validate_ctts_atom", 8, true)
}
// port of mp4_parser_validate_stsc_atom (vod/mp4/mp4_parser_base.c:245)
pub(super) fn validate_stsc(p: &[u8]) -> Result<u32, Error> {
    validate_table(p, "validate_stsc_atom", 12, true)
}

#[derive(Default)]
pub(super) struct StszField {
    pub uniform: u32,
    pub bits: u32,
    pub entries: u32,
}
// port of mp4_parser_validate_stsz_atom (vod/mp4/mp4_parser_base.c:285)
pub(super) fn validate_stsz(name: &str, p: &[u8], last_frame: u32) -> Result<StszField, Error> {
    let mut f = StszField::default();
    if p.len() < 12 {
        return Err(bad_data!(
            "validate_stsz_atom: atom size {} too small",
            p.len()
        ));
    }
    if name == "stz2" {
        f.bits = p[11] as u32;
        if f.bits == 0 {
            return Err(bad_data!("validate_stsz_atom: field size is zero"));
        }
    } else {
        f.uniform = be32(&p[4..8]);
        if f.uniform != 0 {
            if f.uniform > media::MAX_FRAME_SIZE {
                return Err(bad_data!(
                    "validate_stsz_atom: uniform size {} is too big",
                    f.uniform
                ));
            }
            f.entries = be32(&p[8..12]);
            return Ok(f);
        }
        f.bits = 32;
    }
    f.entries = be32(&p[8..12]);
    if f.entries < last_frame {
        return Err(bad_data!(
            "validate_stsz_atom: number of entries {} smaller than last frame {}",
            f.entries,
            last_frame
        ));
    }
    if f.entries as u64 >= i32::MAX as u64 / f.bits as u64 {
        return Err(bad_data!(
            "validate_stsz_atom: number of entries {} too big for size {} bits",
            f.entries,
            f.bits
        ));
    }
    if (p.len() as u64) < 12 + f.entries as u64 * f.bits as u64 / 8 {
        return Err(bad_data!(
            "validate_stsz_atom: atom size {} too small to hold {} entries of {} bits",
            p.len(),
            f.entries,
            f.bits
        ));
    }
    Ok(f)
}
// port of mp4_parser_validate_stco_data (vod/mp4/mp4_parser_base.c:359)
pub(super) fn validate_stco(name: &str, p: &[u8], last_chunk: u32) -> Result<(u32, usize), Error> {
    if p.len() < 8 {
        return Err(bad_data!(
            "validate_stco_data: atom size {} too small",
            p.len()
        ));
    }
    let n = be32(&p[4..8]);
    if n < last_chunk {
        return Err(bad_data!(
            "validate_stco_data: number of entries {} smaller than last chunk {}",
            n,
            last_chunk
        ));
    }
    let size = if name == "co64" { 8 } else { 4 };
    if n as u64 >= (i32::MAX as u64 - 8) / size as u64 {
        return Err(bad_data!(
            "validate_stco_data: number of entries {} too big",
            n
        ));
    }
    if (p.len() as u64) < 8 + n as u64 * size as u64 {
        return Err(bad_data!(
            "validate_stco_data: atom size {} too small to hold {} entries",
            p.len(),
            n
        ));
    }
    Ok((n, size))
}

// port of mp4_parser_find_stss_entry (vod/mp4/mp4_parser_base.c:484)
/// The last key frame at or before `frame_index` (0 when there is none).
fn prev_stss_key(frame_index: u32, first: &[u8], entries: u32) -> u32 {
    let idx = find_stss_entry(frame_index, first, entries);
    let key = |i: u32| be32(&first[i as usize * 4..]).wrapping_sub(1);
    if idx < entries && key(idx) == frame_index {
        frame_index
    } else if idx == 0 || entries == 0 {
        0
    } else {
        key(idx.min(entries) - 1)
    }
}

fn find_stss_entry(frame_index: u32, first: &[u8], entries: u32) -> u32 {
    let target = frame_index.wrapping_add(1);
    let mut left = 0i64;
    let mut right = entries as i64 - 1;
    while left <= right {
        let mid = (left + right) / 2;
        let off = mid as usize * 4;
        let v = be32(&first[off..off + 4]);
        if v < target {
            left = mid + 1;
        } else if v > target {
            right = mid - 1;
        } else {
            return mid as u32;
        }
    }
    left as u32
}

fn stts_entry(payload: &[u8], i: u32) -> (u32, u32) {
    let off = 8 + i as usize * 8;
    (
        be32(&payload[off..off + 4]),
        be32(&payload[off + 4..off + 8]),
    )
}

fn parse_saiz_senc(moov: &[u8], saiz: &AtomInfo, senc: &AtomInfo) -> Result<(), Error> {
    if (!saiz.present() || saiz.payload(moov).is_empty())
        && (!senc.present() || senc.payload(moov).is_empty())
    {
        return Ok(());
    }
    Err(bad_data!("encrypted input (saiz/senc) is not supported"))
}

// port of mp4_parser_compare_tracks (vod/mp4/mp4_parser.c:3176)
fn align_tracks(tracks: &mut [super::tracks::TrackMeta]) {
    tracks.sort_by_key(|t| (t.info.media_type, t.track_index));
}

fn subtitle_blocks_from_frames(
    frames: &[media::Frame],
    first_offset: u64,
    timescale: u32,
) -> (Vec<media::SubtitleBlock>, bool) {
    let truncated = frames.len() > 20000;
    let mut dts = first_offset;
    let mut blocks = Vec::with_capacity(frames.len().min(20000));
    for f in frames.iter().take(20000) {
        let pts = dts.wrapping_add(f.pts_delay as u64);
        blocks.push(media::SubtitleBlock {
            offset: f.offset,
            size: f.size,
            start_ms: media::rescale_time(pts, timescale, 1000) as u32,
            duration_ms: media::rescale_time(f.duration as u64, timescale, 1000) as u32,
        });
        dts = dts.wrapping_add(f.duration as u64);
    }
    (blocks, truncated)
}

fn raw_stsd(tm: &super::tracks::TrackMeta, moov: &[u8], parse_type: u32) -> Vec<u8> {
    if parse_type & media::PARSE_FLAG_SAVE_RAW_ATOMS == 0 || !tm.trak.stsd.present() {
        return Vec::new();
    }
    let raw = tm.trak.stsd.raw(moov);
    if tm.info.media_type == media::MediaType::Audio && !iso_audio_sample_entry(raw) {
        return Vec::new();
    }
    raw.to_vec()
}

fn iso_audio_sample_entry(stsd: &[u8]) -> bool {
    const ENTRY_START: usize = 16;
    const MIN_ENTRY: usize = 36;
    if stsd.len() < ENTRY_START + MIN_ENTRY {
        return false;
    }
    let size = be32(&stsd[ENTRY_START..]) as usize;
    if size < MIN_ENTRY || size > stsd.len() - ENTRY_START {
        return false;
    }
    let entry = &stsd[ENTRY_START..ENTRY_START + size];
    if be16(&entry[16..18]) != 0 {
        return false;
    }
    let mut off = 36;
    while off + 8 <= entry.len() {
        let size = be32(&entry[off..]) as usize;
        if size < 8 || size > entry.len() - off {
            break;
        }
        if &entry[off + 4..off + 8] == b"wave" {
            return false;
        }
        off += size;
    }
    true
}

#[derive(Default)]
struct FramesCtx {
    info: media::MediaInfo,
    max_frame_count: u32,
    clip_from_ms: u32,
    clip_to_ms: u32,
    mvhd_timescale: u32,
    rng: media::Range,
    clip_from: u64,
    stss_pos: Vec<u8>,
    stss_entries: u32,
    /// Key frames of a video track that an edit list trims: the cut starts at
    /// the key frame before it, never after it.
    trim_stss_pos: Vec<u8>,
    trim_stss_entries: u32,
    /// The video track's pre-roll (its cut minus the key frame it starts at), in
    /// ticks of `trim_shift_timescale`. Every trimmed track is moved later by it
    /// so that no time is negative.
    trim_shift: u64,
    trim_shift_timescale: u32,
    /// An earlier track was trimmed, so later tracks must not inherit its cut.
    trim_seen: bool,
    /// This track is trimmed by its own edit-list media_time.
    trimmed: bool,
    clip_to: u32,
    first_time_offset: u64,
    clip_from_frame_offset: i32,
    total_duration: u64,
    first_frame: u32,
    last_frame: u32,
    stss_start_index: u32,
    dts_shift: u32,
    frames: Vec<media::Frame>,
    key_frame_count: u32,
    first_chunk_frame_index: u32,
    first_frame_chunk_offset: u64,
    chunk_equals_sample: bool,
    total_size: u64,
    max_frames_size: u64,
}

// port of mp4_parser_parse_ctts_atom (vod/mp4/mp4_parser.c:1216)
fn parse_ctts(moov: &[u8], a: &AtomInfo, c: &mut FramesCtx) -> Result<(), Error> {
    let p = a.payload(moov);
    if !a.present() || p.is_empty() {
        return Ok(());
    }
    let entries = validate_ctts(p)?;
    let offset = |i: u32| -> i32 { be32(&p[12 + i as usize * 8..16 + i as usize * 8]) as i32 };
    let count = |i: u32| -> u32 { be32(&p[8 + i as usize * 8..12 + i as usize * 8]) };
    let mut cur = 0;
    let mut sample_duration = offset(0);
    let mut shift = if sample_duration < 0 {
        sample_duration.wrapping_neg() as u32
    } else {
        0
    };
    let mut sample_count = count(0);
    let mut frame_index = 0u32;
    while c.first_frame >= frame_index.wrapping_add(sample_count) {
        frame_index = frame_index.wrapping_add(sample_count);
        cur += 1;
        if cur >= entries {
            return Ok(());
        }
        sample_duration = offset(cur);
        if sample_duration < 0 {
            shift = shift.max(sample_duration.wrapping_neg() as u32);
        }
        sample_count = count(cur);
    }
    sample_count = sample_count.wrapping_sub(c.first_frame.wrapping_sub(frame_index));
    let mut pos = 0usize;
    loop {
        let limit = pos
            .saturating_add(sample_count as usize)
            .min(c.frames.len());
        while pos < limit {
            c.frames[pos].pts_delay = sample_duration as u32;
            pos += 1;
        }
        if pos >= c.frames.len() {
            break;
        }
        cur += 1;
        if cur >= entries {
            break;
        }
        sample_duration = offset(cur);
        if sample_duration < 0 {
            shift = shift.max(sample_duration.wrapping_neg() as u32);
        }
        sample_count = count(cur);
    }
    c.dts_shift = shift;
    if c.info.media_type == media::MediaType::Video {
        c.info
            .video
            .get_or_insert_with(Default::default)
            .initial_pts_delay = shift.wrapping_add(be32(&p[12..16]));
    }
    Ok(())
}

// port of mp4_parser_parse_ctts_atom_initial_pts_delay (vod/mp4/mp4_parser.c:1166)
fn parse_ctts_initial(moov: &[u8], a: &AtomInfo, c: &mut FramesCtx) -> Result<(), Error> {
    let p = a.payload(moov);
    if !a.present() || p.is_empty() || c.info.media_type != media::MediaType::Video {
        return Ok(());
    }
    let entries = validate_ctts(p)?.min(100);
    let mut shift = 0u32;
    for i in 0..entries as usize {
        let d = be32(&p[12 + i * 8..16 + i * 8]) as i32;
        if d < 0 {
            shift = shift.max(d.wrapping_neg() as u32);
        }
    }
    c.info
        .video
        .get_or_insert_with(Default::default)
        .initial_pts_delay = shift.wrapping_add(be32(&p[12..16]));
    Ok(())
}

// port of mp4_parser_parse_stss_atom (vod/mp4/mp4_parser.c:1903)
fn parse_stss(moov: &[u8], a: &AtomInfo, c: &mut FramesCtx) -> Result<(), Error> {
    let p = a.payload(moov);
    if !a.present() || p.is_empty() {
        for frame in &mut c.frames {
            frame.key_frame = 1;
        }
        c.key_frame_count = c.frames.len() as u32;
        return Ok(());
    }
    let entries = validate_stss(p)?;
    for frame in &mut c.frames {
        frame.key_frame = 0;
    }
    let mut start = c.stss_start_index;
    if start == 0 && c.first_frame > 0 {
        start = find_stss_entry(c.first_frame, &p[8..], entries);
    }
    for i in start as usize..entries as usize {
        let frame_index = be32(&p[8 + i * 4..12 + i * 4]).wrapping_sub(1);
        if frame_index < c.first_frame {
            return Err(bad_data!("stss frame indexes are not strictly ascending"));
        }
        if frame_index >= c.last_frame {
            break;
        }
        let frame = &mut c.frames[(frame_index - c.first_frame) as usize];
        if frame.key_frame == 0 {
            frame.key_frame = 1;
            c.key_frame_count = c.key_frame_count.wrapping_add(1);
        }
    }
    Ok(())
}

// port of mp4_parser_parse_stsz_atom (vod/mp4/mp4_parser.c:1809)
fn parse_stsz(name: &str, moov: &[u8], a: &AtomInfo, c: &mut FramesCtx) -> Result<(), Error> {
    let p = a.payload(moov);
    let f = validate_stsz(name, p, c.last_frame)?;
    let first_in_chunk = c.first_frame.wrapping_sub(c.first_chunk_frame_index);
    if f.uniform != 0 {
        c.first_frame_chunk_offset = first_in_chunk as u64 * f.uniform as u64;
        for frame in &mut c.frames {
            frame.size = f.uniform;
        }
        c.total_size = c
            .total_size
            .wrapping_add(f.uniform as u64 * c.frames.len() as u64);
    } else {
        let width = match f.bits {
            32 => 4,
            16 => 2,
            8 => 1,
            _ => return Err(bad_data!("stsz unsupported field size {}", f.bits)),
        };
        let mut pos = 12 + c.first_chunk_frame_index as usize * width;
        let read = |pos: usize| -> u32 {
            match width {
                4 => be32(&p[pos..pos + 4]),
                2 => be16(&p[pos..pos + 2]) as u32,
                _ => p[pos] as u32,
            }
        };
        for _ in 0..first_in_chunk {
            c.first_frame_chunk_offset = c.first_frame_chunk_offset.wrapping_add(read(pos) as u64);
            pos += width;
        }
        for frame in &mut c.frames {
            let size = read(pos);
            pos += width;
            if width == 4 && size > media::MAX_FRAME_SIZE {
                return Err(bad_data!("stsz frame size {} too big", size));
            }
            c.total_size = c.total_size.wrapping_add(size as u64);
            frame.size = size;
        }
    }
    if c.total_size > c.max_frames_size {
        return Err(bad_data!(
            "stsz total frames size {} exceeds the limit {}",
            c.total_size,
            c.max_frames_size
        ));
    }
    Ok(())
}

// port of mp4_parser_parse_stsz_atom_total_size_estimate_only (vod/mp4/mp4_parser.c:1740)
fn stsz_total_estimate(
    name: &str,
    moov: &[u8],
    a: &AtomInfo,
    c: &mut FramesCtx,
) -> Result<(), Error> {
    let p = a.payload(moov);
    let f = validate_stsz(name, p, c.last_frame)?;
    if f.uniform != 0 {
        c.total_size = f.entries as u64 * f.uniform as u64;
        return Ok(());
    }
    let count = f.entries.min(100000);
    let width = match f.bits {
        32 => 4,
        16 => 2,
        8 => 1,
        _ => return Err(bad_data!("stsz estimate unsupported field size {}", f.bits)),
    };
    for i in 0..count as usize {
        let pos = 12 + i * width;
        let size = match width {
            4 => be32(&p[pos..pos + 4]),
            2 => be16(&p[pos..pos + 2]) as u32,
            _ => p[pos] as u32,
        };
        c.total_size = c.total_size.wrapping_add(size as u64);
    }
    if count != f.entries {
        c.total_size = c.total_size.wrapping_mul(f.entries as u64) / count as u64;
    }
    Ok(())
}

// port of mp4_parser_parse_stco_atom (vod/mp4/mp4_parser.c:1327)
fn parse_stco(name: &str, moov: &[u8], a: &AtomInfo, c: &mut FramesCtx) -> Result<(), Error> {
    let p = a.payload(moov);
    let (entries, size) = validate_stco(name, p, 0)?;
    if c.frames.is_empty() {
        return Ok(());
    }
    let chunk_off = |i: u32| {
        let pos = 8 + i as usize * size;
        if size == 8 {
            be64(&p[pos..pos + 8])
        } else {
            be32(&p[pos..pos + 4]) as u64
        }
    };
    if c.chunk_equals_sample {
        if entries < c.last_frame {
            return Err(bad_data!(
                "stco number of entries {} smaller than last frame {}",
                entries,
                c.last_frame
            ));
        }
        for (i, frame) in c.frames.iter_mut().enumerate() {
            frame.offset = chunk_off(c.first_frame.wrapping_add(i as u32));
        }
        return Ok(());
    }
    let last_chunk = c.frames.last().unwrap().key_frame;
    if last_chunk >= entries {
        return Err(bad_data!(
            "stco number of entries {} smaller than last chunk {}",
            entries,
            last_chunk
        ));
    }
    let mut cur_chunk = c.frames[0].key_frame;
    let mut file_off = chunk_off(cur_chunk).wrapping_add(c.first_frame_chunk_offset);
    for frame in &mut c.frames {
        if frame.key_frame != cur_chunk {
            cur_chunk = frame.key_frame;
            file_off = chunk_off(cur_chunk);
        }
        frame.offset = file_off;
        file_off = file_off.wrapping_add(frame.size as u64);
    }
    Ok(())
}

// port of mp4_parser_parse_stsc_atom (vod/mp4/mp4_parser.c:1428)
fn parse_stsc(moov: &[u8], a: &AtomInfo, c: &mut FramesCtx) -> Result<(), Error> {
    let p = a.payload(moov);
    let entries = validate_stsc(p)?;
    if entries == 1 && p.len() >= 16 && &p[8..16] == b"\0\0\0\x01\0\0\0\x01" {
        c.chunk_equals_sample = true;
        c.first_chunk_frame_index = 0;
        return Ok(());
    }
    let get = |i: u32| {
        let o = 8 + i as usize * 12;
        (be32(&p[o..o + 4]), be32(&p[o + 4..o + 8]))
    };
    let (mut next_chunk, _) = get(0);
    if next_chunk != 1 {
        return Err(bad_data!("stsc first chunk index is not 1"));
    }
    let mut frame_index = 0u32;
    let mut cur = 0u32;
    if frame_index < c.first_frame {
        while cur + 1 < entries {
            let cur_chunk = next_chunk;
            next_chunk = get(cur + 1).0;
            if next_chunk <= cur_chunk {
                return Err(bad_data!(
                    "stsc chunk index {} is smaller than the previous index {} (1)",
                    next_chunk,
                    cur_chunk
                ));
            }
            let samples = get(cur).1;
            if samples == 0 {
                return Err(bad_data!("stsc invalid samples per chunk {}", samples));
            }
            let entry_samples = (next_chunk - cur_chunk) as u64 * samples as u64;
            if entry_samples > u32::MAX as u64 - frame_index as u64 {
                return Err(bad_data!(
                    "stsc number of samples per entry {} is too big",
                    entry_samples
                ));
            }
            if frame_index + entry_samples as u32 > c.first_frame {
                next_chunk = cur_chunk;
                break;
            }
            frame_index += entry_samples as u32;
            cur += 1;
        }
    }
    let mut samples = get(cur).1;
    if samples == 0 {
        return Err(bad_data!("stsc samples per chunk is zero"));
    }
    let mut cur_chunk = next_chunk;
    if cur + 1 < entries {
        next_chunk = get(cur + 1).0;
        if next_chunk <= cur_chunk {
            return Err(bad_data!(
                "stsc chunk index {} is smaller than the previous index {} (2)",
                next_chunk,
                cur_chunk
            ));
        }
    } else {
        next_chunk = u32::MAX;
    }
    let skip = c.first_frame.wrapping_sub(frame_index) / samples;
    if skip >= next_chunk.wrapping_sub(cur_chunk) {
        return Err(bad_data!("stsc failed to find first frame chunk"));
    }
    cur_chunk = cur_chunk.wrapping_add(skip);
    frame_index = frame_index.wrapping_add(skip.wrapping_mul(samples));
    c.first_chunk_frame_index = frame_index;
    let mut cur_sample = samples.wrapping_sub(c.first_frame.wrapping_sub(frame_index));
    let mut pos = 0usize;
    loop {
        let chunk_zero = cur_chunk.wrapping_sub(1);
        while cur_sample > 0 {
            if pos >= c.frames.len() {
                return Ok(());
            }
            c.frames[pos].key_frame = chunk_zero;
            pos += 1;
            cur_sample -= 1;
        }
        cur_chunk = cur_chunk.wrapping_add(1);
        if cur_chunk < next_chunk {
            cur_sample = samples;
            continue;
        }
        cur += 1;
        if cur >= entries {
            break;
        }
        samples = get(cur).1;
        if samples == 0 {
            return Err(bad_data!("stsc samples per chunk is zero"));
        }
        cur_chunk = next_chunk;
        if cur + 1 < entries {
            next_chunk = get(cur + 1).0;
            if next_chunk <= cur_chunk {
                return Err(bad_data!(
                    "stsc chunk index {} is smaller than the previous index {} (2)",
                    next_chunk,
                    cur_chunk
                ));
            }
        } else {
            next_chunk = u32::MAX;
        }
        cur_sample = samples;
    }
    Err(bad_data!(
        "stsc failed to get the chunk indexes for all frames"
    ))
}

// port of mp4_parser_parse_stts_atom_frame_duration_only (vod/mp4/mp4_parser.c:622)
fn parse_stts_duration_only(moov: &[u8], a: &AtomInfo, c: &mut FramesCtx) -> Result<(), Error> {
    let p = a.payload(moov);
    for i in 0..validate_stts(p)?.min(20) {
        let (_, dur) = stts_entry(p, i);
        if dur != 0 && (c.info.min_frame_duration == 0 || dur < c.info.min_frame_duration) {
            c.info.min_frame_duration = dur;
        }
    }
    if c.info.min_frame_duration == 0 {
        return Err(bad_data!("stts min frame duration is zero"));
    }
    Ok(())
}

/// An edit list that starts a track's media later than this is honoured by
/// trimming the track. The reference ignores a positive media_time; shorter
/// ones are kept as the reference has them (they are encoder delay).
pub(super) const TRIM_THRESHOLD_MS: u64 = 100;

/// The pre-roll in milliseconds an edit list asks to skip at the start of a
/// track, or 0. Only a plain positive media_time counts, not one that follows
/// an empty edit.
pub(super) fn edit_list_trim_ms(info: &media::MediaInfo) -> u32 {
    if info.empty_duration != 0 || info.start_time <= 0 || info.timescale == 0 {
        return 0;
    }
    let ms = info.start_time as u64 * 1000 / info.timescale as u64;
    if ms > TRIM_THRESHOLD_MS {
        ms as u32
    } else {
        0
    }
}

// port of mp4_parser_parse_stts_atom (vod/mp4/mp4_parser.c:670)
fn parse_stts(moov: &[u8], a: &AtomInfo, c: &mut FramesCtx) -> Result<(), Error> {
    let p = a.payload(moov);
    let timescale = c.info.timescale;
    let entries = validate_stts(p)?;
    let empty = media::rescale_time_neg(c.info.empty_duration, c.mvhd_timescale, timescale);
    let mut accum = if empty > c.info.start_time {
        empty.wrapping_sub(c.info.start_time) as u64
    } else {
        0
    };
    if entries == 0 {
        if c.stss_entries != 0 {
            c.rng.start = 0;
            c.rng.end = 0;
        }
        return Ok(());
    }
    let mut cur = 0u32;
    let (mut count, mut dur) = stts_entry(p, cur);
    let mut next_accum = accum.wrapping_add(dur as u64 * count as u64);
    let mut frame_index = 0u32;
    let mut clip_from_accum = 0u64;
    let mut clip_from = 0u64;
    if c.clip_from_ms > 0 {
        clip_from = c.clip_from_ms as u64 * timescale as u64 / 1000;
        loop {
            if clip_from.wrapping_add(dur as u64) <= next_accum {
                break;
            }
            frame_index = frame_index.wrapping_add(count);
            accum = next_accum;
            cur += 1;
            if cur >= entries {
                if c.stss_entries != 0 {
                    c.rng.start = 0;
                    c.rng.end = 0;
                }
                return Ok(());
            }
            (count, dur) = stts_entry(p, cur);
            next_accum = accum.wrapping_add(dur as u64 * count as u64);
        }
        if clip_from > accum {
            let skip = div_ceil(clip_from - accum, dur as u64) as u32;
            count = count.wrapping_sub(skip);
            frame_index = frame_index.wrapping_add(skip);
            accum = accum.wrapping_add(skip as u64 * dur as u64);
        }
        if c.trim_stss_entries != 0 {
            // Start at the key frame before the cut and keep the cut itself at
            // the media_time: the frames in between are pre-roll.
            let key = prev_stss_key(frame_index, &c.trim_stss_pos, c.trim_stss_entries);
            cur = 0;
            (count, dur) = stts_entry(p, cur);
            frame_index = 0;
            accum = if empty > c.info.start_time {
                empty.wrapping_sub(c.info.start_time) as u64
            } else {
                0
            };
            next_accum = accum.wrapping_add(dur as u64 * count as u64);
            while key >= frame_index.wrapping_add(count) {
                frame_index = frame_index.wrapping_add(count);
                accum = next_accum;
                cur += 1;
                if cur >= entries {
                    return Err(bad_data!("stts atom ended before the trim key frame"));
                }
                (count, dur) = stts_entry(p, cur);
                next_accum = accum.wrapping_add(dur as u64 * count as u64);
            }
            let skip = key.wrapping_sub(frame_index);
            count = count.wrapping_sub(skip);
            frame_index = key;
            accum = accum.wrapping_add(skip as u64 * dur as u64);
            // Segment ranges count from the key frame; the cut stays at media_time.
            c.clip_from = accum.wrapping_mul(c.rng.timescale as u64) / timescale as u64;
            c.trim_shift = clip_from.saturating_sub(accum);
            c.trim_shift_timescale = timescale;
        } else if c.stss_entries != 0 {
            let idx = find_stss_entry(frame_index, &c.stss_pos, c.stss_entries);
            if idx >= c.stss_entries {
                c.rng.start = 0;
                c.rng.end = 0;
                return Ok(());
            }
            let key = be32(&c.stss_pos[idx as usize * 4..]).wrapping_sub(1);
            while key >= frame_index.wrapping_add(count) {
                frame_index = frame_index.wrapping_add(count);
                accum = next_accum;
                cur += 1;
                if cur >= entries {
                    return Err(bad_data!("stts atom ended before the first key frame"));
                }
                (count, dur) = stts_entry(p, cur);
                next_accum = accum.wrapping_add(dur as u64 * count as u64);
            }
            let skip = key.wrapping_sub(frame_index);
            count = count.wrapping_sub(skip);
            frame_index = key;
            accum = accum.wrapping_add(skip as u64 * dur as u64);
            c.clip_from_ms = (accum.wrapping_mul(1000) / timescale as u64) as u32;
            clip_from = c.clip_from_ms as u64 * timescale as u64 / 1000;
        }
        clip_from_accum = accum;
        c.clip_from_frame_offset = clip_from_accum.wrapping_sub(clip_from) as i32;
    }
    let start = c
        .rng
        .start
        .wrapping_add(c.clip_from)
        .wrapping_mul(timescale as u64)
        / c.rng.timescale as u64;
    loop {
        if start.wrapping_add(dur as u64) <= next_accum {
            break;
        }
        frame_index = frame_index.wrapping_add(count);
        accum = next_accum;
        cur += 1;
        if cur >= entries {
            if c.stss_entries != 0 {
                if c.info.duration > clip_from_accum {
                    c.first_time_offset = c.info.duration - clip_from_accum;
                }
                c.rng.start = 0;
                c.rng.end = 0;
            }
            return Ok(());
        }
        (count, dur) = stts_entry(p, cur);
        next_accum = accum.wrapping_add(dur as u64 * count as u64);
    }
    if start > accum {
        let skip = div_ceil(start - accum, dur as u64) as u32;
        count = count.wrapping_sub(skip);
        frame_index = frame_index.wrapping_add(skip);
        accum = accum.wrapping_add(skip as u64 * dur as u64);
    }
    if c.stss_entries != 0 {
        c.stss_start_index = find_stss_entry(frame_index, &c.stss_pos, c.stss_entries);
        if c.stss_start_index >= c.stss_entries {
            if c.info.duration > clip_from_accum {
                c.first_time_offset = c.info.duration - clip_from_accum;
            }
            c.rng.start = 0;
            c.rng.end = 0;
            return Ok(());
        }
        let key = be32(&c.stss_pos[c.stss_start_index as usize * 4..]).wrapping_sub(1);
        while key >= frame_index.wrapping_add(count) {
            frame_index = frame_index.wrapping_add(count);
            accum = next_accum;
            cur += 1;
            if cur >= entries {
                return Err(bad_data!("stts atom ended before the first key frame"));
            }
            (count, dur) = stts_entry(p, cur);
            next_accum = accum.wrapping_add(dur as u64 * count as u64);
        }
        let skip = key.wrapping_sub(frame_index);
        count = count.wrapping_sub(skip);
        frame_index = key;
        accum = accum.wrapping_add(skip as u64 * dur as u64);
    }
    let first_frame = frame_index;
    c.first_time_offset = accum;
    let mut initial_alloc = 128u32;
    let mut end = u64::MAX;
    if c.rng.end != u64::MAX {
        end = c
            .rng
            .end
            .wrapping_add(c.clip_from)
            .wrapping_mul(timescale as u64)
            / c.rng.timescale as u64;
        if entries == 1 {
            if dur == 0 {
                return Err(bad_data!("stts sample duration is zero (1)"));
            }
            initial_alloc = ((end.wrapping_sub(start) / dur as u64) as u32)
                .wrapping_add(1)
                .min(count);
        }
    } else if entries == 1 {
        initial_alloc = count;
    }
    if initial_alloc > c.max_frame_count {
        return Err(bad_data!(
            "stts initial alloc size {} exceeds the max frame count {}",
            initial_alloc,
            c.max_frame_count
        ));
    }
    let mut frames = Vec::with_capacity(initial_alloc as usize);
    let push = |frames: &mut Vec<media::Frame>, n: u32, duration: u32| -> Result<(), Error> {
        if n > c.max_frame_count.wrapping_sub(frames.len() as u32) {
            return Err(bad_data!(
                "stts frame count exceeds the limit {}",
                c.max_frame_count
            ));
        }
        frames.extend((0..n).map(|_| media::Frame {
            duration,
            ..Default::default()
        }));
        Ok(())
    };
    if accum < end {
        loop {
            let n = if dur != 0
                && end != u64::MAX
                && end < accum.wrapping_add(u32::MAX as u64 * dur as u64)
            {
                (div_ceil(end.wrapping_sub(accum), dur as u64) as u32).min(count)
            } else {
                count
            };
            push(&mut frames, n, dur)?;
            count = count.wrapping_sub(n);
            frame_index = frame_index.wrapping_add(n);
            accum = accum.wrapping_add(n as u64 * dur as u64);
            if accum >= end {
                break;
            }
            cur += 1;
            if cur >= entries {
                break;
            }
            (count, dur) = stts_entry(p, cur);
        }
    }
    let clip_to = if c.clip_to_ms != media::UNBOUNDED_CLIP_TO {
        c.clip_to_ms as u64 * timescale as u64 / c.rng.timescale as u64
    } else {
        u64::MAX
    };
    if c.stss_entries != 0 {
        if frames.is_empty() {
            c.first_time_offset = c.first_time_offset.wrapping_sub(clip_from_accum);
            c.rng.start = 0;
            c.rng.end = 0;
            return Ok(());
        }
        let key_idx = find_stss_entry(frame_index, &c.stss_pos, c.stss_entries);
        let key = if key_idx < c.stss_entries {
            be32(&c.stss_pos[key_idx as usize * 4..]).wrapping_sub(1)
        } else {
            u32::MAX
        };
        while frame_index < key {
            let mut n = count.min(key - frame_index);
            if dur != 0
                && clip_to != u64::MAX
                && clip_to < accum.wrapping_add(u32::MAX as u64 * dur as u64)
            {
                n = n.min(div_ceil(clip_to.wrapping_sub(accum), dur as u64) as u32);
            }
            push(&mut frames, n, dur)?;
            frame_index = frame_index.wrapping_add(n);
            accum = accum.wrapping_add(n as u64 * dur as u64);
            if frame_index >= key || accum >= clip_to {
                break;
            }
            cur += 1;
            if cur >= entries {
                break;
            }
            (count, dur) = stts_entry(p, cur);
        }
        c.rng.timescale = timescale;
        c.rng.start = c.first_time_offset.wrapping_sub(clip_from_accum);
        c.rng.end = if key != u32::MAX {
            accum.wrapping_sub(clip_from_accum)
        } else {
            u64::MAX
        };
        if clip_to.wrapping_sub(clip_from) < c.rng.end {
            c.rng.end = clip_to.wrapping_sub(clip_from);
        }
        c.clip_from = clip_from_accum;
    }
    c.first_frame = first_frame;
    c.last_frame = first_frame.wrapping_add(frames.len() as u32);
    if c.last_frame < c.first_frame {
        return Err(bad_data!(
            "stts last frame {} smaller than first frame {}",
            c.last_frame,
            c.first_frame
        ));
    }
    c.total_duration = accum.wrapping_sub(c.first_time_offset);
    c.first_time_offset = c.first_time_offset.wrapping_sub(clip_from_accum);
    if c.trimmed {
        // Time zero is the video's key frame. A track's own cut sits at its
        // pre-roll's end: its first frame is offset from the cut, and every
        // track moves later by the video's pre-roll.
        let shift = if c.trim_shift_timescale == 0 {
            0
        } else {
            c.trim_shift.wrapping_mul(timescale as u64) / c.trim_shift_timescale as u64
        };
        c.first_time_offset = c
            .first_time_offset
            .wrapping_add(c.clip_from_frame_offset as i64 as u64)
            .wrapping_add(shift);
        c.clip_from_frame_offset = 0;
    }
    c.frames = frames;
    c.clip_to = if clip_to != u64::MAX
        && (cur >= entries || accum.wrapping_sub(clip_from_accum) > clip_to.wrapping_sub(clip_from))
    {
        c.clip_to_ms.wrapping_sub(c.clip_from_ms)
    } else {
        media::UNBOUNDED_CLIP_TO
    };
    Ok(())
}

impl media::Demuxer for Demuxer {
    fn id(&self) -> media::FormatId {
        media::FormatId::MP4
    }
    fn name(&self) -> &'static str {
        DEMUXER_NAME
    }
    fn init_metadata_reader(
        &self,
        buf: &[u8],
        max: u64,
    ) -> Result<Box<dyn media::MetadataReader>, Error> {
        self.init_metadata_reader_impl(buf, max)
    }
    fn parse_metadata(
        &self,
        p: &media::ParseParams,
        parts: &[Vec<u8>],
    ) -> Result<Box<dyn media::BaseMetadata>, Error> {
        self.parse_metadata_impl(p, parts)
    }
    fn read_frames(
        &self,
        p: &media::ParseParams,
        base: &dyn media::BaseMetadata,
        seg: &dyn media::SegmenterConf,
        _cache: &mut dyn media::ReadCacheState,
        _frame_data: Option<&[u8]>,
    ) -> (media::TrackArray, media::ReadRequest, Result<(), Error>) {
        let mut result = media::TrackArray::default();
        let status = read_frames_impl(p, base, seg, &mut result);
        (result, media::ReadRequest::default(), status)
    }
}

// port of mp4_parser_read_frames (vod/mp4/mp4_parser.c:3201)
fn read_frames_impl(
    p: &media::ParseParams,
    base: &dyn media::BaseMetadata,
    seg: &dyn media::SegmenterConf,
    result: &mut media::TrackArray,
) -> Result<(), Error> {
    let bm = base
        .as_any()
        .downcast_ref::<super::tracks::Mp4BaseMetadata>()
        .ok_or_else(|| bad_data!("mp4 ReadFrames got non-mp4 metadata"))?;
    let mut parse_type = p.parse_type;
    if parse_type & media::PARSE_FLAG_FRAMES_SIZE != 0 {
        parse_type &= !media::PARSE_FLAG_TOTAL_SIZE_ESTIMATE;
    }
    let mut tracks = bm.tracks.lock().unwrap();
    if seg.align_to_key_frames() {
        align_tracks(&mut tracks);
    }
    let rng = p.range.unwrap_or(media::Range {
        timescale: 1000,
        end: u64::MAX,
        ..Default::default()
    });
    let mut fc = FramesCtx {
        max_frame_count: if p.max_frame_count == 0 {
            1_000_000
        } else {
            p.max_frame_count
        },
        max_frames_size: if p.max_frames_size == 0 {
            1 << 60
        } else {
            p.max_frames_size
        },
        clip_from_ms: p.clip_from,
        clip_to_ms: p.clip_to,
        mvhd_timescale: bm.mvhd_timescale,
        clip_from: p.clip_from as u64 * rng.timescale as u64 / 1000,
        rng,
        ..Default::default()
    };
    for (ti, tm) in tracks.iter_mut().enumerate() {
        fc.info = tm.info.clone();
        let trim = if p.clip_from == 0 {
            edit_list_trim_ms(&fc.info)
        } else {
            0
        };
        fc.trim_seen |= trim != 0;
        if p.clip_from == 0 && fc.trim_seen {
            // Each track is trimmed by its own media_time, not moved to a common cut.
            fc.clip_from_ms = trim;
            fc.clip_from = fc.clip_from_ms as u64 * rng.timescale as u64 / 1000;
            fc.rng = rng;
            fc.trimmed = trim != 0;
        }
        fc.stss_pos.clear();
        fc.stss_entries = 0;
        fc.stss_start_index = 0;
        fc.dts_shift = 0;
        fc.first_frame = 0;
        fc.last_frame = 0;
        fc.clip_to = media::UNBOUNDED_CLIP_TO;
        fc.first_time_offset = 0;
        fc.clip_from_frame_offset = 0;
        fc.trim_stss_pos.clear();
        fc.trim_stss_entries = 0;
        if p.clip_from == 0
            && fc.clip_from_ms != 0
            && tm.info.media_type == media::MediaType::Video
            && tm.trak.stss.present()
        {
            let data = tm.trak.stss.payload(&bm.moov);
            if let Ok(entries) = validate_stss(data) {
                fc.trim_stss_entries = entries;
                fc.trim_stss_pos = data[8..].to_vec();
            }
        }
        fc.frames.clear();
        fc.total_size = 0;
        fc.total_duration = 0;
        fc.key_frame_count = 0;
        fc.first_chunk_frame_index = 0;
        fc.first_frame_chunk_offset = 0;
        fc.chunk_equals_sample = false;
        let status = (|| -> Result<(), Error> {
            if ti == 0
                && tm.info.media_type == media::MediaType::Video
                && tm.trak.stss.present()
                && seg.align_to_key_frames()
            {
                let data = tm.trak.stss.payload(&bm.moov);
                fc.stss_entries = validate_stss(data)?;
                fc.stss_pos = data[8..].to_vec();
            }
            if parse_type & media::PARSE_FLAG_FRAMES_DURATION != 0 {
                parse_stts(&bm.moov, &tm.trak.stts, &mut fc)?;
            }
            if parse_type & media::PARSE_FLAG_DURATION_LIMITS != 0 {
                parse_stts_duration_only(&bm.moov, &tm.trak.stts, &mut fc)?;
            }
            if parse_type & media::PARSE_FLAG_FRAMES_PTS_DELAY != 0 {
                parse_ctts(&bm.moov, &tm.trak.ctts, &mut fc)?;
            }
            if parse_type & media::PARSE_FLAG_INITIAL_PTS_DELAY != 0 {
                parse_ctts_initial(&bm.moov, &tm.trak.ctts, &mut fc)?;
            }
            if parse_type & media::PARSE_FLAG_FRAMES_OFFSET != 0 {
                parse_stsc(&bm.moov, &tm.trak.stsc, &mut fc)?;
            }
            if parse_type & media::PARSE_FLAG_FRAMES_SIZE != 0 {
                parse_stsz(tm.trak.stsz.name_str(), &bm.moov, &tm.trak.stsz, &mut fc)?;
            }
            if parse_type & media::PARSE_FLAG_TOTAL_SIZE_ESTIMATE != 0 {
                stsz_total_estimate(tm.trak.stsz.name_str(), &bm.moov, &tm.trak.stsz, &mut fc)?;
            }
            if parse_type & media::PARSE_FLAG_FRAMES_OFFSET != 0 {
                parse_stco(tm.trak.stco.name_str(), &bm.moov, &tm.trak.stco, &mut fc)?;
            }
            if parse_type & media::PARSE_FLAG_FRAMES_IS_KEY != 0 {
                parse_stss(&bm.moov, &tm.trak.stss, &mut fc)?;
            }
            if parse_type & media::PARSE_FLAG_FRAMES_OFFSET != 0 {
                parse_saiz_senc(&bm.moov, &tm.trak.saiz, &tm.trak.senc)?;
            }
            Ok(())
        })();
        tm.info = fc.info.clone();
        status?;
        if tm.info.media_type != media::MediaType::Subtitle
            && tm.info.full_duration > 0
            && tm.info.bitrate == 0
        {
            tm.info.bitrate = (fc
                .total_size
                .wrapping_mul(tm.info.timescale as u64)
                .wrapping_mul(8)
                / tm.info.full_duration) as u32;
        }
        for f in &mut fc.frames {
            f.pts_delay = f.pts_delay.wrapping_add(fc.dts_shift);
        }
        let mut out = media::Track {
            media_info: tm.info.clone(),
            index: tm.track_index,
            container_index: tm.container_index,
            frames: fc.frames.clone(),
            frame_count: fc.frames.len() as u32,
            key_frame_count: fc.key_frame_count,
            total_frames_size: fc.total_size,
            total_frames_duration: fc.total_duration,
            first_frame_index: fc.first_frame,
            first_frame_time_offset: fc.first_time_offset,
            clip_from_frame_offset: fc.clip_from_frame_offset,
            clip_to: fc.clip_to,
            raw_stsd: raw_stsd(tm, &bm.moov, parse_type),
            ..Default::default()
        };
        if tm.info.media_type == media::MediaType::Subtitle {
            if tm.info.codec_id == media::CodecId::MovText {
                (out.subtitle_blocks, out.subtitle_truncated) = subtitle_blocks_from_frames(
                    &fc.frames,
                    fc.first_time_offset,
                    tm.info.timescale,
                );
            }
            out.frames.clear();
            out.frame_count = 0;
            out.key_frame_count = 0;
            out.total_frames_size = 0;
            out.total_frames_duration = 0;
        }
        result.track_count[tm.info.media_type.0 as usize] += 1;
        result.tracks.push(out);
    }
    result.total_track_count = result.tracks.len() as u32;
    Ok(())
}

#[derive(Clone, Debug, Default)]
pub struct ParseOptions {
    pub max_moov_size: u64,
    pub parse_type: u32,
    pub codecs_mask: u64,
    pub max_frame_count: u32,
    pub max_frames_size: u64,
    pub align_to_key_frames: bool,
    pub initial_buf_size: usize,
    pub follow_buf_size: usize,
}
pub const DEFAULT_PARSE_TYPE: u32 = media::PARSE_FLAG_FRAMES_ALL
    | media::PARSE_FLAG_INITIAL_PTS_DELAY
    | media::PARSE_FLAG_EDIT_LIST
    | media::PARSE_FLAG_EXTRA_DATA
    | media::PARSE_FLAG_SAVE_RAW_ATOMS;
struct ParseSegConf {
    align: bool,
}
impl media::SegmenterConf for ParseSegConf {
    fn align_to_key_frames(&self) -> bool {
        self.align
    }
    fn parse_type(&self) -> u32 {
        0
    }
}
struct NullCache;
impl media::ReadCacheState for NullCache {
    fn reset(&mut self) {}
}

pub fn parse_file(data: &[u8], mut opts: ParseOptions) -> Result<media::TrackArray, Error> {
    use media::Demuxer as _;
    if super::reader::scan_saw_moof(data) {
        return Err(ERR_FRAGMENTED.clone());
    }
    if opts.max_moov_size == 0 {
        opts.max_moov_size = super::reader::MAX_MOOV_SIZE_DEFAULT;
    }
    if opts.parse_type == 0 {
        opts.parse_type = DEFAULT_PARSE_TYPE;
    }
    if opts.codecs_mask == 0 {
        opts.codecs_mask = u64::MAX;
    }
    if opts.max_frame_count == 0 {
        opts.max_frame_count = 1_000_000;
    }
    if opts.max_frames_size == 0 {
        opts.max_frames_size = 1 << 60;
    }
    if opts.initial_buf_size == 0 {
        opts.initial_buf_size = 64 << 10;
    }
    if opts.follow_buf_size == 0 {
        opts.follow_buf_size = 256 << 10;
    }
    let d = Demuxer;
    let mut buf = &data[..data.len().min(opts.initial_buf_size)];
    let mut reader = d.init_metadata_reader(buf, opts.max_moov_size)?;
    let mut offset = 0u64;
    let mut parts = None;
    let mut last_err = None;
    for _ in 0..8 {
        let (out, req, result) = reader.read_metadata(offset, buf);
        match result {
            Ok(()) => {
                parts = Some(out);
                break;
            }
            Err(e) if e.is(&media::ERR_AGAIN) => {
                last_err = Some(e);
            }
            Err(e) => return Err(e),
        }
        offset = req.offset;
        let size = (req.size as usize).max(opts.follow_buf_size);
        if offset >= data.len() as u64 {
            buf = &[];
        } else {
            let start = offset as usize;
            buf = &data[start..start.saturating_add(size).min(data.len())];
        }
    }
    let parts = match parts {
        Some(p) => p,
        None => return Err(last_err.expect("metadata read attempted")),
    };
    let params = media::ParseParams {
        clip_to: media::UNBOUNDED_CLIP_TO,
        max_frame_count: opts.max_frame_count,
        max_frames_size: opts.max_frames_size,
        parse_type: opts.parse_type,
        codecs_mask: opts.codecs_mask,
        ..Default::default()
    };
    let base = d.parse_metadata(&params, &parts)?;
    let (tracks, _, status) = d.read_frames(
        &params,
        base.as_ref(),
        &ParseSegConf {
            align: opts.align_to_key_frames,
        },
        &mut NullCache,
        None,
    );
    status?;
    Ok(tracks)
}

#[cfg(test)]
mod frame_tests {
    use super::*;
    fn atom(payload: &[u8], name: &[u8; 4]) -> (Vec<u8>, AtomInfo) {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&((payload.len() + 8) as u32).to_be_bytes());
        bytes.extend_from_slice(name);
        bytes.extend_from_slice(payload);
        let mut atom = AtomInfo::default();
        walk_atoms(&bytes, 0, true, |a| {
            atom = *a;
            Ok(())
        })
        .unwrap();
        (bytes, atom)
    }
    #[test]
    fn read_frames_retains_completed_tracks_when_a_later_track_fails() {
        let (moov, stsz) = atom(&[0; 12], b"stsz");
        let first = super::super::tracks::TrackMeta {
            info: media::MediaInfo::default(),
            trak: TrakAtoms {
                stsz,
                ..Default::default()
            },
            sinf: AtomInfo::default(),
            track_index: 0,
            container_index: 0,
        };
        let second = super::super::tracks::TrackMeta {
            info: media::MediaInfo::default(),
            trak: TrakAtoms::default(),
            sinf: AtomInfo::default(),
            track_index: 1,
            container_index: 1,
        };
        let base = super::super::tracks::Mp4BaseMetadata {
            tracks: std::sync::Mutex::new(vec![first, second]),
            mvhd_timescale: 1000,
            ftyp: vec![],
            moov,
            duration: 0,
            timescale: 0,
        };
        let mut result = media::TrackArray::default();
        let err = read_frames_impl(
            &media::ParseParams {
                parse_type: media::PARSE_FLAG_FRAMES_SIZE,
                ..Default::default()
            },
            &base,
            &ParseSegConf { align: false },
            &mut result,
        )
        .unwrap_err();
        assert!(err.is(&ERR_BAD_DATA));
        assert_eq!(result.tracks.len(), 1);
        assert_eq!(result.track_count[media::MediaType::Video.0 as usize], 1);
        assert_eq!(result.total_track_count, 0);
    }
    fn stts_atom(count: u32, dur: u32) -> (Vec<u8>, AtomInfo) {
        let mut p = [0u8; 16];
        p[4..8].copy_from_slice(&1u32.to_be_bytes());
        p[8..12].copy_from_slice(&count.to_be_bytes());
        p[12..16].copy_from_slice(&dur.to_be_bytes());
        atom(&p, b"stts")
    }
    fn trim_info(timescale: u32, start_time: i64) -> media::MediaInfo {
        media::MediaInfo {
            timescale,
            start_time,
            ..Default::default()
        }
    }
    // One stts entry, 1-based key frames given as frame indexes.
    fn trimmed_ctx(info: media::MediaInfo, keys: &[u32], shift: u64, shift_ts: u32) -> FramesCtx {
        let trim = edit_list_trim_ms(&info);
        FramesCtx {
            max_frame_count: 1000000,
            max_frames_size: 1 << 60,
            clip_to_ms: media::UNBOUNDED_CLIP_TO,
            rng: media::Range {
                timescale: 1000,
                end: u64::MAX,
                ..Default::default()
            },
            clip_from_ms: trim,
            clip_from: trim as u64,
            trimmed: trim != 0,
            trim_shift: shift,
            trim_shift_timescale: shift_ts,
            trim_stss_pos: keys.iter().flat_map(|k| (k + 1).to_be_bytes()).collect(),
            trim_stss_entries: if trim != 0 { keys.len() as u32 } else { 0 },
            info,
            ..Default::default()
        }
    }
    #[test]
    fn edit_list_trim_threshold_is_100_ms() {
        // 99 ms and 100 ms at 12800 Hz are left as the reference has them.
        assert_eq!(edit_list_trim_ms(&trim_info(12800, 1267)), 0);
        assert_eq!(edit_list_trim_ms(&trim_info(12800, 1280)), 0);
        assert_eq!(edit_list_trim_ms(&trim_info(12800, 1293)), 101);
        assert_eq!(edit_list_trim_ms(&trim_info(12800, 7424)), 580);
        assert_eq!(edit_list_trim_ms(&trim_info(48000, 25008)), 521);
        // Not a plain positive media_time.
        assert_eq!(edit_list_trim_ms(&trim_info(12800, 0)), 0);
        let mut after_empty = trim_info(12800, 7424);
        after_empty.empty_duration = 1000;
        assert_eq!(edit_list_trim_ms(&after_empty), 0);
    }
    #[test]
    fn short_media_time_keeps_every_frame_at_its_time() {
        let (bytes, a) = stts_atom(100, 512);
        let mut c = trimmed_ctx(trim_info(12800, 1267), &[0, 25, 50, 75], 0, 0);
        parse_stts(&bytes, &a, &mut c).unwrap();
        assert_eq!((c.first_frame, c.frames.len()), (0, 100));
        assert_eq!((c.first_time_offset, c.clip_from_frame_offset), (0, 0));
    }
    #[test]
    fn media_time_over_100_ms_starts_video_at_the_key_frame_before_it() {
        // 101 ms: the first key frame is the cut itself's key frame.
        let (bytes, a) = stts_atom(100, 512);
        let mut c = trimmed_ctx(trim_info(12800, 1293), &[0, 25, 50, 75], 0, 0);
        parse_stts(&bytes, &a, &mut c).unwrap();
        assert_eq!((c.first_frame, c.frames.len()), (0, 100));
        assert_eq!(c.trim_shift, 1292);
        assert_eq!((c.first_time_offset, c.clip_from_frame_offset), (0, 0));
        // 1.3 s: the key frame at 1.0 s, 300 ms of pre-roll kept in front of the cut.
        let mut c = trimmed_ctx(trim_info(12800, 16640), &[0, 25, 50, 75], 0, 0);
        parse_stts(&bytes, &a, &mut c).unwrap();
        assert_eq!((c.first_frame, c.frames.len()), (25, 75));
        assert_eq!(c.trim_shift, 3840);
        assert_eq!((c.first_time_offset, c.clip_from_frame_offset), (0, 0));
    }
    #[test]
    fn each_track_is_trimmed_by_its_own_media_time() {
        // editlist.mp4: video 0.58 s at 12800 Hz, audio 0.521 s at 48000 Hz.
        let (bytes, a) = stts_atom(100, 512);
        let mut video = trimmed_ctx(trim_info(12800, 7424), &[0, 25, 50, 75], 0, 0);
        parse_stts(&bytes, &a, &mut video).unwrap();
        assert_eq!((video.first_frame, video.trim_shift), (0, 7424));
        assert_eq!(video.first_time_offset, 0);
        let (bytes, a) = stts_atom(400, 1024);
        let mut audio = trimmed_ctx(trim_info(48000, 25008), &[], 7424, 12800);
        parse_stts(&bytes, &a, &mut audio).unwrap();
        // Audio keeps its own cut: 25 frames (0.5333 s) are dropped, not the
        // video's 0.58 s. The first audio frame sits 592 ticks after its cut,
        // plus the video's pre-roll (580 ms) in the shared timeline.
        assert_eq!(audio.first_frame, 25);
        assert_eq!(audio.first_time_offset, 592 + 580 * 48);
    }
    // TestZeroDurationStts from internal/mp4/edge_test.go.
    #[test]
    fn zero_duration_stts() {
        let mut p = [0u8; 16];
        p[4..8].copy_from_slice(&1u32.to_be_bytes());
        p[8..12].copy_from_slice(&5u32.to_be_bytes());
        let (bytes, a) = atom(&p, b"stts");
        let mut c = FramesCtx {
            info: media::MediaInfo {
                timescale: 15360,
                ..Default::default()
            },
            max_frame_count: 1000000,
            max_frames_size: 1 << 60,
            clip_to_ms: media::UNBOUNDED_CLIP_TO,
            rng: media::Range {
                start: 1000,
                end: 2000,
                timescale: 1000,
                ..Default::default()
            },
            ..Default::default()
        };
        parse_stts(&bytes, &a, &mut c).unwrap();
        assert!(c.frames.is_empty());
    }
    // TestStz2Field4Rejected from internal/mp4/edge_test.go.
    #[test]
    fn stz2_field4_rejected() {
        let mut p = [0u8; 12];
        p[11] = 4;
        p[8..12].copy_from_slice(&10u32.to_be_bytes());
        let (bytes, a) = atom(&p, b"stz2");
        let mut c = FramesCtx {
            max_frame_count: 1000000,
            max_frames_size: 1 << 60,
            ..Default::default()
        };
        assert!(parse_stsz("stz2", &bytes, &a, &mut c)
            .unwrap_err()
            .is(&ERR_BAD_DATA));
    }
}

#[cfg(test)]
mod qt_tests {
    use super::*;
    fn bx(name: &[u8; 4], p: &[u8]) -> Vec<u8> {
        let mut b = ((p.len() + 8) as u32).to_be_bytes().to_vec();
        b.extend(name);
        b.extend(p);
        b
    }
    fn audio_stsd(version: u16, wave: bool, child: &[u8; 4]) -> Vec<u8> {
        let mut body = version.to_be_bytes().to_vec();
        body.extend([0; 6]);
        body.extend([0, 6, 0, 16, 0, 0, 0, 0, 0xbb, 0x80, 0, 0]);
        if version != 0 {
            body.extend([0; 16]);
        }
        let mut codec = bx(child, &[0; 4]);
        if wave {
            let mut frma = bx(b"frma", b"mp4a");
            frma.extend(codec);
            codec = bx(b"wave", &frma);
        }
        let mut p = vec![0; 6];
        p.extend([0, 1]);
        p.extend(body);
        p.extend(codec);
        let entry = bx(b"mp4a", &p);
        let mut p = vec![0, 0, 0, 0, 0, 0, 0, 1];
        p.extend(entry);
        bx(b"stsd", &p)
    }
    fn video_stsd() -> Vec<u8> {
        let mut p = vec![0; 6];
        p.extend([0, 1]);
        p.extend([0; 70]);
        p.extend(bx(b"avcC", &[1, 2, 3]));
        let entry = bx(b"avc1", &p);
        let mut p = vec![0, 0, 0, 0, 0, 0, 0, 1];
        p.extend(entry);
        bx(b"stsd", &p)
    }
    fn raw_for(mt: media::MediaType, stsd: &[u8], flags: u32) -> Vec<u8> {
        let mut a = AtomInfo::default();
        walk_atoms(stsd, 0, true, |v| {
            a = *v;
            Ok(())
        })
        .unwrap();
        let tm = super::super::tracks::TrackMeta {
            info: media::MediaInfo {
                media_type: mt,
                ..Default::default()
            },
            trak: TrakAtoms {
                stsd: a,
                ..Default::default()
            },
            sinf: AtomInfo::default(),
            track_index: 0,
            container_index: 0,
        };
        raw_stsd(&tm, stsd, flags)
    }
    // TestRawStsdQuickTimeAudioNotReused from internal/mp4/qt_stsd_test.go.
    #[test]
    fn raw_stsd_quicktime_audio_not_reused() {
        let cases = [
            (media::MediaType::Audio, audio_stsd(0, false, b"esds"), true),
            (media::MediaType::Audio, audio_stsd(0, false, b"dac3"), true),
            (
                media::MediaType::Audio,
                audio_stsd(1, false, b"esds"),
                false,
            ),
            (
                media::MediaType::Audio,
                audio_stsd(2, false, b"esds"),
                false,
            ),
            (media::MediaType::Audio, audio_stsd(0, true, b"esds"), false),
            (media::MediaType::Audio, audio_stsd(1, true, b"esds"), false),
            (media::MediaType::Video, video_stsd(), true),
            (
                media::MediaType::Audio,
                b"\0\0\0\x10stsd\0\0\0\0\0\0\0\x01".to_vec(),
                false,
            ),
        ];
        for (mt, stsd, want) in cases {
            let got = raw_for(mt, &stsd, media::PARSE_FLAG_SAVE_RAW_ATOMS);
            if want {
                assert_eq!(got, stsd);
            } else {
                assert!(got.is_empty());
            }
        }
        assert!(raw_for(media::MediaType::Audio, &audio_stsd(0, false, b"esds"), 0).is_empty());
    }
}
