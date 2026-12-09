//! Table tests built from REAL BYTES extracted from the corpus
//! (tests/corpus/files/*.mp4, non-faststart so moov sits after mdat).
//!
//! Observed reference CODECS strings (curl http://127.0.0.1:8001/local/hls/
//! content/<file>.mp4/master-v1-a1.m3u8, quoted verbatim and used as
//! expectations below):
//!
//! ```text
//! avc_aac.mp4:  CODECS="avc1.42c01e,mp4a.40.2"
//! hevc_aac.mp4: CODECS="hvc1.1.6.L63.90,mp4a.40.2"
//! avc_ac3.mp4:  CODECS="avc1.42c01e,ac-3"
//! ```

use super::*;
use crate::media::{AudioInfo, VideoInfo};

fn must_decode_hex(s: &str) -> Vec<u8> {
    let s: String = s.split_whitespace().collect();
    assert!(s.len().is_multiple_of(2), "bad hex literal");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("bad hex literal"))
        .collect()
}

fn hex_encode(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The avcC payload of tests/corpus/files/avc_aac.mp4 (identical bytes in
/// avc_ac3.mp4). ffprobe: h264 640x360, Constrained Baseline, level 30.
const REAL_AVCC: &str =
    "0142c01effe100196742c01eda0280bfe5c044000003000400000300f03c58ba8001000468ce0fc8";

/// The esds payload of tests/corpus/files/avc_aac.mp4 (identical in
/// hevc_aac.mp4). ffprobe audio: aac LC, 48000 Hz, 2 channels.
const REAL_ESDS: &str =
    "000000000380808025000200048080801740150000000001f4590001f4590580808005119056e500068080800102";

/// The dac3 payload of tests/corpus/files/avc_ac3.mp4. ffprobe audio: ac3,
/// 48000 Hz, 1 channel.
const REAL_DAC3: &str = "100940";

/// The dOps payload of tests/corpus/files/vp9_opus.mp4. ffprobe audio: opus,
/// 48000 Hz, 1 channel.
const REAL_DOPS: &str = "000101380000bb80000000";

/// The hvcC payload of tests/corpus/files/hevc_aac.mp4 (2439 bytes). ffprobe
/// video: hevc 640x360, Main, level 63.
const REAL_HVCC: &str = "0101600000009000000000003ff000fcfdf8f800000f04a00001001840010c01ffff01600000030090000003000003003f959409a10001002b42010101600000030090000003000003003fa005020171f2e595952930bc05a020000003002000000303c1a2000100064401c073c18927000109134e0105ffffffffffffffffff0e2ca2de09b51747dbbb55a4fe7fc2fc4e7832363520286275696c642032313529202d20342e312b312d316431313762653a5b4d6163204f5320585d5b636c616e672031362e302e305d5b3634206269745d20386269742b31306269742b3132626974202d20482e3236352f4845564320636f646563202d20436f7079726967687420323031332d3230313820286329204d756c7469636f7265776172652c20496e63202d20687474703a2f2f783236352e6f7267202d206f7074696f6e733a2063707569643d3334206672616d652d746872656164733d3320777070206e6f2d706d6f6465206e6f2d706d65206e6f2d70736e72206e6f2d7373696d206c6f672d6c6576656c3d2d312062697464657074683d3820696e7075742d6373703d31206670733d33302f3120696e7075742d7265733d3634307833363020696e7465726c6163653d3020746f74616c2d6672616d65733d30206c6576656c2d6964633d3020686967682d746965723d31207568642d62643d30207265663d31206e6f2d616c6c6f772d6e6f6e2d636f6e666f726d616e6365206e6f2d7265706561742d6865616465727320616e6e657862206e6f2d617564206e6f2d656f62206e6f2d656f73206e6f2d68726420696e666f20686173683d302074656d706f72616c2d6c61796572733d30206f70656e2d676f70206d696e2d6b6579696e743d3330206b6579696e743d333020676f702d6c6f6f6b61686561643d3020626672616d65733d3320622d61646170743d3020622d707972616d696420626672616d652d626961733d302072632d6c6f6f6b61686561643d35206c6f6f6b61686561642d736c696365733d30207363656e656375743d30206e6f2d686973742d7363656e65637574207261646c3d30206e6f2d73706c696365206e6f2d696e7472612d72656672657368206374753d3332206d696e2d63752d73697a653d3136206e6f2d72656374206e6f2d616d70206d61782d74752d73697a653d33322074752d696e7465722d64657074683d312074752d696e7472612d64657074683d31206c696d69742d74753d302072646f712d6c6576656c3d302064796e616d69632d72643d302e3030206e6f2d7373696d2d7264206e6f2d7369676e68696465206e6f2d74736b6970206e722d696e7472613d30206e722d696e7465723d30206e6f2d636f6e73747261696e65642d696e747261207374726f6e672d696e7472612d736d6f6f7468696e67206d61782d6d657267653d32206c696d69742d726566733d30206e6f2d6c696d69742d6d6f646573206d653d30207375626d653d30206d6572616e67653d35372074656d706f72616c2d6d7670206e6f2d6672616d652d647570206e6f2d686d65206e6f2d77656967687470206e6f2d77656967687462206e6f2d616e616c797a652d7372632d70696373206465626c6f636b3d303a30206e6f2d73616f206e6f2d73616f2d6e6f6e2d6465626c6f636b2072643d322073656c6563746976652d73616f3d30206561726c792d736b69702072736b697020666173742d696e747261206e6f2d74736b69702d66617374206e6f2d63752d6c6f73736c657373206e6f2d622d696e747261206e6f2d73706c697472642d736b697020726470656e616c74793d30207073792d72643d322e3030207073792d72646f713d302e3030206e6f2d72642d726566696e65206e6f2d6c6f73736c65737320636271706f6666733d3020637271706f6666733d302072633d637266206372663d32382e302071636f6d703d302e3630207170737465703d342073746174732d77726974653d302073746174732d726561643d30206970726174696f3d312e3430207062726174696f3d312e33302061712d6d6f64653d312061712d737472656e6774683d302e303020637574726565207a6f6e652d636f756e743d30206e6f2d7374726963742d6362722071672d73697a653d3332206e6f2d72632d677261696e2071706d61783d36392071706d696e3d30206e6f2d636f6e73742d766276207361723d31206f7665727363616e3d3020766964656f666f726d61743d352072616e67653d3020636f6c6f727072696d3d32207472616e736665723d3220636f6c6f726d61747269783d32206368726f6d616c6f633d3020646973706c61792d77696e646f773d3020636c6c3d302c30206d696e2d6c756d613d30206d61782d6c756d613d323535206c6f67322d6d61782d706f632d6c73623d38207675692d74696d696e672d696e666f207675692d6872642d696e666f20736c696365733d31206e6f2d6f70742d71702d707073206e6f2d6f70742d7265662d6c6973742d6c656e6774682d707073206e6f2d6d756c74692d706173732d6f70742d727073207363656e656375742d626961733d302e3035206e6f2d6f70742d63752d64656c74612d7170206e6f2d61712d6d6f74696f6e206e6f2d6864723130206e6f2d68647231302d6f7074206e6f2d6468647231302d6f7074206e6f2d6964722d7265636f766572792d73656920616e616c797369732d72657573652d6c6576656c3d3020616e616c797369732d736176652d72657573652d6c6576656c3d3020616e616c797369732d6c6f61642d72657573652d6c6576656c3d30207363616c652d666163746f723d3020726566696e652d696e7472613d3020726566696e652d696e7465723d3020726566696e652d6d763d3120726566696e652d6374752d646973746f7274696f6e3d30206e6f2d6c696d69742d73616f206374752d696e666f3d30206e6f2d6c6f77706173732d64637420726566696e652d616e616c797369732d747970653d3020636f70792d7069633d31206d61782d617573697a652d666163746f723d312e30206e6f2d64796e616d69632d726566696e65206e6f2d73696e676c652d736569206e6f2d686576632d6171206e6f2d737674206e6f2d6669656c642071702d61646170746174696f6e2d72616e67653d312e3030207363656e656375742d61776172652d71703d30636f6e666f726d616e63652d77696e646f772d6f6666736574732072696768743d3020626f74746f6d3d30206465636f6465722d6d61782d726174653d30206e6f2d7662762d6c6976652d6d756c74692d70617373206e6f2d6d63737466206e6f2d73627263206e6f2d6672616d652d726380";

#[test]
fn parse_avcc_real_bytes() {
    let cfg = parse_avcc(&must_decode_hex(REAL_AVCC)).expect("ParseAVCC");
    // avcc_config_t header: version 01, profile 42, compat c0, level 1e.
    assert!(cfg.profile == 0x42 && cfg.profile_compat == 0xc0 && cfg.level == 0x1e);
    // (nula_length_size & 3) + 1 = (0xff & 3) + 1.
    assert_eq!(cfg.nal_packet_size_length, 4);
    assert!(cfg.sps.len() == 1 && cfg.pps.len() == 1);
    // SPS unit: 25 bytes starting 67 42 c0 1e; PPS unit: 68 ce 0f c8.
    assert!(cfg.sps[0].len() == 25 && cfg.sps[0][0] == 0x67);
    assert_eq!(hex_encode(&cfg.pps[0]), "68ce0fc8");
    // Flattened form: 4-byte 00 00 00 01 prefix per unit (the C writes
    // *((uint32_t*)p) = 0x01000000, little-endian bytes).
    let flat = nal_units_to_annex_b(&cfg);
    assert_eq!(flat.len(), (4 + 25) + (4 + 4));
    assert!(flat[0] == 0 && flat[1] == 0 && flat[2] == 0 && flat[3] == 1);
    assert!(flat[4] == 0x67 && flat[4 + 25 + 4] == 0x68);
}

#[test]
fn parse_avcc_errors() {
    let cases: [(&str, &[u8]); 5] = [
        ("empty", &[]),
        ("short", &[0x01, 0x42, 0xc0, 0x1e]),
        ("nocount", &[0x01, 0x42, 0xc0, 0x1e, 0xff]),
        ("lencut", &[0x01, 0x42, 0xc0, 0x1e, 0xff, 0xe1, 0x00]),
        (
            "unitcut",
            &[0x01, 0x42, 0xc0, 0x1e, 0xff, 0xe1, 0x00, 0x19, 0x67],
        ),
    ];
    for (name, data) in cases {
        assert!(parse_avcc(data).is_err(), "{name}: expected error, got nil");
    }
}

#[test]
fn parse_avcc_error_text_wraps_bad_data() {
    let e = parse_avcc(&[0x01, 0x42, 0xc0, 0x1e]).unwrap_err();
    assert_eq!(e.message(), "codec: bad data: avcC size 4 too small");
    assert!(e.is(&ERR_BAD_DATA));
}

#[test]
fn parse_esds_real_bytes() {
    let payload = must_decode_hex(REAL_ESDS);
    let (object_type_id, asc, bitrate) = parse_esds(&payload).expect("ParseESDS");
    // DecConfig object_type_id 0x40 => AAC (mp4_parser.c:2787-2797).
    assert_eq!(object_type_id, 0x40);
    // DecSpecificDescr bytes: the AudioSpecificConfig.
    let asc = asc.expect("asc");
    assert_eq!(hex_encode(&asc), "119056e500");
    // avg_bitrate field verbatim (the C copies it into media_info.bitrate,
    // mp4_parser.c:2096, without interpretation).
    assert_eq!(bitrate, 0x1f459);

    let cfg = parse_audio_specific_config(&asc).expect("ParseAudioSpecificConfig");
    // 0x11 = 00010 001|1: object type 2 (AAC LC), srate idx 3 (48000),
    // 0x90 top bits: channels 2. ffprobe agrees: aac LC 48000 2ch.
    assert_eq!(cfg.object_type, 2);
    assert_eq!(cfg.sample_rate, 48000);
    assert_eq!(cfg.channels, 2);
}

#[test]
fn parse_audio_specific_config_escapes() {
    // object type escape: 11111 (31) then 6 bits 000101 => 32+5 = 37;
    // srate idx 0 (96000); channels 1.
    let raw = [0xF8, 0xA0, 0x20];
    let cfg = parse_audio_specific_config(&raw).expect("escape");
    assert_eq!(cfg.object_type, 37);
    assert!(cfg.sample_rate == 96000 && cfg.channels == 1);

    // explicit sample rate: idx 15 then 24-bit 44100 = 0x00AC44, channels 2.
    // Bits: 00010 1111 000000001010110001000100 0010, padded to 5 bytes.
    let raw = [0x17, 0x80, 0x56, 0x22, 0x10];
    let cfg = parse_audio_specific_config(&raw).expect("explicit rate");
    assert!(
        cfg.object_type == 2 && cfg.sample_rate == 44100 && cfg.channels == 2,
        "got {cfg:?}"
    );
}

#[test]
fn parse_audio_specific_config_errors() {
    assert!(
        parse_audio_specific_config(&[]).is_err(),
        "empty: expected error"
    );
    assert!(
        parse_audio_specific_config(&[0x11]).is_err(),
        "truncated: expected error"
    );
    // reserved sample-rate index 13: no defined rate.
    assert!(
        parse_audio_specific_config(&[0x16, 0xA0]).is_err(),
        "reserved srate idx: expected error"
    );
}

#[test]
fn parse_esds_errors() {
    assert!(
        parse_esds(&[0, 0, 0]).is_err(),
        "short header: expected error"
    );
    assert!(
        parse_esds(&[0, 0, 0, 0]).is_err(),
        "no descriptor: expected error"
    );
    // First tag is not ES (0x04 DecConfig straight away): the C skips 2 ID
    // bytes and continues (mp4_parser.c:2295-2298). Ported literally.
    let payload =
        must_decode_hex("0000000004808080174015000000000001f4590001f4590580808005119056e500");
    let (ot, asc, _) = parse_esds(&payload).expect("non-ES first tag");
    assert!(
        ot == 0 && asc.is_none(),
        "non-ES first tag: got ot={ot:#x} asc={asc:?}, want fail-open zeros"
    );
    // DecSpecific length overruns the buffer: inflate the length varint's
    // final byte (payload offset 34).
    let mut bad = must_decode_hex(REAL_ESDS);
    let n = bad.len();
    bad[n - 12] = 0x7f;
    assert!(
        parse_esds(&bad).is_err(),
        "oversize DecSpecific: expected error"
    );
}

#[test]
fn parse_hvcc_real_bytes() {
    let payload = must_decode_hex(REAL_HVCC);
    assert_eq!(payload.len(), 2439);
    let cfg = parse_hvcc(&payload).expect("ParseHVCC");
    assert!(
        cfg.general_profile_space == 0 && cfg.general_profile_idc == 1,
        "want 0/1 (Main)"
    );
    assert!(!cfg.general_tier_flag, "tier flag set, want L");
    assert_eq!(cfg.level_idc, 63);
    assert_eq!(cfg.nal_packet_size_length, 4);
    // VPS (32) + SPS (33) + PPS (34) + prefix SEI (39) arrays.
    for typ in [32u8, 33, 34, 39] {
        assert!(
            cfg.arrays.get(&typ).is_some_and(|a| !a.is_empty()),
            "no NAL units for type {typ}"
        );
    }
    let mut total = 0;
    for arr in cfg.arrays.values() {
        for u in arr {
            total += 4 + u.len();
        }
    }
    assert_eq!(
        total,
        hvcc_nal_units(&cfg).len(),
        "HVCCNALUnits length mismatch"
    );
    let flat = hvcc_nal_units(&cfg);
    assert!(flat[0] == 0 && flat[3] == 1);
}

#[test]
fn parse_hvcc_errors() {
    assert!(parse_hvcc(&[]).is_err(), "empty: expected error");
    assert!(
        parse_hvcc(&[0u8; 21]).is_err(),
        "short header: expected error"
    );
    // 22-byte header with no array count byte.
    assert!(
        parse_hvcc(&[0u8; 22]).is_err(),
        "no type count: expected error"
    );
}

#[test]
fn opus_head_from_dops_real_bytes() {
    let dops = must_decode_hex(REAL_DOPS);
    let (head, delay) = opus_head_from_dops(&dops).expect("OpusHeadFromDOps");
    // dOps: version 00, channels 01, initial_padding 01 38 BE (=312),
    // sample_rate 00 00 bb 80 BE (=48000), gain 00 00, mapping 00.
    // OpusHead: magic + version 1 + channels + LE-swapped fields + 0.
    let want = "4f70757348656164".to_string() + "01" + "01" + "3801" + "80bb0000" + "0000" + "00";
    assert_eq!(hex_encode(&head), want);
    assert_eq!(head.len(), 19); // sizeof(opus_extra_data_t), asserted in C too
                                // codecDelay = 312 * 1e9 / 48000 (mp4_parser.c:2210).
    assert_eq!(delay, 6500000);
    assert!(
        opus_head_from_dops(&dops[..10]).is_err(),
        "short dOps: expected error"
    );
}

#[test]
fn channels_from_dac3_real_bytes() {
    let (channels, layout) = channels_from_dac3(&must_decode_hex(REAL_DAC3));
    // bytes 10 09 40: acmod = (0x09>>3)&7 = 1 (mono/stereo? table[1] =
    // MONO), lfeon = (0x09>>2)&1 = 0. ffprobe: 1 channel.
    assert_eq!(channels, 1);
    assert_eq!(layout, CH_FRONT_CENTER, "want MONO");
    // acmod 2 (stereo), lfeon 1 => stereo + LFE = 3 channels.
    let (channels, _) = channels_from_dac3(&[0x00, 0x14]);
    assert_eq!(channels, 3, "stereo+lfe channels");
    assert_eq!(
        channels_from_dac3(&[0x00]).0,
        0,
        "short dac3 channels, want 0 (C leaves unset)"
    );
}

#[test]
fn channels_from_dec3_cases() {
    // acmod 7 (5.0, side surrounds) + lfeon 1 => stereo+centre+side pair
    // +LFE = 6 channels.
    let (channels, layout) = channels_from_dec3(&[0x00, 0x00, 0x00, 0x0f, 0x00]);
    assert_eq!(channels, 6);
    assert_eq!(layout, CH_LAYOUT_5POINT0 | CH_LOW_FREQUENCY);
    assert_eq!(
        channels_from_dec3(&[0x00, 0x00, 0x00]).0,
        0,
        "short dec3 channels"
    );
}

fn video_info(codec: CodecId, format: u32, extra: &[u8]) -> MediaInfo {
    MediaInfo {
        media_type: MediaType::Video,
        format,
        codec_id: codec,
        extra_data: extra.to_vec(),
        video: Some(Box::new(VideoInfo::default())),
        ..Default::default()
    }
}

fn audio_info(codec: CodecId, format: u32, object_type_id: u8, extra: &[u8]) -> MediaInfo {
    MediaInfo {
        media_type: MediaType::Audio,
        format,
        codec_id: codec,
        extra_data: extra.to_vec(),
        audio: Some(Box::new(AudioInfo {
            object_type_id,
            ..Default::default()
        })),
        ..Default::default()
    }
}

/// Reproduces the exact CODECS strings the reference emits (observed via curl,
/// master-v1-a1.m3u8):
///
/// ```text
/// avc_aac.mp4:  CODECS="avc1.42c01e,mp4a.40.2"
/// hevc_aac.mp4: CODECS="hvc1.1.6.L63.90,mp4a.40.2"
/// avc_ac3.mp4:  CODECS="avc1.42c01e,ac-3"
/// ```
#[test]
fn codec_name_real_files() {
    let avcc = must_decode_hex(REAL_AVCC);
    let hvcc = must_decode_hex(REAL_HVCC);
    let (_, asc, _) = parse_esds(&must_decode_hex(REAL_ESDS)).expect("ParseESDS");
    let asc = asc.expect("asc");
    let avc_cfg = parse_avcc(&avcc).expect("ParseAVCC");
    let hvc_cfg = parse_hvcc(&hvcc).expect("ParseHVCC");
    let cases: Vec<(&str, MediaInfo, Option<CodecCfg<'_>>, &str)> = vec![
        (
            "avc_aac video",
            video_info(CodecId::AVC, 0x31637661, &avcc),
            Some(CodecCfg::Avc(&avc_cfg)),
            "avc1.42c01e",
        ),
        (
            "avc_aac video/nocfg",
            video_info(CodecId::AVC, 0x31637661, &avcc),
            None,
            "avc1.42c01e",
        ),
        (
            "avc_aac audio",
            audio_info(CodecId::AAC, 0x6134706d, 0x40, &asc),
            None,
            "mp4a.40.2",
        ),
        (
            "hevc_aac video",
            video_info(CodecId::HEVC, 0x31637668, &hvcc),
            Some(CodecCfg::Hvc(&hvc_cfg)),
            "hvc1.1.6.L63.90",
        ),
        (
            "hevc_aac video/nocfg",
            video_info(CodecId::HEVC, 0x31637668, &hvcc),
            None,
            "hvc1.1.6.L63.90",
        ),
        (
            "hevc_aac audio",
            audio_info(CodecId::AAC, 0x6134706d, 0x40, &asc),
            None,
            "mp4a.40.2",
        ),
        (
            "avc_ac3 video",
            video_info(CodecId::AVC, 0x31637661, &avcc),
            Some(CodecCfg::Avc(&avc_cfg)),
            "avc1.42c01e",
        ),
        (
            "avc_ac3 audio",
            audio_info(CodecId::AC3, 0x332d6361, 0, &[]),
            None,
            "ac-3",
        ),
    ];
    for (file, info, cfg, want) in cases {
        assert_eq!(codec_name(&info, cfg), want, "{file}");
    }
}

#[test]
fn codec_name_catalog() {
    let dvh1 = MediaInfo {
        media_type: MediaType::Video,
        format: 0x31687664,
        codec_id: CodecId::HEVC,
        video: Some(Box::new(VideoInfo {
            dovi_profile: 5,
            dovi_level: 9,
            ..Default::default()
        })),
        ..Default::default()
    };
    let cases: Vec<(&str, MediaInfo, &str)> = vec![
        ("vp8", video_info(CodecId::VP8, 0, &[]), "vp8"),
        ("vp9", video_info(CodecId::VP9, 0x39307076, &[]), "vp9"),
        (
            "opus",
            audio_info(CodecId::Opus, 0x7375704f, 0, &[]),
            "opus",
        ),
        ("ec3", audio_info(CodecId::EAC3, 0x332d6365, 0, &[]), "ec-3"),
        (
            "flac",
            audio_info(CodecId::FLAC, 0x43614c66, 0, &[]),
            "fLaC",
        ),
        ("vorbis", audio_info(CodecId::Vorbis, 0, 0, &[]), "vorbis"),
        // mp4a without ASC bytes: bare object type id.
        (
            "mp3nodesc",
            audio_info(CodecId::MP3, 0x6134706d, 0x69, &[]),
            "mp4a.69",
        ),
        // Dolby Vision: decimal profile.level.
        ("dvh1", dvh1, "dvh1.05.09"),
        // AV1: av1C marker(1)=1 version(7)=1 profile(3)=0 level(5)=8
        // tier(1)=0 high(1)=1 twelve(1)=0 => av01.0.08M.10.
        (
            "av1",
            video_info(CodecId::AV1, 0x31307661, &[0x81, 0x08, 0x48]),
            "av01.0.08M.10",
        ),
    ];
    for (name, info, want) in cases {
        assert_eq!(codec_name(&info, None), want, "{name}");
    }
    assert_eq!(
        codec_name(&video_info(CodecId::AVC, 0x31637661, &[0x01]), None),
        "",
        "short avcC name, want empty"
    );
}

/// A test-only MSB-first bit writer for crafting SPS RBSPs.
#[derive(Default)]
struct BitWriter {
    buf: Vec<u8>,
    cur: u8,
    n: i32,
}

impl BitWriter {
    fn bit(&mut self, b: u64) {
        self.cur = (self.cur << 1) | (b & 1) as u8;
        self.n += 1;
        if self.n == 8 {
            self.buf.push(self.cur);
            self.cur = 0;
            self.n = 0;
        }
    }

    fn bits(&mut self, v: u64, n: i32) {
        let mut i = n - 1;
        while i >= 0 {
            self.bit((v >> i) & 1);
            i -= 1;
        }
    }

    fn ue(&mut self, v: u64) {
        let mut n = 0;
        let mut t = v + 1;
        while t > 1 {
            n += 1;
            t >>= 1;
        }
        for _ in 0..n {
            self.bit(0);
        }
        self.bit(1);
        self.bits(v + 1 - (1 << n), n);
    }

    fn flush_rbsp(mut self) -> Vec<u8> {
        self.bit(1); // rbsp_stop_one_bit
        while self.n != 0 {
            self.bit(0); // rbsp_alignment_zero_bit
        }
        self.buf
    }
}

fn bool_bit(b: bool) -> u64 {
    b as u64
}

/// Builds a minimal baseline-profile SPS RBSP with the given VUI colour
/// description (transfer byte); colour_present=false omits the VUI.
fn craft_avc_sps(transfer: u8, colour_present: bool) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.bits(66, 8); // profile_idc
    w.bits(0, 8); // constraints + reserved
    w.bits(30, 8); // level_idc
    w.ue(0); // sps_id
    w.ue(0); // log2_max_frame_num_minus4
    w.ue(0); // pic_order_cnt_type
    w.ue(0); // log2_max_pic_order_cnt_lsb_minus4
    w.ue(1); // num_ref_frames
    w.bit(0); // gaps flag
    w.ue(39); // pic_width_in_mbs_minus1 (640)
    w.ue(22); // pic_height_in_map_units_minus1 (360)
    w.bit(1); // frame_mbs_only_flag
    w.bit(1); // direct_8x8_inference_flag
    w.bit(0); // frame_cropping_flag
    w.bit(bool_bit(colour_present)); // vui_parameters_present_flag
    if colour_present {
        w.bit(0); // aspect_ratio_info_present_flag
        w.bit(0); // overscan_info_present_flag
        w.bit(1); // video_signal_type_present_flag
        w.bits(5, 3);
        w.bit(0);
        w.bit(1); // colour_description_present_flag
        w.bits(1, 8); // colour_primaries
        w.bits(transfer as u64, 8);
        w.bits(1, 8); // matrix_coefficients
        w.bit(0); // chroma_loc_info_present_flag
        w.bit(0); // timing_info_present_flag
        w.bit(0); // nal_hrd_parameters_present_flag
        w.bit(0); // vcl_hrd_parameters_present_flag
        w.bit(0); // pic_struct_present_flag
        w.bit(0); // bitstream_restriction_flag
    }
    w.flush_rbsp()
}

/// Builds a minimal HEVC SPS RBSP (max_sub_layers 0, no RPS, optional VUI
/// colour description).
fn craft_hevc_sps(transfer: u8, colour_present: bool) -> Vec<u8> {
    craft_hevc_sps_with(transfer, colour_present, 0, |w| {
        w.ue(0); // num_short_term_ref_pic_sets
    })
}

fn craft_hevc_sps_with(
    transfer: u8,
    colour_present: bool,
    bit_depth_luma_minus8: u64,
    short_term_sets: impl Fn(&mut BitWriter),
) -> Vec<u8> {
    let mut w = BitWriter::default();
    w.bits(0, 4); // sps_video_parameter_set_id
    w.bits(0, 3); // sps_max_sub_layers_minus1
    w.bit(1); // sps_temporal_id_nesting_flag
              // profile_tier_level(profilePresent, maxSubLayers 0)
    w.bits(0, 2);
    w.bit(0);
    w.bits(1, 5); // profile_idc
    w.bits(0x60000000, 32);
    w.bit(1); // progressive
    w.bit(0); // interlaced
    w.bit(0); // non_packed
    w.bit(1); // frame_only
    w.bits(0, 44); // constraint flags
    w.bits(120, 8); // level_idc
    w.ue(0); // sps_id
    w.ue(1); // chroma_format_idc
    w.ue(39);
    w.ue(22);
    w.bit(0); // conformance_window_flag
    w.ue(bit_depth_luma_minus8);
    w.ue(0); // bit_depth_chroma_minus8
    w.ue(0); // log2_max_pic_order_cnt_lsb_minus4
    w.bit(1); // sub_layer_ordering_info_present_flag
    w.ue(1);
    w.ue(0);
    w.ue(0);
    w.ue(0); // log2_min_luma_coding_block_size_minus3
    w.ue(0);
    w.ue(0);
    w.ue(0);
    w.ue(0);
    w.ue(0);
    w.bit(0); // scaling_list_enabled_flag
    w.bit(1); // amp_enabled_flag
    w.bit(1); // sao_enabled_flag
    w.bit(0); // pcm_enabled_flag
    short_term_sets(&mut w);
    w.bit(0); // long_term_ref_pics_present_flag
    w.bit(0); // temporal_mvp
    w.bit(1); // strong_intra_smoothing
    w.bit(bool_bit(colour_present)); // vui_parameters_present_flag
    if colour_present {
        w.bit(0);
        w.bit(0);
        w.bit(1);
        w.bits(5, 3);
        w.bit(0);
        w.bit(1);
        w.bits(1, 8);
        w.bits(transfer as u64, 8);
        w.bits(1, 8);
        w.bit(0); // chroma_loc_info_present_flag
        w.bit(0); // neutral_chroma_indication_flag
        w.bit(0); // field_seq_flag
        w.bit(0); // frame_field_info_present_flag
        w.bit(0); // default_display_window_flag
        w.bit(0); // vui_timing_info_present_flag
        w.bit(0); // bitstream_restriction_flag
    }
    w.bit(0); // sps_extension_present_flag
    w.flush_rbsp()
}

/// Packs SPS RBSPs into an avcC payload (NAL header re-added).
fn wrap_avcc(sps_units: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0x01, 0x42, 0xc0, 0x1e, 0xff, sps_units.len() as u8];
    for s in sps_units {
        let mut unit = vec![0x67];
        unit.extend_from_slice(s);
        out.push((unit.len() >> 8) as u8);
        out.push(unit.len() as u8);
        out.extend_from_slice(&unit);
    }
    out.extend_from_slice(&[0x01, 0x00, 0x04, 0x68, 0xce, 0x0f, 0xc8]);
    out
}

/// Packs SPS RBSPs into a minimal hvcC payload: a 22-byte Main-profile header
/// followed by one array of NAL type 33.
fn wrap_hvcc(sps_units: &[Vec<u8>]) -> Vec<u8> {
    let header: [u8; 22] = [
        0x01, // configurationVersion
        0x01, // profile_space 0, tier L, profile_idc 1
        0x60, 0x00, 0x00, 0x00, // general_profile_compatibility_flags
        0x90, // progressive_source + frame_only_constraint
        0x00, 0x00, 0x00, 0x00, 0x00, // constraint_indicator_flags (44 bits)
        0x78, // level_idc 120
        0xf0, 0x00, // reserved + min_spatial_segmentation_idc
        0xfc, // reserved + parallelismType
        0xfd, // reserved + chromaFormat 1
        0xf8, // reserved + luma bit depth 8
        0xf8, // reserved + chroma bit depth 8
        0x00, 0x00, // avgFrameRate
        0x03, // constant 0, layers 0, nested 0, nal_size 3 (+1 = 4)
    ];
    let mut out = header.to_vec();
    out.push(0x01); // num arrays
    out.push(0x21); // completeness + NAL type 33
    out.push(0x00);
    out.push(sps_units.len() as u8);
    for s in sps_units {
        let mut unit = vec![0x42, 0x01];
        unit.extend_from_slice(s);
        out.push((unit.len() >> 8) as u8);
        out.push(unit.len() as u8);
        out.extend_from_slice(&unit);
    }
    out
}

#[test]
fn transfer_characteristics_synthetic() {
    // AVC with VUI transfer_characteristics = 16 (BT.601).
    let avcc = wrap_avcc(&[craft_avc_sps(16, true)]);
    let tc = transfer_characteristics(CodecId::AVC, &avcc).expect("avc");
    assert_eq!(tc, 16, "avc transfer");
    // AVC without VUI colour description => 0.
    let tc = transfer_characteristics(CodecId::AVC, &wrap_avcc(&[craft_avc_sps(0, false)]))
        .expect("avc novui");
    assert_eq!(tc, 0, "avc novui transfer");
    // HEVC with VUI transfer_characteristics = 1 (BT.709).
    let hvcc = wrap_hvcc(&[craft_hevc_sps(1, true)]);
    let tc = transfer_characteristics(CodecId::HEVC, &hvcc).expect("hevc");
    assert_eq!(tc, 1, "hevc transfer");
    // HEVC without VUI => 0.
    let tc = transfer_characteristics(CodecId::HEVC, &wrap_hvcc(&[craft_hevc_sps(0, false)]))
        .expect("hevc novui");
    assert_eq!(tc, 0, "hevc novui transfer");
    // Non-AVC/HEVC codecs never parse.
    assert_eq!(transfer_characteristics(CodecId::VP9, &[]).expect("vp9"), 0);
}

#[test]
fn transfer_characteristics_real_bytes() {
    // Neither corpus file carries VUI colour descriptions, so both yield 0
    // (verified: the SPS RBSPs parse cleanly end to end).
    let tc = transfer_characteristics(CodecId::AVC, &must_decode_hex(REAL_AVCC)).expect("avc");
    assert_eq!(tc, 0, "avc transfer");
    let tc = transfer_characteristics(CodecId::HEVC, &must_decode_hex(REAL_HVCC)).expect("hevc");
    assert_eq!(tc, 0, "hevc transfer");
}

#[test]
fn flip_bits_and_hevc_space_letter() {
    // profile_space 1 => 'A' prefix (codec_config.c:395-398).
    let mut header = must_decode_hex(REAL_HVCC)[..22].to_vec();
    header[1] = 0x41; // profile_space 1, tier L, profile_idc 1
    let mut payload = header;
    payload.push(0x00);
    let cfg = parse_hvcc(&payload).expect("ParseHVCC");
    let info = video_info(CodecId::HEVC, 0x31637668, &payload);
    assert_eq!(
        codec_name(&info, Some(CodecCfg::Hvc(&cfg))),
        "hvc1.A1.6.L63.90"
    );
}

/// Regression test for a real hazard: the parsed NAL arrays used to live only
/// in a Go map, and map iteration order is randomised per iteration.
/// Concatenating them (Annex-B extra data, the TS path's inlined parameter
/// sets) therefore produced different bytes on every call - which would make
/// any byte-differential test flake and the output non-reproducible. The
/// reference walks the arrays in hvcC box order (hevc_parser.c), and so must
/// we.
#[test]
fn hvcc_nal_units_is_deterministic() {
    let cfg = parse_hvcc(&must_decode_hex(REAL_HVCC)).expect("ParseHVCC");
    assert!(
        !cfg.order.is_empty(),
        "ParseHVCC did not record the box order of the NAL arrays"
    );
    // Box order for this file is VPS(32), SPS(33), PPS(34) - ascending, as the
    // reference writes it.
    for i in 1..cfg.order.len() {
        assert!(
            cfg.order[i] > cfg.order[i - 1],
            "array order not preserved: {:?}",
            cfg.order
        );
    }

    let first = hvcc_nal_units(&cfg);
    for i in 0..64 {
        assert!(
            hvcc_nal_units(&cfg) == first,
            "HVCCNALUnits is not deterministic on call {i}"
        );
    }
    assert!(!first.is_empty(), "empty NAL unit stream");
    // Every unit must be start-code prefixed.
    assert!(
        first.starts_with(&[0x00, 0x00, 0x00, 0x01]),
        "missing Annex-B start code"
    );
}

/// Two arrays of the same type: each unit is written once.
#[test]
fn hvcc_arrays_of_one_type() {
    let mut data = wrap_hvcc(&[vec![1], vec![2]]);
    let array = data[23..].to_vec();
    data[22] = 3;
    data.extend([&array[..], &array[..]].concat());
    let cfg = parse_hvcc(&data).unwrap();
    let units = hvcc_nal_units(&cfg);
    let count = units.windows(4).filter(|w| w == &[0, 0, 0, 1]).count();
    assert_eq!(count, 6);
}

/// A set that is predicted from the one before has a flag for each picture of
/// it, not for each that it can have.
#[test]
fn hevc_predicted_reference_sets() {
    let sps = craft_hevc_sps_with(16, true, 0, |w| {
        w.ue(3);
        w.ue(2); // num_negative_pics
        w.ue(1); // num_positive_pics
        for delta in [0, 1, 0] {
            w.ue(delta);
            w.bit(1);
        }
        for pictures in [3, 4] {
            w.bit(1); // inter_ref_pic_set_prediction_flag
            w.bit(1); // delta_rps_sign
            w.ue(0); // abs_delta_rps_minus1
            for _ in 0..=pictures {
                w.bit(1); // used_by_curr_pic_flag
            }
        }
    });
    assert_eq!(hevc_parse_sps(&sps).unwrap().transfer_characteristics, 16);
}

#[test]
fn hevc_reference_sets_stay_in_their_limits() {
    // Each predicted set has a picture more than the one before.
    let growing = craft_hevc_sps_with(16, true, 0, |w| {
        w.ue(40);
        w.ue(0);
        w.ue(0);
        for pictures in 0..39 {
            w.bit(1);
            w.bit(0);
            w.ue(0);
            for _ in 0..=pictures {
                w.bit(1);
            }
        }
    });
    assert!(hevc_parse_sps(&growing).is_err());
    let far = craft_hevc_sps_with(16, true, 0, |w| {
        w.ue(1);
        w.ue(1);
        w.ue(0);
        w.ue(u32::MAX as u64 - 1);
        w.bit(1);
    });
    assert!(hevc_parse_sps(&far).is_ok());
    for (depth, ok) in [(8, true), (9, false), (u32::MAX as u64 - 1, false)] {
        let sps = craft_hevc_sps_with(16, true, depth, |w| w.ue(0));
        assert_eq!(hevc_parse_sps(&sps).is_ok(), ok);
    }
}

#[test]
fn bit_reader_numbers_have_32_bits() {
    let mut r = BitReader::new(&[0, 0, 0, 1, 0xff, 0xff, 0xff, 0xfe]);
    assert_eq!(r.get_ue(), u32::MAX - 1);
    assert!(!r.eof);
    let mut r = BitReader::new(&[0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xff]);
    assert_eq!(r.get_ue(), 0);
    assert!(r.eof);
    for (bits, want) in [(0x80, 0), (0x40, 1), (0x60, -1), (0x20, 2), (0x28, -2)] {
        assert_eq!(BitReader::new(&[bits]).get_se(), want);
    }
    // Every field after the end is empty, so a long skip takes no time.
    let mut r = BitReader::new(&[]);
    r.skip(i64::MAX);
    assert!(r.eof);
}
