//! Tests for the DTS core frame header parser. Task A3: ffmpeg's Matroska
//! muxer writes no CodecPrivate for A_DTS, so the MKV reader derives the audio
//! parameters (sample rate, channels, frame size, bit rate) from the first core
//! frame. The header layout and both lookup tables are pinned here against
//! frames produced by ffmpeg's dca encoder.

use super::*;

/// Builds the first 10 bytes of a DTS core frame header. The field order
/// matches ETSI TS 102 114 §5.3.1: SYNC(32), FTYPE(1), SHORT(5), CPF(1),
/// NBLKS(7), FSIZE(14), AMODE(6), SFREQ(4), RATE(5).
fn dts_test_header(sfreq: u32, rate: u32, amode: u32, nblks: u32, frame_size: u32) -> Vec<u8> {
    let mut out = vec![0u8; 10];
    out[..4].copy_from_slice(&0x7ffe8001u32.to_be_bytes());
    let bits: [(u32, i32); 8] = [
        (0, 1),                     // frame type: normal
        (31, 5),                    // samples deficit
        (0, 1),                     // CRC present
        (nblks.wrapping_sub(1), 7), // sample blocks - 1
        (frame_size.wrapping_sub(1), 14),
        (amode, 6),
        (sfreq, 4),
        (rate, 5),
    ];
    let mut pos: usize = 32; // bits
    for (v, n) in bits {
        let mut i = n - 1;
        while i >= 0 {
            if v & (1u32 << i) != 0 {
                out[pos / 8] |= 1 << (7 - pos % 8);
            }
            pos += 1;
            i -= 1;
        }
    }
    out
}

#[test]
fn parse_dts_core_header_table() {
    struct Tc {
        name: &'static str,
        sfreq: u32,
        rate: u32,
        amode: u32,
        want_rate: u32,
        want_ch: u16,
        want_br: u32,
    }
    let tc = |name, sfreq, rate, amode, want_rate, want_ch, want_br| Tc {
        name,
        sfreq,
        rate,
        amode,
        want_rate,
        want_ch,
        want_br,
    };
    let cases = [
        tc("8k mono", 1, 0, 0, 8000, 1, 32000),
        tc("16k", 2, 7, 0, 16000, 1, 224000),
        tc("32k", 3, 10, 2, 32000, 2, 384000),
        tc("11.025k", 6, 1, 0, 11025, 1, 56000),
        tc("22.05k", 7, 5, 2, 22050, 2, 128000),
        tc("44.1k", 8, 12, 2, 44100, 2, 512000),
        tc("88.2k", 11, 15, 2, 88200, 2, 768000),
        tc("176.4k", 12, 15, 2, 176400, 2, 768000),
        tc("48k stereo (ffmpeg dca)", 13, 15, 2, 48000, 2, 768000),
        tc("96k", 14, 15, 2, 96000, 2, 768000),
        tc("192k", 15, 15, 2, 192000, 2, 768000),
        tc("48k 5.1 + LFE", 13, 15, 0x10 | 9, 48000, 6, 768000),
    ];
    for tc in cases {
        let mut frame = dts_test_header(tc.sfreq, tc.rate, tc.amode, 16, 1024);
        let pad = 1024 - frame.len();
        frame.extend(std::iter::repeat_n(0u8, pad));
        let h = parse_dts_core_header(&frame)
            .unwrap_or_else(|e| panic!("{}: ParseDTSCoreHeader: {e}", tc.name));
        assert_eq!(h.sample_rate, tc.want_rate, "{}: sample rate", tc.name);
        assert_eq!(h.channels, tc.want_ch, "{}: channels", tc.name);
        assert_eq!(h.bit_rate, tc.want_br, "{}: bit rate", tc.name);
        assert_eq!(h.frame_size, 1024, "{}: frame size", tc.name);
        assert_eq!(h.samples, 512, "{}: samples (16 blocks x 32)", tc.name);
    }
}

/// Pins the non-CBR rate indices: open bit rate, VBR and lossless have no
/// number to report.
#[test]
fn parse_dts_core_header_open_rates() {
    for rate in [29u32, 30, 31] {
        let frame = dts_test_header(13, rate, 2, 16, 1024);
        let h = parse_dts_core_header(&frame).unwrap_or_else(|e| panic!("rate index {rate}: {e}"));
        assert_eq!(h.bit_rate, 0, "rate index {rate}: bit rate");
    }
}

/// Finds the sync word after leading stuffing (some muxers prepend garbage
/// inside the block payload).
#[test]
fn parse_dts_core_header_padding() {
    let mut frame = vec![0xde, 0xad, 0xbe, 0xef];
    frame.extend(dts_test_header(13, 15, 2, 16, 1024));
    let h = parse_dts_core_header(&frame).expect("ParseDTSCoreHeader");
    assert!(
        h.sample_rate == 48000 && h.channels == 2,
        "got {} Hz {} ch, want 48000/2",
        h.sample_rate,
        h.channels
    );
}

#[test]
fn parse_dts_core_header_errors() {
    let good = dts_test_header(13, 15, 2, 16, 1024);
    let mut bad_sync = vec![0x7f, 0xfe, 0x80, 0x00];
    bad_sync.extend_from_slice(&good[4..]);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty", vec![]),
        ("short", good[..9].to_vec()),
        ("bad sync", bad_sync),
        ("reserved sfreq 0", dts_test_header(0, 15, 2, 16, 1024)),
        ("reserved sfreq 4", dts_test_header(4, 15, 2, 16, 1024)),
        ("reserved sfreq 5", dts_test_header(5, 15, 2, 16, 1024)),
        ("reserved sfreq 9", dts_test_header(9, 15, 2, 16, 1024)),
        ("reserved sfreq 10", dts_test_header(10, 15, 2, 16, 1024)),
        (
            "frame size below minimum",
            dts_test_header(13, 15, 2, 1, 95),
        ),
        ("no sync word", vec![0u8; 32]),
    ];
    for (name, frame) in cases {
        assert!(
            parse_dts_core_header(&frame).is_err(),
            "{name}: ParseDTSCoreHeader succeeded, want an error"
        );
    }
}
