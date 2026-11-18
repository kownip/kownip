//! DTS core frame header parsing.
//!
//! Task A3: ffmpeg's Matroska muxer writes no CodecPrivate for A_DTS, so the
//! MKV reader has no AudioSpecificConfig-like blob. Every DTS core frame
//! repeats the parameters the MP4 sample entry needs, so the reader derives
//! them from the first frame of the track.
//!
//! Header layout (ETSI TS 102 114 §5.3.1, DTS core frame header):
//!
//! ```text
//! SYNC    32  0x7FFE8001
//! FTYPE    1  frame type
//! SHORT    5  samples deficit
//! CPF      1  CRC present
//! NBLKS    7  PCM sample blocks - 1 (32 samples each)
//! FSIZE   14  frame size in bytes - 1
//! AMODE    6  audio channel arrangement
//! SFREQ    4  core sampling frequency code
//! RATE     5  transmission bit rate code
//! ```
//!
//! The SFREQ and RATE tables are the ones ffmpeg's dca decoder uses; SFREQ 3,
//! 8 and 13 are the values ffmpeg's dca encoder writes for 32, 44.1 and 48 kHz
//! (pinned by dts_test.go against real encoder output).

use crate::error::{Error, Result};

/// The subset of a DTS core frame header the transcoding-free writers need.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DtsCoreHeader {
    /// Hz
    pub sample_rate: u32,
    /// Primary channels plus LFE
    pub channels: u16,
    /// Bytes in this frame
    pub frame_size: u32,
    /// Nominal bits/s; 0 for open/VBR/lossless
    pub bit_rate: u32,
    /// PCM samples per frame (NBLKS * 32)
    pub samples: u32,
}

/// Indexes the SFREQ field (ETSI TS 102 114 Table 5-4). 0 marks a reserved
/// code.
const DTS_SAMPLE_RATES: [u32; 16] = [
    0, 8000, 16000, 32000, 0, 0, 11025, 22050, 44100, 0, 0, 88200, 176400, 48000, 96000, 192000,
];

/// Indexes the RATE field. The last three entries are open bit rate, VBR and
/// lossless, which have no nominal number.
const DTS_BIT_RATES: [u32; 32] = [
    32000, 56000, 64000, 96000, 112000, 128000, 192000, 224000, 256000, 320000, 384000, 448000,
    512000, 576000, 640000, 768000, 896000, 1024000, 1152000, 1280000, 1344000, 1408000, 1411200,
    1472000, 1536000, 1920000, 2048000, 3072000, 3840000, 0, 0, 0,
];

/// Maps the low nibble of AMODE to the primary channel count (libdca
/// dca_channels). AMODE bit 0x10 adds the LFE channel.
const DTS_AMODE_CHANNELS: [u16; 16] = [1, 2, 2, 2, 2, 3, 3, 4, 4, 5, 6, 6, 6, 7, 8, 8];

/// The big-endian core sync word. Matroska carries DTS as big-endian core
/// frames; little-endian (WAV) sources are out of scope.
const DTS_SYNC_WORD: u32 = 0x7FFE8001;

/// Bounds how far into the frame the sync word is searched. A core frame
/// starts with it; the slack covers a muxer that prepends stuffing inside the
/// block payload.
const DTS_SYNC_SEARCH: i64 = 64;

/// Reads the parameters from one DTS core frame. It fails for a frame without
/// a sync word, a truncated header, a reserved sampling frequency or an
/// implausibly small frame size.
pub fn parse_dts_core_header(frame: &[u8]) -> Result<DtsCoreHeader> {
    let mut start: i64 = -1;
    let mut limit = frame.len() as i64 - 4;
    if limit > DTS_SYNC_SEARCH {
        limit = DTS_SYNC_SEARCH;
    }
    let mut i: i64 = 0;
    while i <= limit {
        let u = i as usize;
        let w = u32::from_be_bytes([frame[u], frame[u + 1], frame[u + 2], frame[u + 3]]);
        if w == DTS_SYNC_WORD {
            start = i;
            break;
        }
        i += 1;
    }
    if start < 0 {
        return Err(Error::new("dts: core sync word not found"));
    }
    // SYNC(32) + FTYPE(1) + SHORT(5) + CPF(1) + NBLKS(7) + FSIZE(14) +
    // AMODE(6) + SFREQ(4) + RATE(5) = 75 bits.
    let head = &frame[start as usize..];
    if head.len() < 10 {
        return Err(Error::new(format!(
            "dts: core header truncated ({} bytes)",
            head.len()
        )));
    }
    let mut bits = DtsBitReader {
        buf: head,
        pos: 32,
        err: false,
    };
    bits.skip(1 + 5 + 1); // frame type, samples deficit, CRC present
    let blocks = bits.get(7).wrapping_add(1);
    let frame_size = bits.get(14).wrapping_add(1);
    let amode = bits.get(6);
    let sfreq = bits.get(4);
    let rate = bits.get(5);
    if bits.err {
        return Err(Error::new("dts: core header truncated"));
    }
    if frame_size < 96 {
        return Err(Error::new(format!(
            "dts: frame size {frame_size} is below the 96-byte minimum"
        )));
    }
    let sample_rate = DTS_SAMPLE_RATES[sfreq as usize];
    if sample_rate == 0 {
        return Err(Error::new(format!(
            "dts: reserved sampling frequency code {sfreq}"
        )));
    }
    let mut channels = DTS_AMODE_CHANNELS[(amode & 0xF) as usize];
    if amode & 0x10 != 0 {
        channels += 1;
    }
    Ok(DtsCoreHeader {
        sample_rate,
        channels,
        frame_size,
        bit_rate: DTS_BIT_RATES[rate as usize],
        samples: blocks.wrapping_mul(32),
    })
}

/// Reads MSB-first fields from a header. It is deliberately tiny: the header
/// is at most 10 bytes and every read is bounds-checked through pos/len before
/// use.
struct DtsBitReader<'a> {
    buf: &'a [u8],
    pos: usize,
    err: bool,
}

impl<'a> DtsBitReader<'a> {
    fn get(&mut self, n: usize) -> u32 {
        let mut v: u32 = 0;
        for _ in 0..n {
            if self.pos >= self.buf.len() * 8 {
                self.err = true;
                return 0;
            }
            v = v << 1 | ((self.buf[self.pos / 8] >> (7 - (self.pos % 8) as u32)) & 1) as u32;
            self.pos += 1;
        }
        v
    }

    fn skip(&mut self, n: usize) {
        if self.pos + n > self.buf.len() * 8 {
            self.err = true;
            return;
        }
        self.pos += n;
    }
}
