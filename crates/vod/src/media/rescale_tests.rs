use super::*;

#[test]
fn rescale_time_rounding() {
    // The C adds cur_scale/2 BEFORE dividing (media_format.h:11), so this is
    // round-half-up on the scaled value, not round-to-nearest at the end.
    let cases: &[(u64, u32, u32, u64, &str)] = &[
        (1000, 1000, 90000, 90000, "exact"),
        (
            1,
            1000,
            90000,
            90,
            "90 + 500 = 590 / 1000 = 0 -> rounds up to 90",
        ),
        (4, 1000, 90000, 360, "exact"),
        (1, 3000, 90000, 30, "30 + 1500 = 1530 / 3000 = 0"),
        (2, 3000, 90000, 60, "60 + 1500 = 1560 / 3000"),
        (0, 1000, 90000, 0, "zero stays zero"),
        (1024, 1000, 90000, 92160, "the HEVC edit-list offset"),
        (
            12345,
            1000,
            90000,
            1111050,
            "1111050 + 500 = 1111050 (integer division)",
        ),
    ];
    for &(inp, cur, new, want, why) in cases {
        let got = rescale_time(inp, cur, new);
        assert_eq!(
            got, want,
            "RescaleTime({inp}, {cur}, {new}) = {got}, want {want} ({why})"
        );
    }
}

#[test]
fn rescale_time_neg_applies_sign_around_magnitude() {
    // rescale_time_neg negates the magnitude result: it is NOT symmetric
    // round-toward-zero, and callers rely on that for edit lists.
    assert_eq!(
        rescale_time_neg(-1000, 1000, 90000),
        -90000,
        "negative exact"
    );
    assert_eq!(
        rescale_time_neg(-1, 1000, 90000),
        -90,
        "negative rounding: magnitude rounds half-up"
    );
    assert_eq!(rescale_time_neg(0, 1000, 90000), 0, "zero");
}

#[test]
fn millisecond_conversions() {
    assert_eq!(milliseconds_to_ticks(4000, 90000), 360000);
    assert_eq!(ticks_to_milliseconds(360000, 90000), 4000);
    // 2970 ticks is 33ms at 90k: MKV's ms-quantised frame durations land here.
    assert_eq!(ticks_to_milliseconds(2970, 90000), 33);
}

#[test]
fn codec_flags_match_the_c() {
    // VOD_CODEC_FLAG(name) == 1 << (codec_id - 1) (media_format.h:121).
    assert_eq!(codec_flag(CodecId::AVC), 1);
    assert_eq!(codec_flag(CodecId::HEVC), 2);
    assert_eq!(codec_flag(CodecId::AAC), 32);
    assert_eq!(codec_flag(CodecId::FLAC), 1 << 13);
    // The HLS fMP4 mask from ngx_http_vod_hls.c:19-28, as a sanity check that
    // the ids are ordered the way the port assumes.
    let hls_fmp4 = codec_flag(CodecId::AVC)
        | codec_flag(CodecId::HEVC)
        | codec_flag(CodecId::AV1)
        | codec_flag(CodecId::AAC)
        | codec_flag(CodecId::AC3)
        | codec_flag(CodecId::EAC3)
        | codec_flag(CodecId::MP3)
        | codec_flag(CodecId::DTS)
        | codec_flag(CodecId::FLAC);
    assert!(
        codec_in_mask(CodecId::FLAC, hls_fmp4) && !codec_in_mask(CodecId::VP9, hls_fmp4),
        "HLS fMP4 mask wrong: FLAC must be in, VP9 must be out"
    );
}

#[test]
fn track_mask() {
    let mut m: TrackMask = Default::default();
    assert!(!track_mask_is_bit_set(&m, 0), "fresh mask must be empty");
    // MAX_TRACK_COUNT == 64 means indices 0..63, i.e. exactly one 64-bit word.
    track_mask_set_bit(&mut m, 0);
    track_mask_set_bit(&mut m, 63);
    assert!(track_mask_is_bit_set(&m, 0) && track_mask_is_bit_set(&m, 63));
    assert!(!track_mask_is_bit_set(&m, 1) && !track_mask_is_bit_set(&m, 62));
    track_mask_set_all(&mut m);
    for b in [0u32, 1, 31, 32, 62, 63] {
        assert!(track_mask_is_bit_set(&m, b), "set-all must set bit {b}");
    }
    assert_eq!(track_mask_get_set_bits(&m), MAX_TRACK_COUNT as u32);
}

#[test]
fn parse_flag_groups_match_the_c() {
    // Group definitions, vod/media_format.h:69-74.
    assert_eq!(PARSE_FLAG_FRAMES_ALL, 0x1F0000);
    assert_eq!(PARSE_FLAG_RELATIVE_TIMESTMPS, 0x00800000);
    assert_eq!(PARSE_FLAG_DURATION_LIMITS_AND_TOTAL_SIZE, 0x00600000);
    assert_eq!(
        PARSE_FLAG_PARSED_EXTRA_DATA,
        PARSE_FLAG_EXTRA_DATA | PARSE_FLAG_EXTRA_DATA_PARSE
    );
    assert_eq!(PARSE_BASIC_METADATA_ONLY, 0);
}

#[test]
fn writer_chain_composition() {
    // Encryption composes by replacing the tail around any muxer
    // (CONTEXT.md §3 Stage 5): the head must survive that.
    use std::cell::RefCell;
    use std::rc::Rc;
    let got: Rc<RefCell<Vec<u8>>> = Rc::new(RefCell::new(Vec::new()));
    let g1 = got.clone();
    let g2 = got.clone();
    let head = move |p: &[u8]| {
        g1.borrow_mut().extend_from_slice(p);
        Ok(())
    };
    // stand-in for aes_cbc_encrypt_write
    let enc = move |p: &[u8]| {
        let x: Vec<u8> = p.iter().map(|b| b ^ 0xFF).collect();
        g2.borrow_mut().extend_from_slice(&x);
        Ok(())
    };
    let mut encrypted = SegmentWriter {
        write_head: Some(Box::new(head)),
        write_tail: Some(Box::new(enc)),
    };
    encrypted.write(&[0x00]).unwrap();
    let got = got.borrow();
    assert!(
        got.len() == 1 && got[0] == 0xFF,
        "tail wrapper must transform the byte: got {:#x?}",
        *got
    );
}

#[test]
fn rescale_products_over_64_bits() {
    // 60 h at 1 GHz to 90 kHz.
    let hours = 60 * 3600;
    assert_eq!(
        rescale_time(hours * 1_000_000_000, 1_000_000_000, 90_000),
        hours * 90_000
    );
    assert_eq!(
        ticks_to_milliseconds(u32::MAX as u64 * 4_000_000, u32::MAX),
        4_000_000_000
    );
    // The end of an unbounded range stays unbounded.
    assert_eq!(milliseconds_to_ticks(u64::MAX, 90_000), u64::MAX);
    assert_eq!(rescale_time_neg(i64::MIN, 1, 1000), -i64::MAX);
    assert_eq!(
        bitrate(200 << 30, 36_000_000_000_000, 1_000_000_000),
        47721858
    );
}

#[test]
fn timeline_bound() {
    assert!(!timeline_exceeded(u32::MAX as u64, 1000));
    assert!(timeline_exceeded(u32::MAX as u64 + 1, 1000));
    assert!(!timeline_exceeded(0, 0));
    assert!(timeline_exceeded(u64::MAX, u32::MAX));
}
