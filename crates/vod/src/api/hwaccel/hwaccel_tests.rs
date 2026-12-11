//! Ports of hwaccel_test.go: the probe report, the policy inputs and the live
//! settings, with the Go fake runner and grid.
use super::*;
use crate::context::Context;
use crate::transcode::ffargs;
use crate::transcode::hw;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

struct EmptyFs;
impl hw::FS for EmptyFs {
    fn glob(&self, _: &str) -> Vec<String> {
        Vec::new()
    }
    fn read_file(&self, _: &str) -> Option<String> {
        None
    }
}

fn vt_info() -> ffargs::Info {
    ffargs::Info {
        encoders: HashSet::from(["h264_videotoolbox".into()]),
        ..Default::default()
    }
}

fn hevc_info() -> ffargs::Info {
    ffargs::Info {
        encoders: HashSet::from(["h264_videotoolbox".into(), "hevc_videotoolbox".into()]),
        ..Default::default()
    }
}

fn ok_run(_: &Context, _: &[String]) -> (String, Option<crate::error::Error>) {
    (String::new(), None)
}

fn ok_grid(_: &Context, _: &str, _: u64, _: i64) -> crate::error::Result<()> {
    Ok(())
}

fn config() -> hw::Config {
    hw::Config {
        ffmpeg: "ffmpeg".into(),
        run: Some(Arc::new(ok_run)),
        grid: Some(Arc::new(ok_grid)),
        ..Default::default()
    }
}

fn run_state(mode: &str, goos: &str, info: ffargs::Info, run: hw::Runner) -> Arc<HWState> {
    let state = HWState::test_state(
        mode,
        goos,
        info,
        hw::Config {
            ffmpeg: "ffmpeg".into(),
            run: Some(run),
            grid: Some(Arc::new(ok_grid)),
            ..Default::default()
        },
    );
    state.run_once(&Context::background());
    state
}

#[test]
fn validate_hw_accel_and_options() {
    for accel in ["", HW_ACCEL_NONE, HW_ACCEL_SMART, "videotoolbox"] {
        crate::api::engine::validate_transcode(&crate::api::engine::TranscodeOptions {
            hw_accel: accel.into(),
            ..Default::default()
        })
        .unwrap_or_else(|error| panic!("{accel}: {error}"));
    }
    for bad in [
        crate::api::engine::TranscodeOptions {
            hw_accel: "cuda9000".into(),
            ..Default::default()
        },
        crate::api::engine::TranscodeOptions {
            hw_decode: "maybe".into(),
            ..Default::default()
        },
        crate::api::engine::TranscodeOptions {
            hw_prefer: "turbo".into(),
            ..Default::default()
        },
        crate::api::engine::TranscodeOptions {
            hw_max_sessions: -1,
            ..Default::default()
        },
    ] {
        assert!(
            crate::api::engine::validate_transcode(&bad).is_err(),
            "{bad:?} accepted"
        );
    }
    crate::api::engine::validate_transcode(&crate::api::engine::TranscodeOptions {
        hw_prefer: "speed".into(),
        hw_max_sessions: 3,
        ..Default::default()
    })
    .unwrap();
}

/// HDR to SDR needs no hardware: with hardware encoding off, a passing software
/// tone-map chain (zscale) still lets HDR sources be transcoded, and a chain that
/// only a hardware backend passed does not, because that backend is never used.
#[test]
fn hw_state_off_still_tone_maps_in_software() {
    for mode in ["", HW_ACCEL_NONE] {
        let state = HWState::test_state(mode, "darwin", vt_info(), config());
        state.set_tone_maps(HashMap::new());
        assert!(!state.tone_map_any(), "mode {mode}: no chain passed");

        state.set_tone_maps(HashMap::from([(
            "videotoolbox".to_string(),
            ffargs::TONE_MAP_VT.to_string(),
        )]));
        assert!(
            !state.tone_map_any(),
            "mode {mode}: a hardware-only chain counted while hardware is off"
        );

        state.set_tone_maps(HashMap::from([(
            "software".to_string(),
            ffargs::TONE_MAP_ZSCALE.to_string(),
        )]));
        assert!(
            state.tone_map_any(),
            "mode {mode}: the software chain passed but HDR is refused"
        );
    }
}

/// With hardware off the probe still runs so the admin can see what the host
/// can do, but nothing it finds is used.
#[test]
fn hw_state_off_probes_but_never_encodes() {
    for mode in ["", HW_ACCEL_NONE] {
        let state = run_state(mode, "darwin", vt_info(), Arc::new(ok_run));
        let report = state.report();
        assert!(
            report
                .iter()
                .any(|s| s.name == ffargs::BACKEND_VIDEOTOOLBOX && s.usable),
            "mode {mode}: report {report:?} has no usable videotoolbox"
        );
        assert_eq!(state.active(), ffargs::BACKEND_SOFTWARE);
        assert!(state.codecs().is_empty());
        assert!(!state.tone_map_any());
    }
}

#[test]
fn hw_state_smart_picks_video_toolbox() {
    let state = run_state(HW_ACCEL_SMART, "darwin", vt_info(), Arc::new(ok_run));
    assert_eq!(state.active(), ffargs::BACKEND_VIDEOTOOLBOX);
    let report = state.report();
    assert_eq!(report.len(), 2, "{report:?}");
    assert_eq!(report[0].name, "videotoolbox");
    assert!(report[0].usable);
    assert_eq!(report[1].name, "software");
}

#[test]
fn hw_state_falls_back_to_software() {
    let fail = Arc::new(|_: &Context, _: &[String]| {
        (
            "libva: driver error".to_string(),
            Some(crate::error::Error::new("exit 1")),
        )
    });
    let state = run_state("videotoolbox", "darwin", vt_info(), fail);
    assert_eq!(state.active(), ffargs::BACKEND_SOFTWARE);
    let report = state.report();
    assert!(!report[0].usable);
    assert_eq!(report[0].reason, hw::REASON_DRIVER_ERROR);

    // An encoder missing from ffmpeg is reported, not run.
    let state = run_state(
        "videotoolbox",
        "darwin",
        ffargs::Info::default(),
        Arc::new(ok_run),
    );
    let report = state.report();
    assert_eq!(report[0].reason, hw::REASON_ENCODER_MISSING);
    assert_eq!(state.active(), ffargs::BACKEND_SOFTWARE);
}

#[test]
fn hw_state_policy_input() {
    let state = run_state(HW_ACCEL_SMART, "darwin", vt_info(), Arc::new(ok_run));
    state.set_prefer_max("speed", 2);
    let input = state.policy_base();
    assert_eq!(input.mode, "smart");
    assert_eq!(input.prefer, "speed");
    assert_eq!(input.max_sessions, 2);
    assert!(input.software_spd > 0.0);
    assert_eq!(input.report.len(), 2);
}

/// New returns before the probe ends: a probe that cannot run leaves the engine
/// in software, and close cancels it.
#[test]
fn hw_state_background_probe() {
    #[cfg(not(target_os = "macos"))]
    {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let state = new_hw_state(
            HW_ACCEL_SMART,
            "",
            "",
            0,
            "/nonexistent/ffmpeg",
            vt_info(),
            None,
        );
        state.close(); // must not hang
        assert_eq!(state.active(), ffargs::BACKEND_SOFTWARE);
    }
}

/// P7: a backend lists the codecs whose probe passed, and the engine offers
/// exactly those.
#[test]
fn hw_state_codecs() {
    let state = run_state(HW_ACCEL_SMART, "darwin", hevc_info(), Arc::new(ok_run));
    assert_eq!(state.codecs(), vec!["hevc".to_string()]);
    let report = state.report();
    assert_eq!(report[0].codecs.len(), 2, "{:?}", report[0].codecs);
    assert_eq!(report[0].codecs[1], "hevc");

    // The hevc probe failing leaves the backend usable for h264 only.
    let fail_hevc = Arc::new(|_: &Context, argv: &[String]| {
        if argv.iter().any(|a| a == "hevc_videotoolbox") {
            return (
                "Error: not supported".to_string(),
                Some(crate::error::Error::new("exit 1")),
            );
        }
        (String::new(), None)
    });
    let state = run_state(HW_ACCEL_SMART, "darwin", hevc_info(), fail_hevc);
    assert!(state.codecs().is_empty());
    assert!(state.report()[0].usable);
}

/// P6: the probe keeps a chain only when it passed, and a failing device chain
/// leaves the backend on a software chain.
#[test]
fn probe_tone_maps() {
    let info = ffargs::Info {
        filters: HashSet::from([
            "zscale".into(),
            "tonemap".into(),
            "tonemap_videotoolbox".into(),
        ]),
        ..Default::default()
    };
    let statuses = vec![hw::Status {
        name: "videotoolbox".into(),
        usable: true,
        profile: ffargs::Profile {
            backend: ffargs::BACKEND_VIDEOTOOLBOX.into(),
            ..Default::default()
        },
        ..Default::default()
    }];
    let run = |vt_luma: f64| {
        let state = HWState::test_state(
            HW_ACCEL_SMART,
            "darwin",
            info.clone(),
            hw::Config {
                ffmpeg: "ffmpeg".into(),
                run: Some(Arc::new(move |_: &Context, argv: &[String]| {
                    let joined = argv.join(" ");
                    let mut file = String::new();
                    for arg in argv {
                        if let Some(index) = arg.find("file=") {
                            file = arg[index + 5..].to_string();
                        }
                    }
                    let value = if joined.contains("-vf format=yuv420p,signalstats") {
                        126.6
                    } else if joined.contains("tonemap_videotoolbox") {
                        vt_luma
                    } else {
                        150.0
                    };
                    let _ = std::fs::write(&file, format!("lavfi.signalstats.YAVG={value}\n"));
                    (String::new(), None)
                })),
                ..Default::default()
            },
        );
        state
            .probe_tone_maps_for_test(&Context::background(), &statuses)
            .0
    };
    let maps = run(150.0);
    assert_eq!(
        maps.get("videotoolbox").map(String::as_str),
        Some(ffargs::TONE_MAP_VT)
    );
    assert_eq!(
        maps.get("software").map(String::as_str),
        Some(ffargs::TONE_MAP_ZSCALE)
    );
    // A relabelling VT chain must fall back to zscale.
    let maps = run(126.6);
    assert_eq!(
        maps.get("videotoolbox").map(String::as_str),
        Some(ffargs::TONE_MAP_ZSCALE)
    );
    let state = HWState::test_state(HW_ACCEL_SMART, "darwin", info, config());
    state.set_tone_maps(HashMap::new());
    assert!(!state.tone_map_any());
}

/// Settings change while the engine runs: with the probe already done,
/// switching the backend, the preference or the session cap needs no new probe.
#[test]
fn hw_state_configure_live() {
    let state = HWState::test_state(
        HW_ACCEL_NONE,
        "darwin",
        hevc_info(),
        hw::Config {
            ffmpeg: "ffmpeg".into(),
            run: Some(Arc::new(ok_run)),
            grid: Some(Arc::new(ok_grid)),
            ..Default::default()
        },
    );
    state.run_once(&Context::background());
    assert_eq!(state.active(), ffargs::BACKEND_SOFTWARE);
    state.configure(&HWSettings {
        accel: ffargs::BACKEND_VIDEOTOOLBOX.into(),
        prefer: "efficiency".into(),
        max_sessions: 3,
        decode: "on".into(),
        device: String::new(),
    });
    assert_eq!(state.active(), ffargs::BACKEND_VIDEOTOOLBOX);
    assert!(!state.codecs().is_empty());
    state.configure(&HWSettings {
        accel: ffargs::BACKEND_VIDEOTOOLBOX.into(),
        prefer: "speed".into(),
        max_sessions: 3,
        decode: "on".into(),
        device: String::new(),
    });
    let input = state.policy_base();
    assert_eq!(input.prefer, "speed");
    assert_eq!(input.max_sessions, 3);
    assert!(input.decode);
    state.configure(&HWSettings {
        accel: HW_ACCEL_NONE.into(),
        ..Default::default()
    });
    assert_eq!(state.active(), ffargs::BACKEND_SOFTWARE);
    assert!(state.codecs().is_empty());
    state.close();
}

/// A new device is a new probe: the report stays as it was until the probe
/// ends, then holds the new answer, and close stops a probe still running.
#[test]
fn hw_state_device_change_reprobes() {
    #[cfg(not(target_os = "macos"))]
    {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let state = HWState::test_state(HW_ACCEL_NONE, "darwin", vt_info(), config());
        state.probe_once();
        state.join();
        assert!(!state.report().is_empty(), "first probe stored nothing");
        state.configure(&HWSettings {
            accel: HW_ACCEL_NONE.into(),
            device: "/dev/dri/renderD129".into(),
            ..Default::default()
        });
        state.join();
        assert_eq!(state.device(), "/dev/dri/renderD129");
        assert!(!state.report().is_empty());
        state.close();
    }
}

#[test]
fn set_hardware_rejects_bad_values() {
    // Without transcoding, every setting is ErrTranscodeOff.
    let dir = tempfile::tempdir().unwrap();
    let engine = crate::api::engine::new(crate::api::engine::Options {
        root: dir.path().to_string_lossy().into_owned(),
        ..Default::default()
    })
    .unwrap();
    for settings in [
        HWSettings {
            accel: "bogus".into(),
            ..Default::default()
        },
        HWSettings {
            max_sessions: -1,
            ..Default::default()
        },
        HWSettings {
            prefer: "x".into(),
            ..Default::default()
        },
        HWSettings {
            decode: "x".into(),
            ..Default::default()
        },
    ] {
        let error = engine.set_hardware(&settings).unwrap_err();
        assert!(
            error.is(&crate::api::engine::ERR_TRANSCODE_OFF),
            "{settings:?}"
        );
    }
    engine.close().unwrap();
    let _ = &EmptyFs;
}
