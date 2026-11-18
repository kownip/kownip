use super::PACKET_SIZE;
use crate::{
    codec,
    error::Result,
    media::{self, CodecId, Frame, MediaType},
};

sentinel!(pub ERR_SIMULATION_UNSUPPORTED, "mpegts: iframe simulation not supported for this file");
#[derive(Clone, Debug, Default)]
pub struct SimTrack {
    pub media_type: MediaType,
    pub codec_id: CodecId,
    pub extra_data: Vec<u8>,
    pub frames: Vec<Frame>,
    pub base: u64,
    pub clip_from: i64,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct SimSegment {
    pub index: u32,
    pub repeat: u32,
    pub duration: u64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IframePoint {
    pub segment_index: u32,
    pub duration_ms: u32,
    pub offset: u64,
    pub size: u64,
}
#[derive(Default)]
struct Ts {
    cc: u32,
    temp: u32,
    cur: i64,
    cur_end: i64,
    last: i64,
    last_end: i64,
}
#[derive(Default)]
struct Buffer {
    state: u8,
    cur_dts: u64,
    last_dts: u64,
    used: u32,
    last_flush: u32,
}
struct Stream<'a> {
    track: &'a SimTrack,
    ts: Ts,
    pes_hdr: u32,
    aud: u32,
    extra: u32,
    buf: Buffer,
    pos: usize,
    next: u64,
    cur_dts: u64,
    limit: u64,
    first: bool,
    prev_key: bool,
    prev_pts: u64,
}
struct Simulator {
    offset: i64,
    last_writer: Option<usize>,
}
impl Simulator {
    fn stuff(&mut self, st: &mut Stream<'_>, id: usize) {
        if st.ts.cur < 0 {
            st.ts.cur = self.offset;
        }
        if st.ts.temp > 0 {
            self.offset += PACKET_SIZE as i64;
            self.last_writer = Some(id);
            st.ts.cc += 1;
            st.ts.temp = 0;
        }
        if st.ts.last_end < 0 {
            st.ts.last_end = self.offset;
        }
        st.ts.cur_end = self.offset;
    }
    fn start(&mut self, streams: &mut [Stream<'_>], id: usize) {
        if let Some(other) = self.last_writer {
            if other != id && streams[other].ts.temp > 0 {
                self.stuff(&mut streams[other], other);
            }
        }
        let st = &mut streams[id];
        st.ts.last = st.ts.cur;
        st.ts.last_end = st.ts.cur_end;
        st.ts.cur = -1;
        st.ts.cur_end = -1;
        st.ts.temp += st.pes_hdr;
        if st.ts.temp >= 184 {
            st.ts.cur = self.offset;
            self.offset += PACKET_SIZE as i64;
            self.last_writer = Some(id);
            st.ts.cc += 1;
            st.ts.temp -= 184;
            if st.ts.temp == 0 {
                st.ts.last_end = self.offset;
            }
        }
    }
    fn write(&mut self, st: &mut Stream<'_>, id: usize, size: u32) {
        let size = size.wrapping_add(st.ts.temp);
        let count = size / 184;
        st.ts.temp = size - count * 184;
        if count == 0 {
            return;
        }
        if st.ts.cur < 0 {
            st.ts.cur = self.offset;
        }
        if st.ts.last_end < 0 {
            st.ts.last_end = self.offset + PACKET_SIZE as i64;
        }
        self.offset += count as i64 * PACKET_SIZE as i64;
        self.last_writer = Some(id);
        st.ts.cc += count;
    }
    fn flush(&mut self, st: &mut Stream<'_>, id: usize, last: bool) {
        self.stuff(st, id);
        if last {
            if st.ts.cc & 15 != 0 && st.track.media_type != MediaType::None {
                self.offset += (16 - (st.ts.cc & 15)) as i64 * PACKET_SIZE as i64;
                self.last_writer = Some(id);
            }
            st.ts.cc = 0;
        }
    }
    fn force(&mut self, streams: &mut [Stream<'_>], id: usize, last: bool) {
        let amount = streams[id].buf.last_flush;
        if amount == 0 {
            return;
        }
        self.start(streams, id);
        self.write(&mut streams[id], id, amount);
        self.flush(&mut streams[id], id, last);
        let b = &mut streams[id].buf;
        b.used -= amount;
        b.last_flush = 0;
        if b.state == 1 {
            b.cur_dts = b.last_dts;
        } else if b.state == 2 {
            b.state = 0;
        }
    }
    fn buf_write(&mut self, streams: &mut [Stream<'_>], id: usize, size: u32) {
        if streams[id].buf.state == 3 {
            self.write(&mut streams[id], id, size);
            return;
        }
        if streams[id].buf.used.wrapping_add(size) > 2930 {
            self.force(streams, id, false);
        }
        if streams[id].buf.used.wrapping_add(size) <= 2930 {
            streams[id].buf.used += size;
            return;
        }
        streams[id].buf.state = 3;
        self.start(streams, id);
        let total = streams[id].buf.used.wrapping_add(size);
        self.write(&mut streams[id], id, total);
        streams[id].buf.used = 0;
    }
    fn frame(&mut self, streams: &mut [Stream<'_>], id: usize, key: bool, size: u32, last: bool) {
        if streams[id].track.media_type == MediaType::Video {
            self.start(streams, id);
            let prologue = streams[id].aud + if key { streams[id].extra } else { 0 };
            self.write(&mut streams[id], id, prologue);
            self.write(&mut streams[id], id, size);
            self.flush(&mut streams[id], id, last);
            return;
        }
        let st = &mut streams[id];
        if st.buf.state == 0 {
            st.buf.cur_dts = st.cur_dts;
        }
        st.buf.last_dts = st.cur_dts;
        st.buf.state = 1;
        if streams[id].track.codec_id == CodecId::AAC {
            self.buf_write(streams, id, 7);
        }
        self.buf_write(streams, id, size);
        match streams[id].buf.state {
            1 => {
                streams[id].buf.last_flush = streams[id].buf.used;
                streams[id].buf.state = 2;
                if last {
                    self.force(streams, id, true);
                }
            }
            3 => {
                self.flush(&mut streams[id], id, last);
                streams[id].buf.state = 0;
            }
            _ => {}
        }
    }
}
fn prologue(track: &SimTrack) -> Result<(u32, u32)> {
    let unsupported = || ERR_SIMULATION_UNSUPPORTED.clone();
    if track.codec_id == CodecId::AVC {
        let cfg = codec::parse_avcc(&track.extra_data).map_err(|_| unsupported())?;
        if cfg.nal_packet_size_length != 4 {
            return Err(unsupported());
        }
        Ok((6, codec::nal_units_to_annex_b(&cfg).len() as u32))
    } else if track.codec_id == CodecId::HEVC {
        let cfg = codec::parse_hvcc(&track.extra_data).map_err(|_| unsupported())?;
        if cfg.nal_packet_size_length != 4 {
            return Err(unsupported());
        }
        Ok((7, codec::hvcc_nal_units(&cfg).len() as u32))
    } else {
        Err(unsupported())
    }
}
fn set_limit(streams: &mut [Stream<'_>], end: Option<u64>, scale: u32) {
    for st in streams {
        st.limit = end
            .map_or(u64::MAX, |end| {
                end.wrapping_mul(media::HLS_TIMESCALE as u64) / scale as u64
            })
            .wrapping_sub(if end.is_some() {
                st.track.clip_from as u64
            } else {
                0
            });
        st.first = true;
    }
}

pub fn simulate_iframes(
    tracks: &[SimTrack],
    segs: &[SimSegment],
    seg_timescale: u32,
    video_duration_ms: u32,
) -> Result<Vec<IframePoint>> {
    if segs.is_empty() {
        return Ok(Vec::new());
    }
    let mut streams = Vec::with_capacity(tracks.len());
    for (i, track) in tracks.iter().enumerate() {
        let video = track.media_type == MediaType::Video;
        let (aud, extra) = if video { prologue(track)? } else { (0, 0) };
        streams.push(Stream {
            track,
            ts: Ts::default(),
            pes_hdr: 14 + if i == 0 { 8 } else { 0 } + if video { 5 } else { 0 },
            aud,
            extra,
            buf: Buffer::default(),
            pos: 0,
            next: track.base,
            cur_dts: 0,
            limit: 0,
            first: true,
            prev_key: false,
            prev_pts: 0,
        });
    }
    let mut sim = Simulator {
        offset: (2 * PACKET_SIZE) as i64,
        last_writer: None,
    };
    let mut out = Vec::new();
    let (
        mut frame_start,
        mut frame_size,
        mut frame_start_time,
        mut first_frame_time,
        mut frame_seg_idx,
    ) = (0u64, 0u64, 0u32, 0u32, 0u32);
    let mut cur = 0usize;
    let mut repeat = segs[0].repeat as i64 - 1;
    let mut seg_end = segs[0].duration;
    let mut seg_index = segs[0].index;
    set_limit(
        &mut streams,
        if repeat <= 0 && segs.len() <= 1 {
            None
        } else {
            Some(seg_end)
        },
        seg_timescale,
    );
    loop {
        let selected = (0..streams.len())
            .filter(|&i| {
                streams[i].pos < streams[i].track.frames.len() && streams[i].next < streams[i].limit
            })
            .min_by_key(|&i| streams[i].next);
        let Some(id) = selected else {
            if repeat <= 0 {
                cur += 1;
                if cur >= segs.len() {
                    break;
                }
                repeat = segs[cur].repeat as i64;
            }
            repeat -= 1;
            seg_end = seg_end.wrapping_add(segs[cur].duration);
            set_limit(
                &mut streams,
                if repeat <= 0 && cur + 1 >= segs.len() {
                    None
                } else {
                    Some(seg_end)
                },
                seg_timescale,
            );
            sim.offset = (2 * PACKET_SIZE) as i64;
            sim.last_writer = None;
            seg_index = seg_index.wrapping_add(1);
            continue;
        };
        let frame = streams[id].track.frames[streams[id].pos];
        streams[id].pos += 1;
        let frame_offset = streams[id].next;
        streams[id].next = streams[id].next.wrapping_add(frame.duration as u64);
        streams[id].cur_dts = frame_offset;
        for other in 0..streams.len() {
            if other != id
                && streams[other].track.media_type != MediaType::Video
                && streams[other].buf.state != 0
                && frame_offset > streams[other].buf.cur_dts.wrapping_add(31500)
            {
                sim.force(&mut streams, other, false);
            }
        }
        let last = streams[id].pos >= streams[id].track.frames.len()
            || streams[id].next >= streams[id].limit;
        sim.frame(&mut streams, id, frame.key_frame != 0, frame.size, last);
        let st = &mut streams[id];
        if st.track.media_type != MediaType::Video {
            continue;
        }
        if !st.first && st.prev_key {
            let time = media::rescale_time(st.prev_pts, media::HLS_TIMESCALE, 1000) as u32;
            if frame_size != 0 {
                if time > frame_start_time {
                    out.push(IframePoint {
                        segment_index: frame_seg_idx,
                        duration_ms: time - frame_start_time,
                        offset: frame_start,
                        size: frame_size,
                    });
                }
            } else {
                first_frame_time = time;
            }
            frame_start = st.ts.last as u64;
            frame_size = st.ts.last_end.wrapping_sub(st.ts.last) as u64;
            frame_start_time = time;
            frame_seg_idx = seg_index;
        }
        if last && frame.key_frame != 0 {
            let time = media::rescale_time(
                frame_offset.wrapping_add(frame.pts_delay as u64),
                media::HLS_TIMESCALE,
                1000,
            ) as u32;
            if frame_size != 0 {
                if time > frame_start_time {
                    out.push(IframePoint {
                        segment_index: frame_seg_idx,
                        duration_ms: time - frame_start_time,
                        offset: frame_start,
                        size: frame_size,
                    });
                }
            } else {
                first_frame_time = time;
            }
            frame_start = st.ts.cur as u64;
            frame_size = st.ts.cur_end.wrapping_sub(st.ts.cur) as u64;
            frame_start_time = time;
            frame_seg_idx = seg_index;
        }
        st.prev_key = frame.key_frame != 0;
        st.prev_pts = frame_offset.wrapping_add(frame.pts_delay as u64);
        st.first = false;
    }
    let end = first_frame_time.wrapping_add(video_duration_ms);
    if frame_size != 0 && end > frame_start_time {
        out.push(IframePoint {
            segment_index: frame_seg_idx,
            duration_ms: end - frame_start_time,
            offset: frame_start,
            size: frame_size,
        });
    }
    Ok(out)
}
