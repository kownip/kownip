//! Construction of ffmpeg arguments for transcoding.
use sha2::{Digest, Sha256};

use super::spec::{self, AudioSpec, Spec};

mod detect;
mod profile;
mod tonemap;
pub use detect::*;
pub use profile::*;
pub use tonemap::*;

#[derive(Clone, Debug, Default)]
pub struct Job {
    pub ffmpeg: String,
    pub input_url: String,
    pub start_segment: i64,
    /// Where the presentation starts in the source, in ms: the first video
    /// frame. Input seeking begins here, so output time 0 is that frame.
    pub source_start_ms: u64,
    /// The source's edit list cuts a track. ffmpeg then skips the edit's
    /// media_time of audio after every seek (the AAC decoder applies the
    /// demuxer's start skip to the first packet it reads), so the decoder is
    /// told to leave the skip to the output's own trimming.
    pub source_cut: bool,
    pub segment_ms: u64,
    pub video_pos: i64,
    pub audio_pos: i64,
    pub burn_pos: i64,
    pub src_width: i64,
    pub src_height: i64,
    pub spec: Spec,
    pub preset: String,
    pub threads: i64,
    pub output_base: String,
    pub fmp4: bool,
    pub encoder: Profile,
    pub tone_map: String,
}

fn add(argv: &mut Vec<String>, args: &[&str]) {
    argv.extend(args.iter().map(|s| (*s).to_owned()));
}

pub fn build(j: &Job) -> Vec<String> {
    let mut j = j.clone();
    let mut argv = Vec::new();
    add(
        &mut argv,
        &[
            &j.ffmpeg,
            "-hide_banner",
            "-nostdin",
            "-loglevel",
            "error",
            "-y",
        ],
    );
    if j.threads > 0 {
        add(&mut argv, &["-threads", &j.threads.to_string()]);
    }
    if j.burn_pos >= 0 {
        j.encoder.full = false;
    }
    argv.extend(j.encoder.init_args());
    argv.extend(tone_map_init(&j.tone_map));
    let start_ms = (j.start_segment as u64).wrapping_mul(j.segment_ms);
    if j.start_segment > 0 || j.source_start_ms > 0 {
        if j.source_cut {
            add(&mut argv, &["-flags2", "+skip_manual"]);
        }
        add(
            &mut argv,
            &["-ss", &secs(start_ms.wrapping_add(j.source_start_ms))],
        );
    }
    add(
        &mut argv,
        &[
            "-reconnect",
            "1",
            "-reconnect_on_network_error",
            "1",
            "-reconnect_delay_max",
            "5",
            "-i",
            &j.input_url,
        ],
    );
    let (_, h) = spec::output_size(j.src_width, j.src_height, j.spec.max_height);
    let downscale = h < j.src_height;
    let mut scale = format!("scale=w=-2:h={h}:flags=bicubic");
    if j.encoder.full && j.encoder.backend == BACKEND_VIDEOTOOLBOX {
        scale = format!("scale_vt=w=-2:h={h}");
    }
    let burn = j.burn_pos >= 0;
    let mut px = j.encoder.pixel_filter().to_string();
    let mut tm = j.tone_map.as_str();
    if burn && tone_map_hardware_output(tm) {
        tm = TONE_MAP_NONE;
    }
    let hdr = tone_map_chain(tm);
    if tm != TONE_MAP_NONE && tone_map_hardware_output(tm) {
        px.clear();
    }
    if burn {
        if !hdr.is_empty() {
            px = format!("{hdr},{px}");
        }
        let mut fc = format!(
            "[0:{}][0:{}]overlay=eof_action=pass[ov];[ov]",
            j.video_pos, j.burn_pos
        );
        if downscale {
            fc.push_str(&format!("{scale},"));
        }
        fc.push_str(&format!("{px}[v]"));
        add(&mut argv, &["-filter_complex", &fc, "-map", "[v]"]);
    } else {
        let mut parts = Vec::new();
        if downscale {
            parts.push(scale.as_str());
        }
        if !hdr.is_empty() {
            parts.push(hdr);
        }
        if !px.is_empty() {
            parts.push(px.as_str());
        }
        add(&mut argv, &["-map", &format!("0:{}", j.video_pos)]);
        if !parts.is_empty() {
            add(&mut argv, &["-vf", &parts.join(",")]);
        }
    }
    if j.audio_pos >= 0 {
        add(&mut argv, &["-map", &format!("0:{}", j.audio_pos)]);
    }
    let bitrate = if j.spec.max_bitrate_bps == 0 {
        spec::default_bitrate(h)
    } else {
        j.spec.max_bitrate_bps
    };
    let seg = secs(j.segment_ms);
    argv.extend(
        j.encoder
            .encoder_args(&j.preset, spec::level(h), bitrate, &seg),
    );
    if j.audio_pos >= 0 {
        add(&mut argv, &["-c:a", "aac", "-ac", "2", "-b:a", "160k"]);
    }
    add(
        &mut argv,
        &[
            "-output_ts_offset",
            &secs(start_ms.wrapping_add(spec::BASE_OFFSET_MS as u64)),
            "-muxdelay",
            "0",
            "-muxpreload",
            "0",
            "-f",
            "hls",
            "-hls_time",
            &seg,
            "-hls_list_size",
            "0",
            "-hls_playlist_type",
            "event",
        ],
    );
    let ext = if j.fmp4 {
        add(
            &mut argv,
            &[
                "-hls_segment_type",
                "fmp4",
                "-hls_fmp4_init_filename",
                "init.mp4",
                "-hls_segment_options",
                "movflags=+frag_discont+negative_cts_offsets",
            ],
        );
        ".m4s"
    } else {
        add(&mut argv, &["-hls_segment_type", "mpegts"]);
        ".ts"
    };
    add(
        &mut argv,
        &[
            "-method",
            "PUT",
            "-http_persistent",
            "1",
            "-start_number",
            &j.start_segment.to_string(),
            "-hls_segment_filename",
            &format!("{}/seg-%d{ext}", j.output_base),
            &format!("{}/ffmpeg.m3u8", j.output_base),
        ],
    );
    argv
}

pub fn fingerprint(j: &Job) -> String {
    let mut j = j.clone();
    j.start_segment = 0;
    j.input_url = "in".into();
    j.output_base = "out".into();
    j.ffmpeg = "ffmpeg".into();
    hash_argv(build(&j))
}

fn hash_argv(argv: Vec<String>) -> String {
    let mut hash = Sha256::new();
    for arg in argv {
        hash.update(arg.as_bytes());
        hash.update([0]);
    }
    format!("{:x}", hash.finalize())
}

#[derive(Clone, Debug, Default)]
pub struct AudioJob {
    pub ffmpeg: String,
    pub input_url: String,
    pub start_segment: i64,
    /// Where the presentation starts in the source, in ms: the first video
    /// frame. Input seeking begins here, so output time 0 is that frame.
    pub source_start_ms: u64,
    /// The source's edit list cuts a track. ffmpeg then skips the edit's
    /// media_time of audio after every seek (the AAC decoder applies the
    /// demuxer's start skip to the first packet it reads), so the decoder is
    /// told to leave the skip to the output's own trimming.
    pub source_cut: bool,
    pub segment_ms: u64,
    pub audio_pos: i64,
    pub spec: AudioSpec,
    pub threads: i64,
    pub output_base: String,
}

fn secs(ms: u64) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

pub fn build_audio(j: &AudioJob) -> Vec<String> {
    let mut argv: Vec<String> = [
        j.ffmpeg.as_str(),
        "-hide_banner",
        "-nostdin",
        "-loglevel",
        "error",
        "-y",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    if j.threads > 0 {
        argv.extend(["-threads".into(), j.threads.to_string()]);
    }
    let start_ms = (j.start_segment as u64).wrapping_mul(j.segment_ms);
    if j.start_segment > 0 || j.source_start_ms > 0 {
        if j.source_cut {
            argv.extend(["-flags2".into(), "+skip_manual".into()]);
        }
        argv.extend(["-ss".into(), secs(start_ms.wrapping_add(j.source_start_ms))]);
    }
    argv.extend([
        "-reconnect".into(),
        "1".into(),
        "-reconnect_on_network_error".into(),
        "1".into(),
        "-reconnect_delay_max".into(),
        "5".into(),
        "-i".into(),
        j.input_url.clone(),
        "-map".into(),
        format!("0:{}", j.audio_pos),
        "-vn".into(),
        "-sn".into(),
        "-dn".into(),
        "-c:a".into(),
        j.spec.codec.clone(),
        "-ac".into(),
        j.spec.channels.to_string(),
        "-b:a".into(),
        j.spec.bitrate_bps.to_string(),
        "-output_ts_offset".into(),
        secs(start_ms),
        "-f".into(),
        "hls".into(),
        "-hls_time".into(),
        secs(j.segment_ms),
        "-hls_list_size".into(),
        "0".into(),
        "-hls_playlist_type".into(),
        "event".into(),
        "-hls_segment_type".into(),
        "fmp4".into(),
        "-hls_fmp4_init_filename".into(),
        "init.mp4".into(),
        "-hls_segment_options".into(),
        "movflags=+frag_discont+negative_cts_offsets".into(),
        "-method".into(),
        "PUT".into(),
        "-http_persistent".into(),
        "1".into(),
        "-start_number".into(),
        j.start_segment.to_string(),
        "-hls_segment_filename".into(),
        format!("{}/seg-%d.m4s", j.output_base),
        format!("{}/ffmpeg.m3u8", j.output_base),
    ]);
    argv
}

pub fn fingerprint_audio(j: &AudioJob) -> String {
    let mut j = j.clone();
    j.start_segment = 0;
    j.input_url = "in".into();
    j.output_base = "out".into();
    j.ffmpeg = "ffmpeg".into();
    hash_argv(build_audio(&j))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> AudioJob {
        AudioJob {
            ffmpeg: "ffmpeg".into(),
            input_url: "<IN>".into(),
            start_segment: 0,
            segment_ms: 6000,
            audio_pos: 1,
            spec: AudioSpec {
                codec: "aac".into(),
                channels: 6,
                bitrate_bps: 384_000,
            },
            output_base: "<OUT>".into(),
            ..Default::default()
        }
    }

    #[test]
    fn build_audio_golden() {
        let mut j = job();
        let tail = "-f hls -hls_time 6.000 -hls_list_size 0 -hls_playlist_type event -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_options movflags=+frag_discont+negative_cts_offsets -method PUT -http_persistent 1";
        assert_eq!(build_audio(&j).join(" "), format!("ffmpeg -hide_banner -nostdin -loglevel error -y -reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> -map 0:1 -vn -sn -dn -c:a aac -ac 6 -b:a 384000 -output_ts_offset 0.000 {tail} -start_number 0 -hls_segment_filename <OUT>/seg-%d.m4s <OUT>/ffmpeg.m3u8"));
        j.start_segment = 3;
        j.audio_pos = 2;
        j.threads = 2;
        j.spec.codec = "eac3".into();
        j.spec.bitrate_bps = 640_000;
        assert_eq!(build_audio(&j).join(" "), format!("ffmpeg -hide_banner -nostdin -loglevel error -y -threads 2 -ss 18.000 -reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> -map 0:2 -vn -sn -dn -c:a eac3 -ac 6 -b:a 640000 -output_ts_offset 18.000 {tail} -start_number 3 -hls_segment_filename <OUT>/seg-%d.m4s <OUT>/ffmpeg.m3u8"));
    }

    #[test]
    fn audio_seeks_to_the_presentation_start() {
        let mut j = job();
        j.source_start_ms = 5080;
        let a = build_audio(&j).join(" ");
        assert!(a.contains("-ss 5.080 -reconnect"), "{a}");
        assert!(a.contains("-output_ts_offset 0.000"), "{a}");
        j.start_segment = 2;
        let a = build_audio(&j).join(" ");
        assert!(a.contains("-ss 17.080 -reconnect"), "{a}");
        assert!(a.contains("-output_ts_offset 12.000"), "{a}");
    }

    #[test]
    fn audio_has_no_video_path() {
        let argv = build_audio(&job()).join(" ");
        for banned in ["libx264", "-vf", "-filter_complex", "-force_key_frames"] {
            assert!(!argv.contains(banned));
        }
    }

    #[test]
    fn audio_fingerprint() {
        let base = job();
        let want = fingerprint_audio(&base);
        let mut moved = base.clone();
        moved.start_segment = 7;
        moved.input_url = "x".into();
        moved.output_base = "y".into();
        moved.ffmpeg = "other".into();
        assert_eq!(fingerprint_audio(&moved), want);
        for field in 0..5 {
            let mut j = base.clone();
            match field {
                0 => j.spec.codec = "eac3".into(),
                1 => j.spec.channels = 2,
                2 => j.spec.bitrate_bps = 192_000,
                3 => j.audio_pos = 2,
                _ => j.segment_ms = 4000,
            }
            assert_ne!(fingerprint_audio(&j), want);
        }
    }
}

#[cfg(test)]
mod video_tests {
    use super::*;

    fn job() -> Job {
        Job {
            ffmpeg: "ffmpeg".into(),
            input_url: "<IN>".into(),
            segment_ms: 4000,
            video_pos: 0,
            audio_pos: 1,
            burn_pos: -1,
            src_width: 1280,
            src_height: 720,
            spec: Spec {
                video_codec: "h264".into(),
                ..Default::default()
            },
            preset: "veryfast".into(),
            output_base: "<OUT>".into(),
            ..Default::default()
        }
    }
    #[test]
    fn software_golden_and_fmp4() {
        let mut j = job();
        let head = "ffmpeg -hide_banner -nostdin -loglevel error -y -reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> -map 0:0 -vf format=yuv420p -map 0:1 -c:v libx264 -preset veryfast -profile:v high -level:v 4.1 -crf 21 -maxrate 4000000 -bufsize 8000000 -sc_threshold 0 -bf 0 -force_key_frames expr:gte(t,n_forced*4.000) -c:a aac -ac 2 -b:a 160k -output_ts_offset 10.000 -muxdelay 0 -muxpreload 0 -f hls -hls_time 4.000 -hls_list_size 0 -hls_playlist_type event";
        assert_eq!(build(&j).join(" "), format!("{head} -hls_segment_type mpegts -method PUT -http_persistent 1 -start_number 0 -hls_segment_filename <OUT>/seg-%d.ts <OUT>/ffmpeg.m3u8"));
        j.fmp4 = true;
        assert_eq!(build(&j).join(" "), format!("{head} -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_options movflags=+frag_discont+negative_cts_offsets -method PUT -http_persistent 1 -start_number 0 -hls_segment_filename <OUT>/seg-%d.m4s <OUT>/ffmpeg.m3u8"));
    }
    #[test]
    fn backend_golden_matrix() {
        let cases = [
            (BACKEND_VIDEOTOOLBOX, "h264", false, false, "", "", "format=yuv420p", "-c:v h264_videotoolbox -profile:v high -level:v 4.1 -q:v 65 -allow_sw 0 -bf 0"),
            (BACKEND_VIDEOTOOLBOX, "hevc", false, false, "", "", "format=yuv420p", "-c:v hevc_videotoolbox -q:v 65 -allow_sw 0 -bf 0 -tag:v hvc1"),
            (BACKEND_QSV, "h264", false, false, "", "-init_hw_device vaapi=va:/dev/dri/renderD128 -init_hw_device qsv=hw@va -filter_hw_device hw ", "format=nv12,hwupload=extra_hw_frames=64", "-c:v h264_qsv -profile:v high -level:v 4.1 -global_quality 23 -maxrate 4000000 -bufsize 8000000 -forced_idr 1 -bf 0"),
            (BACKEND_QSV, "hevc", false, false, "", "-init_hw_device vaapi=va:/dev/dri/renderD128 -init_hw_device qsv=hw@va -filter_hw_device hw ", "format=nv12,hwupload=extra_hw_frames=64", "-c:v hevc_qsv -global_quality 23 -maxrate 4000000 -bufsize 8000000 -forced_idr 1 -bf 0 -tag:v hvc1"),
            (BACKEND_QSV, "av1", false, false, "", "-init_hw_device vaapi=va:/dev/dri/renderD128 -init_hw_device qsv=hw@va -filter_hw_device hw ", "format=nv12,hwupload=extra_hw_frames=64", "-c:v av1_qsv -global_quality 23 -maxrate 4000000 -bufsize 8000000 -forced_idr 1 -bf 0"),
            (BACKEND_QSV, "h264", true, false, "", "-init_hw_device d3d11va=d3d -init_hw_device qsv=hw@d3d -filter_hw_device hw ", "format=nv12,hwupload=extra_hw_frames=64", "-c:v h264_qsv -profile:v high -level:v 4.1 -global_quality 23 -maxrate 4000000 -bufsize 8000000 -forced_idr 1 -bf 0"),
            (BACKEND_VAAPI, "h264", false, false, "", "-init_hw_device vaapi=hw:/dev/dri/renderD128 -filter_hw_device hw ", "format=nv12,hwupload", "-c:v h264_vaapi -profile:v high -level:v 4.1 -rc_mode CQP -global_quality 23 -bf 0"),
            (BACKEND_VAAPI, "hevc", false, false, "", "-init_hw_device vaapi=hw:/dev/dri/renderD128 -filter_hw_device hw ", "format=nv12,hwupload", "-c:v hevc_vaapi -rc_mode CQP -global_quality 23 -bf 0 -tag:v hvc1"),
            (BACKEND_VAAPI, "av1", false, false, "", "-init_hw_device vaapi=hw:/dev/dri/renderD128 -filter_hw_device hw ", "format=nv12,hwupload", "-c:v av1_vaapi -rc_mode CQP -global_quality 23 -bf 0"),
            (BACKEND_VAAPI, "h264", false, true, "/dev/dri/renderD129", "-init_hw_device vaapi=hw:/dev/dri/renderD129 -filter_hw_device hw ", "format=nv12,hwupload", "-c:v h264_vaapi -profile:v high -level:v 4.1 -rc_mode VBR -b:v 4000000 -maxrate 4000000 -bf 0"),
            (BACKEND_NVENC, "h264", false, false, "", "", "format=yuv420p", "-c:v h264_nvenc -profile:v high -rc vbr -cq 23 -b:v 0 -maxrate 4000000 -bufsize 8000000 -forced-idr 1 -bf 0"),
            (BACKEND_NVENC, "hevc", false, false, "", "", "format=yuv420p", "-c:v hevc_nvenc -rc vbr -cq 23 -b:v 0 -maxrate 4000000 -bufsize 8000000 -forced-idr 1 -bf 0 -tag:v hvc1"),
            (BACKEND_NVENC, "av1", false, false, "", "", "format=yuv420p", "-c:v av1_nvenc -rc vbr -cq 23 -b:v 0 -maxrate 4000000 -bufsize 8000000 -forced-idr 1 -bf 0"),
            (BACKEND_AMF, "h264", false, false, "", "", "format=yuv420p", "-c:v h264_amf -profile:v high -level:v 4.1 -rc qvbr -qvbr_quality_level 23 -maxrate 4000000 -bf 0"),
            (BACKEND_AMF, "hevc", false, false, "", "", "format=yuv420p", "-c:v hevc_amf -rc qvbr -qvbr_quality_level 23 -maxrate 4000000 -bf 0 -tag:v hvc1"),
            (BACKEND_AMF, "av1", false, false, "", "", "format=yuv420p", "-c:v av1_amf -rc qvbr -qvbr_quality_level 23 -maxrate 4000000 -bf 0"),
            (BACKEND_RKMPP, "h264", false, false, "", "", "format=yuv420p", "-c:v h264_rkmpp -profile:v high -level:v 4.1 -b:v 4000000 -maxrate 4000000 -bufsize 8000000"),
            (BACKEND_RKMPP, "hevc", false, false, "", "", "format=yuv420p", "-c:v hevc_rkmpp -b:v 4000000 -maxrate 4000000 -bufsize 8000000"),
            (BACKEND_V4L2M2M, "h264", false, false, "", "", "format=yuv420p", "-c:v h264_v4l2m2m -profile:v high -level:v 4.1 -b:v 4000000 -maxrate 4000000 -bufsize 8000000"),
        ];
        for (backend, codec, windows, amd, device, init, vf, enc) in cases {
            let mut j = job();
            j.encoder = Profile {
                backend: backend.into(),
                codec: codec.into(),
                windows,
                amd,
                device: device.into(),
                ..Default::default()
            };
            let want = format!("ffmpeg -hide_banner -nostdin -loglevel error -y {init}-reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> -map 0:0 -vf {vf} -map 0:1 {enc} -g 100000 -force_key_frames expr:gte(t,n_forced*4.000) -c:a aac -ac 2 -b:a 160k -output_ts_offset 10.000 -muxdelay 0 -muxpreload 0 -f hls -hls_time 4.000 -hls_list_size 0 -hls_playlist_type event -hls_segment_type mpegts -method PUT -http_persistent 1 -start_number 0 -hls_segment_filename <OUT>/seg-%d.ts <OUT>/ffmpeg.m3u8");
            assert_eq!(build(&j).join(" "), want, "{backend} {codec}");
        }
    }
    #[test]
    fn full_device_tonemap_and_burn() {
        let mut j = job();
        j.src_width = 3840;
        j.src_height = 2160;
        j.spec.max_height = 1080;
        j.audio_pos = -1;
        j.encoder.backend = BACKEND_VIDEOTOOLBOX.into();
        j.encoder.full = true;
        j.tone_map = TONE_MAP_VT.into();
        let argv = build(&j).join(" ");
        assert!(argv.contains(
            "-vf scale_vt=w=-2:h=1080,tonemap_videotoolbox=format=nv12:p=bt709:t=bt709:m=bt709"
        ));
        j.burn_pos = 3;
        let argv = build(&j).join(" ");
        assert!(argv.contains(
            "overlay=eof_action=pass[ov];[ov]scale=w=-2:h=1080:flags=bicubic,format=yuv420p[v]"
        ));
        assert!(!argv.contains("tonemap_videotoolbox"));
    }
    #[test]
    fn video_fingerprint_tracks_settings() {
        let base = job();
        let expected = fingerprint(&base);
        let mut moved = base.clone();
        moved.start_segment = 7;
        moved.input_url = "other".into();
        moved.output_base = "elsewhere".into();
        moved.ffmpeg = "path".into();
        assert_eq!(fingerprint(&moved), expected);
        for field in 0..8 {
            let mut j = base.clone();
            match field {
                0 => j.preset = "medium".into(),
                1 => j.spec.max_height = 480,
                2 => j.spec.max_bitrate_bps = 1_000_000,
                3 => j.threads = 4,
                4 => j.fmp4 = true,
                5 => j.audio_pos = -1,
                6 => j.burn_pos = 2,
                _ => {
                    j.src_width = 1920;
                    j.src_height = 1080;
                }
            }
            assert_ne!(fingerprint(&j), expected, "{field}");
        }
    }
}

#[cfg(test)]
mod video_more_tests {
    use super::*;
    fn job() -> Job {
        Job {
            ffmpeg: "ffmpeg".into(),
            input_url: "<IN>".into(),
            segment_ms: 4000,
            video_pos: 0,
            audio_pos: 1,
            burn_pos: -1,
            src_width: 1920,
            src_height: 1080,
            spec: Spec {
                video_codec: "h264".into(),
                ..Default::default()
            },
            preset: "veryfast".into(),
            output_base: "<OUT>".into(),
            ..Default::default()
        }
    }
    fn expected(
        prefix: &str,
        mapping: &str,
        preset: &str,
        level: &str,
        rate: &str,
        buf: &str,
        seg: &str,
        audio: &str,
        offset: &str,
        start: &str,
        fmp4: bool,
    ) -> String {
        let mux = if fmp4 {
            "-hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_options movflags=+frag_discont+negative_cts_offsets"
        } else {
            "-hls_segment_type mpegts"
        };
        let ext = if fmp4 { "m4s" } else { "ts" };
        format!("ffmpeg -hide_banner -nostdin -loglevel error -y {prefix}-reconnect 1 -reconnect_on_network_error 1 -reconnect_delay_max 5 -i <IN> {mapping} -c:v libx264 -preset {preset} -profile:v high -level:v {level} -crf 21 -maxrate {rate} -bufsize {buf} -sc_threshold 0 -bf 0 -force_key_frames expr:gte(t,n_forced*{seg}) {audio}-output_ts_offset {offset} -muxdelay 0 -muxpreload 0 -f hls -hls_time {seg} -hls_list_size 0 -hls_playlist_type event {mux} -method PUT -http_persistent 1 -start_number {start} -hls_segment_filename <OUT>/seg-%d.{ext} <OUT>/ffmpeg.m3u8")
    }
    #[test]
    fn video_seeks_to_the_presentation_start_and_has_no_b_frames() {
        let mut j = job();
        j.source_start_ms = 5080;
        let a = build(&j).join(" ");
        assert!(a.contains("-ss 5.080 -reconnect"), "{a}");
        assert!(a.contains("-bf 0"), "{a}");
        j.start_segment = 1;
        let a = build(&j).join(" ");
        assert!(a.contains("-ss 9.080 -reconnect"), "{a}");
        j.source_start_ms = 0;
        j.start_segment = 0;
        assert!(!build(&j).contains(&"-ss".to_string()));
    }
    #[test]
    fn a_cut_source_keeps_the_decoder_from_skipping_audio_after_the_seek() {
        let mut j = job();
        j.source_start_ms = 480;
        assert!(!build(&j).join(" ").contains("skip_manual"));
        j.source_cut = true;
        let a = build(&j).join(" ");
        assert!(
            a.contains("-flags2 +skip_manual -ss 0.480 -reconnect"),
            "{a}"
        );
        // No seek, no flag.
        j.source_start_ms = 0;
        assert!(!build(&j).join(" ").contains("skip_manual"));
    }
    #[test]
    fn software_restart_geometry_and_burn_goldens() {
        let a = "-c:a aac -ac 2 -b:a 160k ";
        for fmp4 in [false, true] {
            let mut j = job();
            j.fmp4 = fmp4;
            j.start_segment = 1;
            j.threads = 4;
            j.spec.max_height = 720;
            j.spec.max_bitrate_bps = 3_000_000;
            assert_eq!(
                build(&j).join(" "),
                expected(
                    "-threads 4 -ss 4.000 ",
                    "-map 0:0 -vf scale=w=-2:h=720:flags=bicubic,format=yuv420p -map 0:1",
                    "veryfast",
                    "4.1",
                    "3000000",
                    "6000000",
                    "4.000",
                    a,
                    "14.000",
                    "1",
                    fmp4
                )
            );
            j.start_segment = 0;
            j.threads = 0;
            j.spec.max_bitrate_bps = 0;
            j.audio_pos = -1;
            j.burn_pos = 3;
            assert_eq!(build(&j).join(" "), expected("", "-filter_complex [0:0][0:3]overlay=eof_action=pass[ov];[ov]scale=w=-2:h=720:flags=bicubic,format=yuv420p[v] -map [v]", "veryfast", "4.1", "4000000", "8000000", "4.000", "", "10.000", "0", fmp4));
            j.src_width = 3840;
            j.src_height = 2160;
            j.spec.max_height = 0;
            j.start_segment = 2;
            j.segment_ms = 2000;
            j.burn_pos = 2;
            j.audio_pos = 1;
            j.preset = "medium".into();
            assert_eq!(build(&j).join(" "), expected("-ss 4.000 ", "-filter_complex [0:0][0:2]overlay=eof_action=pass[ov];[ov]format=yuv420p[v] -map [v] -map 0:1", "medium", "5.1", "20000000", "40000000", "2.000", a, "14.000", "2", fmp4));
        }
        let mut j = job();
        j.video_pos = 2;
        j.audio_pos = -1;
        j.src_width = 720;
        j.src_height = 480;
        assert_eq!(
            build(&j).join(" "),
            expected(
                "",
                "-map 0:2 -vf format=yuv420p",
                "veryfast",
                "4.1",
                "1500000",
                "3000000",
                "4.000",
                "",
                "10.000",
                "0",
                false
            )
        );
        j = job();
        j.start_segment = 1;
        j.segment_ms = 2500;
        j.spec.max_height = 1080;
        assert_eq!(
            build(&j).join(" "),
            expected(
                "-ss 2.500 ",
                "-map 0:0 -vf format=yuv420p -map 0:1",
                "veryfast",
                "4.1",
                "8000000",
                "16000000",
                "2.500",
                a,
                "12.500",
                "1",
                false
            )
        );
    }
    #[test]
    fn tone_map_chains() {
        let scale = "scale=w=-2:h=1080:flags=bicubic";
        let cases = [
            (TONE_MAP_ZSCALE, "", false, format!("{scale},zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=mobius:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p,format=yuv420p")),
            (TONE_MAP_PLACEBO, BACKEND_NVENC, false, format!("{scale},libplacebo=tonemapping=bt.2390:colorspace=bt709:color_primaries=bt709:color_trc=bt709:format=yuv420p,format=yuv420p")),
            (TONE_MAP_VAAPI, BACKEND_VAAPI, false, format!("{scale},format=p010le,hwupload,tonemap_vaapi=format=nv12:p=bt709:t=bt709:m=bt709")),
            (TONE_MAP_QSV, BACKEND_QSV, false, format!("{scale},format=p010le,hwupload=extra_hw_frames=64,vpp_qsv=tonemap=1:format=nv12")),
            (TONE_MAP_OPENCL, BACKEND_VAAPI, false, format!("{scale},format=p010le,hwupload,tonemap_opencl=tonemap=bt2390:format=nv12:p=bt709:t=bt709:m=bt709,hwdownload,format=nv12,format=nv12,hwupload")),
            (TONE_MAP_VT, BACKEND_VIDEOTOOLBOX, true, "scale_vt=w=-2:h=1080,tonemap_videotoolbox=format=nv12:p=bt709:t=bt709:m=bt709".into()),
        ];
        for (tm, backend, full, want) in cases {
            let mut j = job();
            j.audio_pos = -1;
            j.src_width = 3840;
            j.src_height = 2160;
            j.spec.max_height = 1080;
            j.tone_map = tm.into();
            j.encoder.backend = backend.into();
            j.encoder.full = full;
            let argv = build(&j);
            let idx = argv.iter().position(|s| s == "-vf").unwrap();
            assert_eq!(argv[idx + 1], want, "{tm}");
        }
        let filters = ["zscale", "tonemap", "tonemap_vaapi"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert!(tone_map_available(TONE_MAP_ZSCALE, &filters));
        assert!(tone_map_available(TONE_MAP_VAAPI, &filters));
        assert!(!tone_map_available(TONE_MAP_QSV, &filters));
        assert!(!tone_map_available(TONE_MAP_NONE, &filters));
        assert!(tone_map_fits(TONE_MAP_VAAPI, BACKEND_VAAPI));
        assert!(!tone_map_fits(TONE_MAP_VAAPI, BACKEND_QSV));
        assert!(tone_map_fits(TONE_MAP_ZSCALE, BACKEND_NVENC));
        assert!(tone_map_needs_full(TONE_MAP_VT));
        assert!(!tone_map_needs_full(TONE_MAP_ZSCALE));
    }
}

#[cfg(test)]
mod backend_behavior_tests {
    use super::*;
    #[test]
    fn supported_matrix() {
        for (b, codecs) in [
            (BACKEND_VIDEOTOOLBOX, "h264 hevc"),
            (BACKEND_QSV, "h264 hevc av1"),
            (BACKEND_VAAPI, "h264 hevc av1"),
            (BACKEND_NVENC, "h264 hevc av1"),
            (BACKEND_AMF, "h264 hevc av1"),
            (BACKEND_RKMPP, "h264 hevc"),
            (BACKEND_V4L2M2M, "h264"),
        ] {
            assert!(known(b));
            for c in [CODEC_H264, CODEC_HEVC, CODEC_AV1] {
                assert_eq!(
                    supported(b, c),
                    codecs.split_whitespace().any(|x| x == c),
                    "{b} {c}"
                );
            }
        }
        assert!(known(BACKEND_SOFTWARE));
        assert!(!known("nope"));
        assert!(!Profile::default().hardware());
    }
    #[test]
    fn probe_device_and_upload() {
        let p = ProbeJob {
            ffmpeg: "ffmpeg".into(),
            segment_ms: 4000,
            segments: 3,
            encoder: Profile {
                backend: BACKEND_VAAPI.into(),
                ..Default::default()
            },
            out_dir: "/tmp/p".into(),
        };
        let got = probe_args(&p).join(" ");
        for s in [
            "-init_hw_device vaapi=hw:/dev/dri/renderD128 -filter_hw_device hw -f lavfi",
            "-vf format=nv12,hwupload",
            "-c:v h264_vaapi",
        ] {
            assert!(got.contains(s), "{s}");
        }
    }
    #[test]
    fn seconds_format() {
        for (ms, want) in [
            (0, "0.000"),
            (500, "0.500"),
            (2500, "2.500"),
            (4000, "4.000"),
            (61234, "61.234"),
        ] {
            assert_eq!(secs(ms), want);
        }
    }
}

#[cfg(test)]
mod smoke_tests {
    //! Port of `TestSmokeAudioRendition`: runs the real ffmpeg with
    //! `build_audio`'s argv against a loopback upload server and checks what
    //! the session depends on — init first, the same init for a run started at
    //! K, segments on the fixed grid and AAC with the channels asked for.
    use super::*;
    use crate::gotime::Time;
    use crate::source::File;
    use crate::transcode::loopback::{Server, UploadFunc};
    use std::collections::BTreeMap;
    use std::io::Write;
    use std::path::Path;
    use std::process::Command;
    use std::sync::Arc;

    fn find_bin(name: &str) -> Option<String> {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|p| p.is_file())
            .map(|p| p.to_string_lossy().into_owned())
    }

    struct BytesFile(Vec<u8>);
    impl File for BytesFile {
        fn read_at(&self, buf: &mut [u8], off: i64) -> (usize, Option<crate::error::Error>) {
            if off < 0 || off as usize >= self.0.len() {
                return (0, Some(crate::error::EOF.clone()));
            }
            let n = buf.len().min(self.0.len() - off as usize);
            buf[..n].copy_from_slice(&self.0[off as usize..off as usize + n]);
            if n < buf.len() {
                return (n, Some(crate::error::EOF.clone()));
            }
            (n, None)
        }
        fn close(&self) -> crate::error::Result<()> {
            Ok(())
        }
        fn size(&self) -> i64 {
            self.0.len() as i64
        }
        fn mod_time(&self) -> Time {
            Time::zero()
        }
        fn version(&self) -> String {
            self.0.len().to_string()
        }
    }

    fn probe_start(ffprobe: &str, path: &Path) -> (String, String, f64) {
        let out = Command::new(ffprobe)
            .args([
                "-v",
                "error",
                "-select_streams",
                "a:0",
                "-show_entries",
                "stream=codec_name,channels,start_time",
                "-of",
                "csv=p=0",
            ])
            .arg(path)
            .output()
            .unwrap();
        assert!(out.status.success(), "ffprobe start");
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let fields: Vec<&str> = text.split(',').collect();
        assert_eq!(fields.len(), 3, "ffprobe = {text:?}");
        (
            fields[0].into(),
            fields[1].into(),
            fields[2].parse().unwrap(),
        )
    }

    #[test]
    fn smoke_audio_rendition() {
        let _slot = crate::test_support::child_slot();
        let _encoder = crate::test_support::serial_slot("real-encoder");
        let Some(ffmpeg) = find_bin("ffmpeg") else {
            return;
        };
        let Some(ffprobe) = find_bin("ffprobe") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.mkv");
        let gen = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000",
                "-t",
                "20",
                "-c:v",
                "libx264",
                "-c:a",
                "ac3",
                "-ac",
                "6",
            ])
            .arg(&src)
            .output()
            .unwrap();
        assert!(
            gen.status.success(),
            "generate source: {}",
            String::from_utf8_lossy(&gen.stderr)
        );
        let data = std::fs::read(&src).unwrap();
        let input = Server::new().unwrap();

        const SEG_MS: u64 = 6000;
        let mut inits: Vec<Vec<u8>> = Vec::new();
        for (start, want_segs) in [
            (
                0i64,
                &["seg-0.m4s", "seg-1.m4s", "seg-2.m4s", "seg-3.m4s"][..],
            ),
            (1, &["seg-1.m4s", "seg-2.m4s", "seg-3.m4s"][..]),
        ] {
            let got: Arc<std::sync::Mutex<BTreeMap<String, Vec<u8>>>> = Arc::default();
            let order: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
            let got_sink = got.clone();
            let order_sink = order.clone();
            let arrived = Arc::new(std::sync::Condvar::new());
            let arrived_sink = arrived.clone();
            let upload: UploadFunc = Arc::new(move |name, body| {
                let mut data = Vec::new();
                if body.read_to_end(&mut data).is_err() {
                    return 400;
                }
                order_sink.lock().unwrap().push(name.to_string());
                got_sink.lock().unwrap().insert(name.to_string(), data);
                arrived_sink.notify_all();
                201
            });
            let (run, unregister) = input.register(
                Arc::new(BytesFile(data.clone())),
                Time::zero(),
                Some(upload),
            );
            let argv = build_audio(&AudioJob {
                ffmpeg: ffmpeg.clone(),
                input_url: run.input_url.clone(),
                start_segment: start,
                segment_ms: SEG_MS,
                audio_pos: 1,
                spec: AudioSpec {
                    codec: "aac".into(),
                    channels: 6,
                    bitrate_bps: 384_000,
                },
                output_base: run.output_base.clone(),
                ..Default::default()
            });
            let out = Command::new(&argv[0]).args(&argv[1..]).output().unwrap();
            // ffmpeg exits without waiting for the response to its final PUT,
            // so that request can still be in flight when the process ends.
            // Wait for the last expected upload before unregistering, as
            // `await_final_upload` does in production.
            let last = *want_segs.last().unwrap();
            let (guard, timeout) = arrived
                .wait_timeout_while(
                    got.lock().unwrap(),
                    std::time::Duration::from_secs(10),
                    |m| !m.contains_key(last),
                )
                .unwrap();
            drop(guard);
            unregister();
            assert!(
                out.status.success(),
                "ffmpeg start {start}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                !timeout.timed_out(),
                "start {start}: {last} was not uploaded within 10 s of ffmpeg exiting; ffmpeg stderr:\n{}",
                String::from_utf8_lossy(&out.stderr)
            );

            let got = got.lock().unwrap().clone();
            let order = order.lock().unwrap().clone();
            assert_eq!(order.first().map(String::as_str), Some("init.mp4"));
            let mut names: Vec<&String> = got.keys().filter(|n| n.starts_with("seg-")).collect();
            names.sort();
            assert_eq!(
                names,
                want_segs.iter().collect::<Vec<_>>(),
                "start segment: {start}; source bytes: {}; ffmpeg stderr:\n{}\nreceived upload order: {order:?}\nuploaded ffmpeg.m3u8:\n{}",
                data.len(),
                String::from_utf8_lossy(&out.stderr),
                got.get("ffmpeg.m3u8")
                    .map(|body| String::from_utf8_lossy(body).into_owned())
                    .unwrap_or_else(|| "<not uploaded>".into()),
            );

            // The first segment of the run starts at its grid position,
            // within one AAC frame (1024 samples at 48 kHz is 21.3 ms).
            let first = want_segs[0];
            let mut file =
                std::fs::File::create(dir.path().join(format!("first{start}.mp4"))).unwrap();
            file.write_all(&got["init.mp4"]).unwrap();
            file.write_all(&got[first]).unwrap();
            drop(file);
            let path = dir.path().join(format!("first{start}.mp4"));
            let (codec, channels, start_time) = probe_start(&ffprobe, &path);
            assert_eq!((codec.as_str(), channels.as_str()), ("aac", "6"));
            let want = (start as f64 * SEG_MS as f64) / 1000.0;
            assert!(
                (start_time - want).abs() <= 0.05,
                "{first} starts at {start_time:.3} s, want {want:.3} s"
            );
            inits.push(got["init.mp4"].clone());
        }
        assert_eq!(
            inits[0], inits[1],
            "init.mp4 differs between runs started at 0 and 1"
        );
    }

    /// Port of `TestSmokeSegmentsOnGrid`: the real ffmpeg with `build`'s argv
    /// puts every segment on its grid position and starts it with exactly one
    /// keyframe.
    #[test]
    fn smoke_segments_on_grid() {
        let _slot = crate::test_support::child_slot();
        let _encoder = crate::test_support::serial_slot("real-encoder");
        let Some(ffmpeg) = find_bin("ffmpeg") else {
            return;
        };
        let Some(ffprobe) = find_bin("ffprobe") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.mp4");
        let gen = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=1280x720:rate=30",
                "-f",
                "lavfi",
                "-i",
                "sine",
                "-t",
                "12",
                "-c:v",
                "libx264",
                "-c:a",
                "aac",
            ])
            .arg(&src)
            .output()
            .unwrap();
        assert!(
            gen.status.success(),
            "generate source: {}",
            String::from_utf8_lossy(&gen.stderr)
        );
        let data = std::fs::read(&src).unwrap();
        let input = Server::new().unwrap();

        // Plan §3.3 values: seg-N starts at 10 + 4N seconds in output time.
        let cases: [(&str, i64, &[(&str, f64)]); 2] = [
            (
                "from 0",
                0,
                &[("seg-0.ts", 10.0), ("seg-1.ts", 14.0), ("seg-2.ts", 18.0)],
            ),
            (
                "from segment 1",
                1,
                &[("seg-1.ts", 14.0), ("seg-2.ts", 18.0)],
            ),
        ];
        for (name, start, want) in cases {
            let got: Arc<std::sync::Mutex<BTreeMap<String, Vec<u8>>>> = Arc::default();
            let got_sink = got.clone();
            let arrived = Arc::new(std::sync::Condvar::new());
            let arrived_sink = arrived.clone();
            let upload: UploadFunc = Arc::new(move |name, body| {
                let mut data = Vec::new();
                if body.read_to_end(&mut data).is_err() {
                    return 400;
                }
                got_sink.lock().unwrap().insert(name.to_string(), data);
                arrived_sink.notify_all();
                201
            });
            let (run, unregister) = input.register(
                Arc::new(BytesFile(data.clone())),
                Time::zero(),
                Some(upload),
            );
            let argv = build(&Job {
                ffmpeg: ffmpeg.clone(),
                input_url: run.input_url.clone(),
                start_segment: start,
                segment_ms: 4000,
                video_pos: 0,
                audio_pos: 1,
                burn_pos: -1,
                src_width: 1280,
                src_height: 720,
                spec: Spec {
                    video_codec: "h264".into(),
                    ..Default::default()
                },
                preset: "veryfast".into(),
                output_base: run.output_base.clone(),
                ..Default::default()
            });
            let out = Command::new(&argv[0]).args(&argv[1..]).output().unwrap();
            // ffmpeg exits without waiting for the response to its final PUT;
            // wait for the last expected upload before unregistering (see
            // smoke_audio_rendition).
            let last = want.last().unwrap().0;
            let (guard, timeout) = arrived
                .wait_timeout_while(
                    got.lock().unwrap(),
                    std::time::Duration::from_secs(10),
                    |m| !m.contains_key(last),
                )
                .unwrap();
            drop(guard);
            unregister();
            assert!(
                out.status.success(),
                "{name}: ffmpeg: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                !timeout.timed_out(),
                "{name}: {last} was not uploaded within 10 s of ffmpeg exiting; ffmpeg stderr:\n{}",
                String::from_utf8_lossy(&out.stderr)
            );

            let got = got.lock().unwrap().clone();
            let mut names: Vec<&String> = got.keys().filter(|n| n.starts_with("seg-")).collect();
            names.sort();
            let mut want_names: Vec<&str> = want.iter().map(|(n, _)| *n).collect();
            want_names.sort();
            let names: Vec<&str> = names.iter().map(|n| n.as_str()).collect();
            assert_eq!(names, want_names, "{name}: uploaded segments");
            for (file, want_pts) in want {
                check_segment(&ffprobe, dir.path(), file, &got[*file], *want_pts);
            }
        }
    }

    fn check_segment(ffprobe: &str, dir: &Path, name: &str, data: &[u8], want_pts: f64) {
        let file = dir.join(format!("probe-{name}"));
        std::fs::write(&file, data).unwrap();
        let out = Command::new(ffprobe)
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "packet=pts_time,flags",
                "-of",
                "csv=p=0",
            ])
            .arg(&file)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{name}: ffprobe: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8_lossy(&out.stdout);
        let mut min_pts = f64::INFINITY;
        let mut key_pts = Vec::new();
        for line in text.trim().split('\n') {
            let fields: Vec<&str> = line.split(',').collect();
            assert!(
                fields.len() >= 2,
                "{name}: unexpected ffprobe line {line:?}"
            );
            let pts: f64 = fields[0]
                .parse()
                .unwrap_or_else(|_| panic!("{name}: pts {:?}", fields[0]));
            min_pts = min_pts.min(pts);
            if fields[1].contains('K') {
                key_pts.push(pts);
            }
        }
        assert!(
            (min_pts - want_pts).abs() <= 0.001,
            "{name}: first video PTS {min_pts:.6}, want {want_pts:.3}"
        );
        assert_eq!(
            key_pts.len(),
            1,
            "{name}: {} keyframes, want 1",
            key_pts.len()
        );
        assert!(
            (key_pts[0] - want_pts).abs() <= 0.001,
            "{name}: keyframe at {:.6}, want {want_pts:.3}",
            key_pts[0]
        );
    }

    /// Port of `TestSmokeFMP4Uploads`: the real ffmpeg PUTs init.mp4 before its
    /// first segment, the init is identical for a run started at K, and every
    /// segment starts with an ISO BMFF box.
    #[test]
    fn smoke_fmp4_uploads() {
        let _slot = crate::test_support::child_slot();
        let _encoder = crate::test_support::serial_slot("real-encoder");
        let Some(ffmpeg) = find_bin("ffmpeg") else {
            panic!("ffmpeg not installed");
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.mp4");
        let gen = Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=1280x720:rate=30",
                "-f",
                "lavfi",
                "-i",
                "sine",
                "-t",
                "12",
                "-c:v",
                "libx264",
                "-c:a",
                "aac",
            ])
            .arg(&src)
            .output()
            .unwrap();
        assert!(
            gen.status.success(),
            "generate source: {}",
            String::from_utf8_lossy(&gen.stderr)
        );
        let data = std::fs::read(&src).unwrap();
        let input = Server::new().unwrap();
        let cases: [(&str, i64, &[&str]); 2] = [
            ("from 0", 0, &["seg-0.m4s", "seg-1.m4s", "seg-2.m4s"]),
            ("from segment 1", 1, &["seg-1.m4s", "seg-2.m4s"]),
        ];
        let mut inits: Vec<Vec<u8>> = Vec::new();
        for (name, start, want_segs) in cases {
            let got: Arc<std::sync::Mutex<BTreeMap<String, Vec<u8>>>> = Arc::default();
            let order: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
            let got_sink = got.clone();
            let arrived = Arc::new(std::sync::Condvar::new());
            let arrived_sink = arrived.clone();
            let order_sink = order.clone();
            let upload: UploadFunc = Arc::new(move |name, body| {
                let mut data = Vec::new();
                if body.read_to_end(&mut data).is_err() {
                    return 400;
                }
                order_sink.lock().unwrap().push(name.to_string());
                got_sink.lock().unwrap().insert(name.to_string(), data);
                arrived_sink.notify_all();
                201
            });
            let (run, unregister) = input.register(
                Arc::new(BytesFile(data.clone())),
                Time::zero(),
                Some(upload),
            );
            let argv = build(&Job {
                ffmpeg: ffmpeg.clone(),
                input_url: run.input_url.clone(),
                start_segment: start,
                segment_ms: 4000,
                video_pos: 0,
                audio_pos: 1,
                burn_pos: -1,
                src_width: 1280,
                src_height: 720,
                spec: Spec {
                    video_codec: "h264".into(),
                    ..Default::default()
                },
                preset: "veryfast".into(),
                output_base: run.output_base.clone(),
                fmp4: true,
                ..Default::default()
            });
            let out = Command::new(&argv[0]).args(&argv[1..]).output().unwrap();
            // ffmpeg exits without waiting for the response to its final PUT;
            // wait for the last expected upload before unregistering (see
            // smoke_audio_rendition).
            let last = *want_segs.last().unwrap();
            let (guard, timeout) = arrived
                .wait_timeout_while(
                    got.lock().unwrap(),
                    std::time::Duration::from_secs(10),
                    |m| !m.contains_key(last),
                )
                .unwrap();
            drop(guard);
            unregister();
            assert!(
                out.status.success(),
                "{name}: ffmpeg: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                !timeout.timed_out(),
                "{name}: {last} was not uploaded within 10 s of ffmpeg exiting; ffmpeg stderr:\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let got = got.lock().unwrap().clone();
            let order = order.lock().unwrap().clone();
            assert!(!order.is_empty(), "{name}: ffmpeg uploaded nothing");
            assert_eq!(order[0], "init.mp4", "{name}: first upload");
            for name in &order {
                assert!(
                    name == "init.mp4"
                        || name == "ffmpeg.m3u8"
                        || (name.starts_with("seg-") && name.ends_with(".m4s")),
                    "{name}: unexpected upload"
                );
            }
            let mut names: Vec<&String> = got.keys().filter(|n| n.starts_with("seg-")).collect();
            names.sort();
            let names: Vec<&str> = names.iter().map(|n| n.as_str()).collect();
            assert_eq!(names.as_slice(), want_segs, "{name}: segments");
            for segment in want_segs {
                let first = got[*segment].get(4..8).unwrap_or_default();
                assert!(
                    first == b"styp".as_slice() || first == b"moof".as_slice(),
                    "{segment}: first box {:?}",
                    String::from_utf8_lossy(first)
                );
            }
            inits.push(got["init.mp4"].clone());
        }
        assert_eq!(inits.len(), cases.len());
        assert_eq!(
            inits[0], inits[1],
            "init.mp4 differs between runs started at 0 and 1"
        );
    }
}
