use super::*;
use crate::{media, segment};
use std::path::PathBuf;
fn video(codec: media::CodecId, name: &str, bitrate: u32, duration: u32, frame: u32) -> Track {
    Track {
        info: media::MediaInfo {
            media_type: media::MediaType::Video,
            codec_id: codec,
            codec_name: name.into(),
            bitrate,
            duration_millis: duration,
            timescale: media::DASH_TIMESCALE,
            min_frame_duration: frame,
            video: Some(Box::new(media::VideoInfo {
                width: 640,
                height: 360,
                ..Default::default()
            })),
            ..Default::default()
        },
        ..Default::default()
    }
}
fn audio(codec: media::CodecId, name: &str, bitrate: u32, duration: u32, index: u32) -> Track {
    Track {
        info: media::MediaInfo {
            media_type: media::MediaType::Audio,
            codec_id: codec,
            codec_name: name.into(),
            bitrate,
            duration_millis: duration,
            timescale: media::DASH_TIMESCALE,
            audio: Some(Box::new(media::AudioInfo {
                sample_rate: 48000,
                ..Default::default()
            })),
            ..Default::default()
        },
        index,
        ..Default::default()
    }
}
fn input(tracks: Vec<Track>, duration: u64) -> Input {
    Input {
        timing: media::ClipTiming {
            total_duration: duration,
            segment_base_time: media::SEGMENT_BASE_TIME_RELATIVE,
            ..Default::default()
        },
        initial_clip_index: INVALID_CLIP_INDEX,
        clips: vec![tracks],
        ..Default::default()
    }
}
fn cases() -> Vec<(&'static str, &'static str, Input)> {
    let v = || video(media::CodecId::AVC, "avc1.42c01e", 2001238, 12000, 3000);
    let a = || audio(media::CodecId::AAC, "mp4a.40.2", 128089, 12021, 0);
    let mut a1 = audio(media::CodecId::AAC, "mp4a.40.2", 127531, 12021, 0);
    a1.info.tags.lang_str = media::ByteString(b"en".to_vec());
    a1.info.tags.label = media::ByteString(b"English".to_vec());
    let mut a2 = audio(media::CodecId::AAC, "mp4a.40.2", 96242, 12021, 1);
    a2.info.tags.lang_str = media::ByteString(b"de".to_vec());
    a2.info.tags.label = media::ByteString(b"Deutsch".to_vec());
    let mut mkva = audio(media::CodecId::Opus, "opus", 122560, 12008, 0);
    mkva.info.tags.lang_str = media::ByteString(b"und".to_vec());
    mkva.info.tags.label = media::ByteString(b"und".to_vec());
    vec![
        (
            "avc_aac.mp4.mpd",
            "http://127.0.0.1:8001/local/dash/content/avc_aac.mp4/",
            input(vec![v(), a()], 12021),
        ),
        (
            "avc_aac_2audio.mp4.mpd",
            "http://127.0.0.1:8001/local/dash/content/avc_aac_2audio.mp4/",
            input(vec![v(), a1, a2], 12021),
        ),
        (
            "avc_ac3.mp4.mpd",
            "http://127.0.0.1:8001/local/dash/content/avc_ac3.mp4/",
            input(
                vec![v(), audio(media::CodecId::AC3, "ac-3", 192000, 12000, 0)],
                12000,
            ),
        ),
        (
            "vp9_opus.mp4.mpd",
            "http://127.0.0.1:8001/local/dash/content/vp9_opus.mp4/",
            input(
                vec![
                    video(media::CodecId::VP9, "vp9", 332705, 12000, 3000),
                    audio(media::CodecId::Opus, "opus", 122385, 12007, 0),
                ],
                12007,
            ),
        ),
        (
            "vp9_opus.mkv.mpd",
            "http://127.0.0.1:8002/local/dash/content/vp9_opus.mkv/",
            input(
                vec![video(media::CodecId::VP9, "vp9", 327529, 12008, 2970), mkva],
                12008,
            ),
        ),
    ]
}
#[test]
fn golden_mpds_and_cross_check() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut conf = segment::Conf {
        segment_duration: 4000,
        ..Default::default()
    };
    conf.init_config().unwrap();
    for (file, prefix, input) in cases() {
        let raw = std::fs::read_to_string(root.join("internal/dash/testdata").join(file)).unwrap();
        let want = raw.replace(prefix, "{BASE}/");
        let got =
            String::from_utf8(build_mpd(&Config::default(), &conf, "{BASE}/", &input).unwrap())
                .unwrap();
        assert_eq!(got, want, "{file}");
        let fixture = file.strip_suffix(".mpd").unwrap();
        let Ok(raw) = std::fs::read(
            root.join("tests/goldens/reference")
                .join(fixture)
                .join("dash.json"),
        ) else {
            continue;
        };
        let json: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        let reps = json["representations"].as_array().unwrap();
        let mut templates = vec![];
        let mut rest = got.as_str();
        while let Some((_, s)) = rest.split_once("media=\"") {
            let (media, tail) = s.split_once('"').unwrap();
            let (_, tail) = tail.split_once("initialization=\"").unwrap();
            let (init, tail) = tail.split_once('"').unwrap();
            templates.push((media, init));
            rest = tail;
        }
        assert_eq!(templates.len(), reps.len());
        for (i, rep) in reps.iter().enumerate() {
            let id = rep["id"].as_str().unwrap();
            assert_eq!(
                expand_segment_template(templates[i].1, 1, id),
                format!("{{BASE}}/{}", rep["init_url"].as_str().unwrap())
            );
            let segs = rep["segments"].as_array().unwrap();
            assert_eq!(segs.len(), rep["segment_count"].as_u64().unwrap() as usize);
            for (n, s) in segs.iter().enumerate() {
                assert_eq!(
                    expand_segment_template(templates[i].0, (n + 1) as u32, id),
                    format!("{{BASE}}/{}", s["url"].as_str().unwrap())
                );
            }
        }
    }
}
fn segment_conf() -> segment::Conf {
    let mut c = segment::Conf {
        segment_duration: 4000,
        ..Default::default()
    };
    c.init_config().unwrap();
    c
}
fn render(cfg: &Config, input: &Input, base: &str) -> String {
    String::from_utf8(build_mpd(cfg, &segment_conf(), base, input).unwrap()).unwrap()
}
#[test]
fn timeline_template_and_list() {
    let v = video(media::CodecId::AVC, "avc1.42c01e", 1000000, 12000, 3000);
    let a = audio(media::CodecId::AAC, "mp4a.40.2", 128000, 12021, 0);
    let s = render(
        &Config::default(),
        &input(vec![v.clone(), a], 12021),
        "http://x/",
    );
    for part in [
        "<S d=\"4000\" r=\"2\"/>\n",
        "<S d=\"21\"/>\n",
        "timescale=\"1000\"",
        "initialization=\"http://x/init-$RepresentationID$.mp4\"",
    ] {
        assert!(s.contains(part));
    }
    assert!(!s.contains("presentationTimeOffset"));
    let cfg = Config {
        format: ManifestFormat::SegmentTemplate,
        ..Default::default()
    };
    let mut inp = input(vec![v.clone()], 16000);
    inp.clips.push(vec![v.clone()]);
    inp.use_discontinuity = true;
    inp.initial_clip_index = 0;
    inp.timing.durations = vec![8000, 8000];
    inp.timing.times = vec![0, 8000];
    let s = render(&cfg, &inp, "http://x/");
    for part in [
        "media=\"http://x/fragment-$Number$-$RepresentationID$.m4s\"",
        "initialization=\"http://x/init-c1-$RepresentationID$.mp4\"",
        "duration=\"4000\"",
        "<Period id=\"1\" duration=\"PT8.000S\">",
        "media=\"http://x/fragment-$Number$-i2-$RepresentationID$.m4s\"",
        "initialization=\"http://x/init-c2-$RepresentationID$.mp4\"",
        "startNumber=\"1\"",
    ] {
        assert!(s.contains(part), "{part}: {s}");
    }
    let cfg = Config {
        format: ManifestFormat::SegmentList,
        ..Default::default()
    };
    let mut v = v;
    v.info.duration_millis = 9000;
    let mut inp = input(vec![v], 9000);
    inp.uri = "mov".into();
    let s = render(&cfg, &inp, "http://x/");
    for part in [
        "<SegmentList timescale=\"1000\" duration=\"4000\" startNumber=\"1\">",
        "<Initialization sourceURL=\"http://x/mov/init-v1-x3.mp4\"/>",
        "<SegmentURL media=\"http://x/mov/fragment-1-v1-x3.m4s\"/>",
        "<SegmentURL media=\"http://x/mov/fragment-2-v1-x3.m4s\"/>",
        "<SegmentURL media=\"http://x/mov/fragment-3-v1-x3.m4s\"/>",
    ] {
        assert!(s.contains(part));
    }
    assert!(!s.contains("fragment-4-"));
    inp.clips[0][0].file_uri = "clip1.mp4".into();
    assert!(
        render(&cfg, &inp, "http://x/").contains("sourceURL=\"http://x/clip1.mp4/init-v1-x3.mp4\"")
    );
    assert!(render(&cfg, &inp, "").contains("sourceURL=\"init-v1-x3.mp4\""));
}
#[test]
fn subtitle_formats_live_and_mixed_codecs() {
    let mut sub = Track {
        info: media::MediaInfo {
            media_type: media::MediaType::Subtitle,
            codec_id: media::CodecId::WebVTT,
            timescale: 90000,
            duration_millis: 12000,
            bitrate: 1,
            ..Default::default()
        },
        rfc5646_lang: "eng".into(),
        ..Default::default()
    };
    sub.info.tags.lang_str = media::ByteString(b"en".to_vec());
    sub.info.tags.label = media::ByteString(b"English".to_vec());
    let inp = input(vec![sub], 12000);
    let s = render(&Config::default(), &inp, "http://x/");
    assert!(s.contains("    <AdaptationSet\n        contentType=\"text\"\n        lang=\"en\"\n        label=\"English\"\n        mimeType=\"text/vtt\">\n      <Representation\n          id=\"textstream_eng_0\"\n          bandwidth=\"0\">\n        <BaseURL>http://x/sub-.vtt</BaseURL>\n      </Representation>\n    </AdaptationSet>\n"));
    let cfg = Config {
        subtitle_format: SubtitleFormat::SmpteTt,
        ..Default::default()
    };
    let s = render(&cfg, &inp, "http://x/");
    for part in [
        "contentType=\"text\"",
        "mimeType=\"application/mp4\"",
        "codecs=\"stpp\"",
        "bandwidth=\"0\"",
    ] {
        assert!(s.contains(part));
    }
    let v = video(media::CodecId::AVC, "avc1.42c01e", 1000000, 12000, 3000);
    let mut v2 = video(media::CodecId::VP9, "vp9", 500000, 12000, 3000);
    v2.index = 1;
    let s = render(
        &Config::default(),
        &input(vec![v.clone(), v2], 12000),
        "http://x/",
    );
    assert_eq!(s.matches("$RepresentationID$.m4s").count(), 1);
    assert_eq!(s.matches("$RepresentationID$.mp4").count(), 1);
    assert_eq!(s.matches("$RepresentationID$.webm").count(), 2);
    let mut inp = input(vec![v], 12000);
    inp.media_type = media::MediaSetType::Live;
    inp.now = Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000));
    let s = render(&Config::default(), &inp, "http://x/");
    for part in [
        "type=\"dynamic\"",
        "minimumUpdatePeriod=\"PT2.000S\"",
        "availabilityStartTime=\"1970-01-01T00:00:00Z\"",
        "timeShiftBufferDepth=\"PT12.000S\"",
        "minBufferTime=\"PT4.000S\"",
        "suggestedPresentationDelay=\"PT1000.000S\"",
        "schemeIdUri=\"urn:mpeg:dash:utc:direct:2014\"",
        "  <Period id=\"0\" start=\"PT0S\">",
    ] {
        assert!(s.contains(part), "{part}: {s}");
    }
}
#[test]
fn audio_language_defaults() {
    for (language, label, expect) in [
        ("", "und", Some("und")),
        ("en", "English", Some("en")),
        ("", "", None),
    ] {
        let mut a = audio(media::CodecId::AAC, "mp4a.40.2", 128000, 12021, 0);
        a.info.tags.lang_str = media::ByteString(language.as_bytes().to_vec());
        a.info.tags.label = media::ByteString(label.as_bytes().to_vec());
        let s = render(&Config::default(), &input(vec![a], 12021), "http://x/");
        if let Some(lang) = expect {
            assert!(s.contains(&format!("lang=\"{lang}\"\n")));
            assert!(s.contains(&format!("label=\"{label}\"\n")));
            if lang == "en" {
                assert!(!s.contains("lang=\"und\""));
            } else {
                assert!(!s.contains("lang=\"\"\n"));
            }
        } else {
            assert!(!s.contains("lang=") && !s.contains("label="));
        }
    }
}
#[test]
fn embedded_subtitle_order_and_extent() {
    let sub = |index, token: &str, label: &str, lang: &str, rfc: &str| {
        let mut t = Track {
            info: media::MediaInfo {
                media_type: media::MediaType::Subtitle,
                codec_id: media::CodecId::SRT,
                timescale: 90000,
                duration_millis: 12000,
                bitrate: 1,
                ..Default::default()
            },
            index,
            rfc5646_lang: rfc.into(),
            subtitle_token: token.into(),
            ..Default::default()
        };
        t.info.tags.label = media::ByteString(label.as_bytes().to_vec());
        t.info.tags.lang_str = media::ByteString(lang.as_bytes().to_vec());
        t
    };
    let en = sub(0, "t1", "English", "eng", "en");
    let jp = sub(1, "t2", "Japanese", "jpn", "jpn");
    let mut inp = input(vec![en.clone(), jp], 12000);
    let s = render(&Config::default(), &inp, "");
    for part in ["      <Representation\n          id=\"textstream_en_0\"\n          bandwidth=\"0\">\n        <BaseURL>sub-t1.vtt</BaseURL>\n      </Representation>\n    </AdaptationSet>\n","<BaseURL>sub-t2.vtt</BaseURL>","<Role schemeIdUri=\"urn:mpeg:dash:role:2011\" value=\"subtitle\"/>","mediaPresentationDuration=\"PT12.000S\""]{assert!(s.contains(part));}
    assert_eq!(s.matches("<Role ").count(), 2);
    inp.default_subtitle_track = 1;
    let s = render(&Config::default(), &inp, "");
    assert!(s.find("sub-t2.vtt").unwrap() < s.find("sub-t1.vtt").unwrap());
    let mut side = en.clone();
    side.subtitle_token.clear();
    let s = render(&Config::default(), &input(vec![side], 12000), "");
    assert!(s.contains("<BaseURL>sub-.vtt</BaseURL>"));
    assert!(!s.contains("<Role "));
    let mut extended = en;
    extended.info.duration_millis = 60000;
    let s = render(&Config::default(), &input(vec![extended], 12000), "");
    assert!(s.contains("mediaPresentationDuration=\"PT12.000S\""));
}
