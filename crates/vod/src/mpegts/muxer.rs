use super::{
    assign_streams, pat_pmt_header, write_pcr, write_pts, AnnexB, Stream, INITIAL_DTS, INITIAL_PCR,
    PACKET_SIZE, PCR_PID,
};
use crate::{
    codec,
    error::{Error, Result},
    media::{self, CodecId, MediaType},
};

const HLS_DELAY_HALF: u64 = 63000 / 2;
/// The most bytes of parameter sets that the key frames of one segment repeat.
const MAX_PARAMETER_SET_BYTES: u64 = 64 << 20;
const AUDIO_BUFFER_SIZE: usize = 15 * 184 + 170;

pub struct InTrack<'a> {
    pub info: media::MediaInfo,
    pub frames: Vec<media::Frame>,
    pub base: u64,
    pub read: Box<dyn Fn(&media::Frame) -> Result<Vec<u8>> + 'a>,
}

struct OutStream {
    stream: Stream,
    cc: u8,
    buf: Vec<u8>,
    flushed: usize,
    cur_dts: u64,
    cur_pts: u64,
    has_group: bool,
    annex: Option<AnnexB>,
    adts: Option<codec::Mp4aConfig>,
}

fn add_stuffing(pkt: &mut Vec<u8>) {
    let stuff = PACKET_SIZE - pkt.len();
    if stuff == 0 {
        return;
    }
    if pkt[3] & 0x20 != 0 {
        let base = 5 + pkt[4] as usize;
        pkt.splice(base..base, std::iter::repeat_n(0xff, stuff));
        pkt[4] += stuff as u8;
    } else {
        let mut adaptation = Vec::with_capacity(stuff);
        adaptation.push((stuff - 1) as u8);
        if stuff >= 2 {
            adaptation.push(0);
            adaptation.resize(stuff, 0xff);
        }
        pkt.splice(4..4, adaptation);
        pkt[3] |= 0x20;
    }
}

impl OutStream {
    fn emit_group(&mut self, out: &mut Vec<u8>, dts: u64, pts: u64, payload: &[u8], last: bool) {
        let video = self.stream.media_type == MediaType::Video;
        let len = 8 + payload.len() + if video { 5 } else { 0 };
        let pes_len = if len > 0xffff { 0 } else { len };
        let mut pkt = vec![
            0x47,
            (self.stream.pid >> 8) as u8 | 0x40,
            self.stream.pid as u8,
            0x10 | (self.cc & 15),
        ];
        self.cc = self.cc.wrapping_add(1);
        if self.stream.pid == PCR_PID {
            pkt[3] |= 0x20;
            pkt.extend_from_slice(&[7, 0x10]);
            write_pcr(&mut pkt, dts + INITIAL_PCR);
        }
        let flags = if video { 0xc0 } else { 0x80 };
        pkt.extend_from_slice(&[
            0,
            0,
            1,
            self.stream.sid,
            (pes_len >> 8) as u8,
            pes_len as u8,
            0x84,
            flags,
            if video { 10 } else { 5 },
        ]);
        write_pts(&mut pkt, (flags >> 6) as u32, pts + INITIAL_DTS);
        if video {
            write_pts(&mut pkt, 1, dts + INITIAL_DTS);
        }
        let mut remaining = payload;
        while !remaining.is_empty() {
            let mut room = PACKET_SIZE - pkt.len();
            if room == 0 {
                out.extend_from_slice(&pkt);
                pkt = vec![
                    0x47,
                    (self.stream.pid >> 8) as u8,
                    self.stream.pid as u8,
                    0x10 | (self.cc & 15),
                ];
                self.cc = self.cc.wrapping_add(1);
                room = 184;
            }
            let n = remaining.len().min(room);
            pkt.extend_from_slice(&remaining[..n]);
            remaining = &remaining[n..];
        }
        add_stuffing(&mut pkt);
        out.extend_from_slice(&pkt);
        if last {
            while self.cc & 15 != 0 {
                let start = out.len();
                out.extend_from_slice(&[
                    0x47,
                    (self.stream.pid >> 8) as u8,
                    self.stream.pid as u8,
                    0x30 | (self.cc & 15),
                    183,
                    0,
                ]);
                self.cc = self.cc.wrapping_add(1);
                out.resize(start + PACKET_SIZE, 0xff);
            }
        }
    }
    fn flush_audio(&mut self, out: &mut Vec<u8>, last: bool) {
        if self.flushed == 0 {
            return;
        }
        let rest = self.buf.split_off(self.flushed);
        let payload = std::mem::replace(&mut self.buf, rest);
        self.emit_group(out, self.cur_dts, self.cur_pts, &payload, last);
        self.flushed = 0;
        if self.buf.is_empty() {
            self.has_group = false;
        }
    }
    fn audio_frame(&mut self, out: &mut Vec<u8>, dts: u64, pts: u64, raw: &[u8], last: bool) {
        let need = raw.len()
            + if self.adts.is_some() {
                codec::SIZEOF_ADTS_FRAME_HEADER
            } else {
                0
            };
        if self.buf.len() + need > AUDIO_BUFFER_SIZE {
            self.flush_audio(out, false);
            if self.buf.len() + need > AUDIO_BUFFER_SIZE {
                let mut payload = if let Some(cfg) = &self.adts {
                    codec::build_adts_header(
                        Vec::new(),
                        cfg,
                        (raw.len() + codec::SIZEOF_ADTS_FRAME_HEADER) as u32,
                    )
                } else {
                    Vec::new()
                };
                payload.extend_from_slice(&self.buf);
                payload.extend_from_slice(raw);
                self.buf.clear();
                self.flushed = 0;
                self.has_group = false;
                self.emit_group(out, dts, pts, &payload, last);
                return;
            }
        }
        if !self.has_group {
            self.cur_dts = dts;
            self.cur_pts = pts;
            self.has_group = true;
        }
        if let Some(cfg) = &self.adts {
            self.buf = codec::build_adts_header(
                std::mem::take(&mut self.buf),
                cfg,
                (raw.len() + codec::SIZEOF_ADTS_FRAME_HEADER) as u32,
            );
        }
        self.buf.extend_from_slice(raw);
        self.flushed = self.buf.len();
        if last {
            self.flush_audio(out, true);
        }
    }
}

pub fn build_segment(tracks: &[InTrack<'_>], segment_index: u32) -> Result<Vec<u8>> {
    let mtracks: Vec<_> = tracks
        .iter()
        .map(|track| media::Track {
            media_info: track.info.clone(),
            ..Default::default()
        })
        .collect();
    let streams = assign_streams(&mtracks);
    let mut out = pat_pmt_header(&streams, segment_index);
    let mut enc = Vec::with_capacity(tracks.len());
    for (track, stream) in tracks.iter().zip(streams) {
        let annex = if track.info.media_type == MediaType::Video {
            let annex = AnnexB::new(&track.info)?;
            let keys = track.frames.iter().filter(|f| f.key_frame != 0).count();
            if (annex.extra_len() * keys) as u64 > MAX_PARAMETER_SET_BYTES {
                return Err(Error::new("mpegts: the parameter sets are too large"));
            }
            Some(annex)
        } else {
            None
        };
        let adts =
            if track.info.media_type != MediaType::Video && track.info.codec_id == CodecId::AAC {
                Some(codec::parse_mp4a_config(&track.info.extra_data)?)
            } else {
                None
            };
        enc.push(OutStream {
            stream,
            cc: 0,
            buf: Vec::new(),
            flushed: 0,
            cur_dts: 0,
            cur_pts: 0,
            has_group: false,
            annex,
            adts,
        });
    }
    let mut indices = vec![0; tracks.len()];
    let mut next: Vec<_> = tracks.iter().map(|track| track.base).collect();
    loop {
        let selected = (0..tracks.len())
            .filter(|&i| indices[i] < tracks[i].frames.len())
            .min_by_key(|&i| next[i]);
        let Some(i) = selected else { break };
        let f = &tracks[i].frames[indices[i]];
        let dts = next[i];
        let pts = dts + f.pts_delay as u64;
        next[i] += f.duration as u64;
        indices[i] += 1;
        let last = indices[i] >= tracks[i].frames.len();
        if tracks[i].info.media_type == MediaType::Video {
            for j in 0..tracks.len() {
                if j != i
                    && tracks[j].info.media_type != MediaType::Video
                    && enc[j].has_group
                    && enc[j].flushed > 0
                    && dts > enc[j].cur_dts + HLS_DELAY_HALF
                {
                    enc[j].flush_audio(&mut out, false);
                }
            }
        }
        let raw = (tracks[i].read)(f)?;
        if tracks[i].info.media_type == MediaType::Video {
            let payload = enc[i]
                .annex
                .as_ref()
                .unwrap()
                .transform(&raw, f.key_frame != 0)?;
            enc[i].emit_group(&mut out, dts, pts, &payload, last);
        } else {
            enc[i].audio_frame(&mut out, dts, pts, &raw, last);
        }
    }
    Ok(out)
}
