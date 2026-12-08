use crate::{codec, media};

/// Fill missing DTS track parameters from the first core frame.
pub fn derive_dts(track: &mut media::Track, frame: &[u8]) {
    if track.media_info.codec_id != media::CodecId::DTS {
        return;
    }
    let Some(audio) = track.media_info.audio.as_mut() else {
        return;
    };
    let Ok(header) = codec::parse_dts_core_header(frame) else {
        return;
    };
    if audio.sample_rate == 0 {
        audio.sample_rate = header.sample_rate;
    }
    if audio.channels == 0 {
        audio.channels = header.channels;
    }
    if track.media_info.bitrate == 0 {
        track.media_info.bitrate = header.bit_rate;
    }
}

pub(super) fn derive_dts_in_window(track: &mut media::Track, window: &[u8], window_base: u64) {
    if track.media_info.codec_id != media::CodecId::DTS || track.frames.is_empty() {
        return;
    }
    let frame = &track.frames[0];
    if frame.offset < window_base {
        return;
    }
    let start = frame.offset - window_base;
    if start >= window.len() as u64 {
        return;
    }
    let end = start
        .wrapping_add(frame.size as u64)
        .min(window.len() as u64);
    let stored = &window[start as usize..end as usize];
    let packing = &track.media_info.packing;
    if let Ok(frame) = packing.unpack(stored, media::MAX_UNPACKED_FRAME) {
        derive_dts(track, &frame);
    }
}

/// A DTS core frame: 48 kHz, 2 channels, 768 kbit/s.
#[cfg(test)]
pub(crate) fn dts_test_frame() -> Vec<u8> {
    let mut out = vec![0; 1024];
    out[..4].copy_from_slice(&[0x7f, 0xfe, 0x80, 0x01]);
    let mut pos = 32;
    for (v, n) in [
        (0u32, 1),
        (31, 5),
        (0, 1),
        (15, 7),
        (1023, 14),
        (2, 6),
        (13, 4),
        (15, 5),
    ] {
        for i in (0..n).rev() {
            if v & (1 << i) != 0 {
                out[pos / 8] |= 1 << (7 - pos % 8);
            }
            pos += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    // TestDeriveDTSFromFirstFrame: derive absent values, preserve declared values,
    // and leave malformed frames unchanged.
    #[test]
    fn derive_from_first_frame() {
        let frame = dts_test_frame();
        let mut window = vec![0; 2048];
        window[100..100 + frame.len()].copy_from_slice(&frame);
        let track = |rate, channels, bitrate| media::Track {
            media_info: media::MediaInfo {
                codec_id: media::CodecId::DTS,
                media_type: media::MediaType::Audio,
                bitrate,
                audio: Some(Box::new(media::AudioInfo {
                    sample_rate: rate,
                    channels,
                    ..Default::default()
                })),
                ..Default::default()
            },
            frames: vec![media::Frame {
                offset: 100,
                size: frame.len() as u32,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut missing = track(0, 0, 0);
        derive_dts_in_window(&mut missing, &window, 0);
        assert_eq!(
            (
                missing.media_info.audio.as_ref().unwrap().sample_rate,
                missing.media_info.audio.as_ref().unwrap().channels,
                missing.media_info.bitrate
            ),
            (48000, 2, 768000)
        );
        let mut declared = track(44100, 1, 640000);
        derive_dts_in_window(&mut declared, &window, 0);
        assert_eq!(
            (
                declared.media_info.audio.as_ref().unwrap().sample_rate,
                declared.media_info.audio.as_ref().unwrap().channels,
                declared.media_info.bitrate
            ),
            (44100, 1, 640000)
        );
        let mut bad = track(32000, 1, 0);
        derive_dts_in_window(&mut bad, &vec![0; 2048], 0);
        assert_eq!(
            (
                bad.media_info.audio.unwrap().sample_rate,
                bad.media_info.bitrate
            ),
            (32000, 0)
        );
        // A packed track: the window holds the stored bytes.
        let mut packed = track(0, 0, 0);
        packed.media_info.packing = media::Packing::Zlib;
        let stored = crate::mkv::repack::zlib(&frame);
        packed.frames[0].size = stored.len() as u32;
        window[100..100 + stored.len()].copy_from_slice(&stored);
        derive_dts_in_window(&mut packed, &window, 0);
        assert_eq!(packed.media_info.audio, missing.media_info.audio);
    }
}

#[cfg(test)]
mod ffmpeg_test {
    use super::*;
    use std::process::Command;
    // TestDTSMKVFromFFmpeg. Missing ffmpeg/corpus skips; an encoding error fails.
    #[test]
    fn dts_mkv_from_ffmpeg() {
        // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
        // the shared child pool for the test's whole body.
        let _slot = crate::test_support::child_slot();
        // A real encoder: one at a time across the whole suite, so the machine is
        // never running several ffmpeg encodes beside everything else.
        let _encoder = crate::test_support::serial_slot("real-encoder");
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let root = std::env::var_os("VOD_TEST_CORPUS")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/files")
            });
        let src = root.join("avc_aac.mkv");
        if !src.exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("dts_av.mkv");
        let result = Command::new("ffmpeg")
            .args(["-hide_banner", "-v", "error", "-i"])
            .arg(src)
            .args([
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=12:sample_rate=48000",
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-c:v",
                "copy",
                "-c:a",
                "dca",
                "-strict",
                "-2",
                "-b:a",
                "768k",
                "-ac",
                "2",
                "-shortest",
            ])
            .arg(&out)
            .arg("-y")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "ffmpeg: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let data = std::fs::read(out).unwrap();
        let p = media::ParseParams {
            codecs_mask: u64::MAX,
            max_frame_count: 1 << 20,
            max_frames_size: 1 << 60,
            ..Default::default()
        };
        let md = super::super::frames::parse_all_impl(
            &data,
            &p,
            &super::super::reader::SourceTags::default(),
        )
        .unwrap();
        assert_ne!(md.duration, 0);
        let dts = md
            .tracks
            .iter()
            .find(|t| t.media_info.codec_id == media::CodecId::DTS)
            .unwrap();
        let info = &dts.media_info;
        assert_eq!(info.format, super::super::FORMAT_MP4_A);
        let audio = info.audio.as_ref().unwrap();
        assert_eq!(
            (audio.sample_rate, audio.channels, audio.object_type_id),
            (48000, 2, 0xa9)
        );
        assert_eq!(info.bitrate, 768000);
        assert!(!dts.frames.is_empty());
        let total = dts.frames.iter().map(|f| f.duration as u64).sum::<u64>();
        assert!((11500..=12500).contains(&total));
    }
}
