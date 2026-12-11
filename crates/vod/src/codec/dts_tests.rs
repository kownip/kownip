//! Tests for the DTS core frame header parser. Task A3: ffmpeg's Matroska
//! muxer writes no CodecPrivate for A_DTS, so the MKV reader derives the audio
//! parameters (sample rate, channels, frame size, bit rate) from the first core
//! frame. The header layout and both lookup tables are pinned here against
//! frames produced by ffmpeg's dca encoder.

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
