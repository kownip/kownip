use super::*;
fn v() -> Track {
    Track {
        media_type: MediaType::Video,
        codec_id: CodecId::AVC,
        codec_name: "avc1.42c01e".into(),
        bitrate: 2001238,
        width: 640,
        height: 360,
        timescale: 15360,
        min_frame_duration: 512,
        key_frame_bitrate: 154187,
        ..Default::default()
    }
}
fn a() -> Track {
    Track {
        media_type: MediaType::Audio,
        codec_id: CodecId::AAC,
        codec_name: "mp4a.40.2".into(),
        bitrate: 128089,
        timescale: 48000,
        channels: 2,
        ..Default::default()
    }
}
fn params<'a>(conf: &'a Config, tracks: &'a [Option<Track>]) -> MasterParams<'a> {
    MasterParams {
        conf,
        base_url: "",
        media_uri: "",
        tracks,
        container: ContainerFormat::MpegTs,
        sample_aes_cenc: false,
        closed_captions_set: false,
        closed_captions: &[],
        media_type_vod: true,
        is_live_event: false,
        clip_count: 1,
        audio_filtering_needed: false,
        has_multi_sequences: false,
        default_audio: 0,
        default_subtitle: 0,
    }
}
#[test]
fn master_muxed_and_audio_only() {
    let conf = Config::default();
    let tracks = [Some(v()), Some(a())];
    let mut p = params(&conf, &tracks);
    p.base_url = "http://h/dir/";
    assert_eq!(String::from_utf8(build_master_playlist(&p).unwrap()).unwrap(),"#EXTM3U\n#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=2129327,RESOLUTION=640x360,FRAME-RATE=30.000,CODECS=\"avc1.42c01e,mp4a.40.2\"\nhttp://h/dir/index-v1-a1.m3u8\n\n#EXT-X-I-FRAME-STREAM-INF:BANDWIDTH=154187,RESOLUTION=640x360,CODECS=\"avc1.42c01e\",URI=\"http://h/dir/iframes-v1-a1.m3u8\"\n");
    let tracks = [Some(a())];
    let p = params(&conf, &tracks);
    assert_eq!(String::from_utf8(build_master_playlist(&p).unwrap()).unwrap(),"#EXTM3U\n#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=128089,CODECS=\"mp4a.40.2\"\nindex-a1.m3u8\n\n");
}
#[test]
fn master_alternative_audio() {
    let conf = Config::default();
    let a2 = Track {
        media_type: MediaType::Audio,
        index: 1,
        codec_id: CodecId::AC3,
        codec_name: "ac-3".into(),
        bitrate: 192000,
        channels: 6,
        ..Default::default()
    };
    let tracks = [Some(v()), Some(a()), Some(a2)];
    let mut p = params(&conf, &tracks);
    p.container = ContainerFormat::Fmp4;
    assert_eq!(String::from_utf8(build_master_playlist(&p).unwrap()).unwrap(),"#EXTM3U\n\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio0\",NAME=\"default\",AUTOSELECT=YES,DEFAULT=YES,CHANNELS=\"2\",URI=\"index-a1.m3u8\"\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio1\",NAME=\"default\",AUTOSELECT=NO,DEFAULT=NO,CHANNELS=\"6\",URI=\"index-a2.m3u8\"\n\n#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=2129327,RESOLUTION=640x360,FRAME-RATE=30.000,CODECS=\"avc1.42c01e,mp4a.40.2\",AUDIO=\"audio0\"\nindex-v1.m3u8\n\n#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=2193238,RESOLUTION=640x360,FRAME-RATE=30.000,CODECS=\"avc1.42c01e,ac-3\",AUDIO=\"audio1\"\nindex-v1.m3u8\n\n");
}
#[test]
fn subtitle_renditions() {
    let conf = Config::default();
    let sub = |index, label: &str, lang: &str| Track {
        media_type: MediaType::Subtitle,
        index,
        label: ByteString(label.as_bytes().to_vec()),
        lang_str: ByteString(lang.as_bytes().to_vec()),
        embedded_subtitle: true,
        ..Default::default()
    };
    let en = sub(0, "English", "eng");
    let mut jp = sub(1, "Japanese", "jpn");
    jp.forced = true;
    assert_eq!(tracks_spec(&[Some(&jp)], false), "-t2");
    let tracks = [Some(v()), Some(a()), Some(en.clone()), Some(jp.clone())];
    let mut p = params(&conf, &tracks);
    p.container = ContainerFormat::Fmp4;
    let s = String::from_utf8(build_master_playlist(&p).unwrap()).unwrap();
    for part in ["#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"English\",LANGUAGE=\"eng\",AUTOSELECT=NO,DEFAULT=NO,URI=\"index-t1.m3u8\"", "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"Japanese\",LANGUAGE=\"jpn\",AUTOSELECT=YES,DEFAULT=NO,FORCED=YES,URI=\"index-t2.m3u8\"",",SUBTITLES=\"subs\""] {assert!(s.contains(part));}
    p.default_subtitle = 1;
    let s = String::from_utf8(build_master_playlist(&p).unwrap()).unwrap();
    assert!(s.contains(
        "NAME=\"English\",LANGUAGE=\"eng\",AUTOSELECT=YES,DEFAULT=YES,URI=\"index-t1.m3u8\""
    ));
    assert!(!s.contains("NAME=\"Japanese\",LANGUAGE=\"jpn\",AUTOSELECT=YES,DEFAULT=YES"));
    let mut en = en;
    en.default_set = true;
    en.is_default = true;
    let tracks = [Some(v()), Some(a()), Some(en), Some(jp)];
    let p = params(&conf, &tracks);
    assert!(String::from_utf8(build_master_playlist(&p).unwrap())
        .unwrap()
        .contains(
            "NAME=\"English\",LANGUAGE=\"eng\",AUTOSELECT=YES,DEFAULT=YES,URI=\"index-t1.m3u8\""
        ));
    let tracks = [Some(sub(0, "English", "eng"))];
    assert!(build_master_playlist(&params(&conf, &tracks)).is_err());
}
#[test]
fn transcoded_master() {
    let conf = Config::default();
    let token = "qh720r3000";
    let video = Track {
        width: 1280,
        height: 720,
        codec_name: "avc1.640029".into(),
        transfer_chr: 1,
        bandwidth_override: 4576000,
        codecs_override: "avc1.640029,mp4a.40.2".into(),
        transcode_token: token.into(),
        key_frame_bitrate: 0,
        ..v()
    };
    let audio = Track {
        index: 1,
        transcode_token: token.into(),
        ..a()
    };
    let subtitle = Track {
        media_type: MediaType::Subtitle,
        index: 2,
        label: ByteString(b"English".to_vec()),
        lang_str: ByteString(b"eng".to_vec()),
        embedded_subtitle: true,
        transcode_token: token.into(),
        ..Default::default()
    };
    assert_eq!(
        tracks_spec(&[Some(&video), Some(&audio)], false),
        "-v1-a2-qh720r3000"
    );
    assert_eq!(tracks_spec(&[Some(&subtitle)], false), "-t3-qh720r3000");
    let tracks = [Some(video), Some(audio), Some(subtitle)];
    let mut p = params(&conf, &tracks);
    let ts = build_master_playlist(&p).unwrap();
    p.container = ContainerFormat::Fmp4;
    let fmp4 = build_master_playlist(&p).unwrap();
    assert_eq!(ts, fmp4);
    let s = String::from_utf8(fmp4).unwrap();
    for part in ["#EXT-X-STREAM-INF:PROGRAM-ID=1,BANDWIDTH=4576000,RESOLUTION=1280x720,FRAME-RATE=30.000,CODECS=\"avc1.640029,mp4a.40.2\",VIDEO-RANGE=SDR,SUBTITLES=\"subs\"\nindex-v1-a2-qh720r3000.m3u8\n", "URI=\"index-t3-qh720r3000.m3u8\""] {assert!(s.contains(part));}
    assert_eq!(s.matches("#EXT-X-STREAM-INF").count(), 1);
    assert!(!s.contains("I-FRAME-STREAM-INF") && !s.contains("EXT-X-MAP"));
}
#[test]
fn master_shapes() {
    let conf = Config::default();
    let mut v = v();
    v.avg_bitrate = 1900000;
    let mut a = a();
    a.avg_bitrate = 120000;
    let tracks = [Some(v.clone()), Some(a.clone())];
    let mut p = params(&conf, &tracks);
    p.container = ContainerFormat::Fmp4;
    let s = String::from_utf8(build_master_playlist(&p).unwrap()).unwrap();
    assert!(s.contains(",AVERAGE-BANDWIDTH=2020000\n"));
    assert!(!s.contains("CLOSED-CAPTIONS"));
    p.closed_captions_set = true;
    let s = String::from_utf8(build_master_playlist(&p).unwrap()).unwrap();
    assert!(s.contains(",CLOSED-CAPTIONS=NONE\n"));
    let cc = [ClosedCaption {
        id: "CC1".into(),
        label: "English".into(),
        language: "en".into(),
        ..Default::default()
    }];
    p.closed_captions = &cc;
    let s = String::from_utf8(build_master_playlist(&p).unwrap()).unwrap();
    assert!(s.contains("#EXT-X-MEDIA:TYPE=CLOSED-CAPTIONS,GROUP-ID=\"cc0\",NAME=\"English\",LANGUAGE=\"en\",AUTOSELECT=YES,DEFAULT=YES,INSTREAM-ID=\"CC1\"\n"));
    assert!(s.contains(",CLOSED-CAPTIONS=\"cc0\"\n"));
    for (transfer, dovi, expected) in [
        (1, false, ",VIDEO-RANGE=SDR"),
        (16, false, ",VIDEO-RANGE=PQ"),
        (18, false, ",VIDEO-RANGE=HLG"),
        (0, true, ",VIDEO-RANGE=PQ"),
        (0, false, ""),
    ] {
        let v = Track {
            transfer_chr: transfer,
            is_dovi: dovi,
            ..v.clone()
        };
        let tracks = [Some(v)];
        let mut p = params(&conf, &tracks);
        p.container = ContainerFormat::Fmp4;
        let s = String::from_utf8(build_master_playlist(&p).unwrap()).unwrap();
        if expected.is_empty() {
            assert!(!s.contains("VIDEO-RANGE"));
        } else {
            assert!(s.contains(expected));
        }
    }
    let sub = Track {
        media_type: MediaType::Subtitle,
        label: ByteString(b"English".to_vec()),
        lang_str: ByteString(b"en".to_vec()),
        ..Default::default()
    };
    let tracks = [Some(v), Some(a), Some(sub)];
    let mut p = params(&conf, &tracks);
    p.container = ContainerFormat::Fmp4;
    let s = String::from_utf8(build_master_playlist(&p).unwrap()).unwrap();
    assert!(s.contains("#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"English\",LANGUAGE=\"en\",AUTOSELECT=NO,DEFAULT=NO,URI=\"index.m3u8\""));
    assert!(s.contains(",SUBTITLES=\"subs\""));
}
#[test]
fn same_codec_labeled_audio_groups() {
    let conf = Config::default();
    let mut a1 = a();
    a1.codec_id = CodecId::FLAC;
    a1.codec_name = "fLaC".into();
    a1.label = ByteString(b"FLAC 2.0".to_vec());
    a1.lang_str = ByteString(b"ja".to_vec());
    let mut a2 = a1.clone();
    a2.index = 1;
    a2.label = ByteString(b"Commentary".to_vec());
    let tracks = [Some(v()), Some(a1), Some(a2)];
    let mut p = params(&conf, &tracks);
    p.container = ContainerFormat::Fmp4;
    let s = String::from_utf8(build_master_playlist(&p).unwrap()).unwrap();
    for want in ["#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio8\",NAME=\"FLAC 2.0\",LANGUAGE=\"ja\",AUTOSELECT=YES,DEFAULT=YES,CHANNELS=\"2\",URI=\"index-a1.m3u8\"\n","#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio8\",NAME=\"Commentary\",LANGUAGE=\"ja\",AUTOSELECT=NO,DEFAULT=NO,CHANNELS=\"2\",URI=\"index-a2.m3u8\"\n","CODECS=\"avc1.42c01e,fLaC\",AUDIO=\"audio8\"\n","index-v1.m3u8\n"] {assert!(s.contains(want),"{want}: {s}");}
    assert_eq!(s.matches("#EXT-X-STREAM-INF").count(), 1);
    assert!(!s.contains("index-v1-a1.m3u8"));
}

/// V-S2: FRAME-RATE uses a declared nanosecond frame duration (Matroska) over
/// the frame duration rounded to the track's timescale; without one it stays
/// timescale / min_frame_duration, as the reference writes it.
#[test]
fn frame_rate_prefers_the_declared_nanosecond_duration() {
    let conf = Config::default();
    let rate = |frame_duration_ns: u64| {
        let video = Track {
            timescale: 1000,
            min_frame_duration: 42,
            frame_duration_ns,
            ..v()
        };
        let tracks = [Some(video)];
        let out =
            String::from_utf8(build_master_playlist(&params(&conf, &tracks)).unwrap()).unwrap();
        let at = out.find("FRAME-RATE=").unwrap() + "FRAME-RATE=".len();
        out[at..at + 6].to_string()
    };
    assert_eq!(rate(41_708_333), "23.976");
    assert_eq!(rate(0), "23.809");
}
