use super::*;
use sha2::{Digest, Sha256};
use std::sync::Arc;

fn snapshot_matrix() -> std::collections::BTreeSet<String> {
    let fixtures = [
        "avc_aac.mp4",
        "avc_aac_2audio.mp4",
        "avc_aac_allkey.mp4",
        "avc_aac_faststart.mp4",
        "avc_aac_movtext.mp4",
        "avc_aac_negcts.mp4",
        "avc_aac_vfr.mp4",
        "avc_ac3.mp4",
        "hevc_aac.mp4",
        "tiny_3s.mp4",
        "vp9_opus.mp4",
        "bunny_qt.mov",
        "avc_aac.mkv",
        "avc_aac_nocues.mkv",
        "avc_aac_subs.mkv",
        "avc_flac.mkv",
        "vp9_opus.mkv",
        "subs_en.vtt",
    ];
    let mut keys = std::collections::BTreeSet::new();
    for (proto, shapes) in [
        (
            "hls",
            &[
                "master.m3u8",
                "index.m3u8",
                "index-v1.m3u8",
                "index-a1.m3u8",
                "index-v1-a1.m3u8",
                "iframes.m3u8",
                "iframes-v1-a1.m3u8",
                "seg-1-v1-a1.ts",
                "seg-2-v1-a1.ts",
                "encryption.key",
                "thumb-1.jpg",
                "index-c1.m3u8",
                "seg-0-v1-a1.ts",
                "seg-1-s2-v1-a1.ts",
                "index-s2-v1-a1.m3u8",
                "index-v9.m3u8",
                "unknown.m3u8",
            ][..],
        ),
        (
            "hlsfmp4",
            &[
                "master.m3u8",
                "index.m3u8",
                "init-v1-a1.mp4",
                "init-v1.mp4",
                "seg-1-v1-a1.m4s",
                "iframes.m3u8",
                "seg-1-s2-v1-a1.m4s",
                "init-s2-v1-a1.mp4",
                "encryption.key",
            ][..],
        ),
        (
            "dash",
            &[
                "manifest.mpd",
                "manifest-v1.mpd",
                "manifest-a1.mpd",
                "init-v1.mp4",
                "init-a1.mp4",
                "init-v1-x3.mp4",
                "fragment-1-v1-x3.m4s",
                "fragment-1-a1-x3.m4s",
                "fragment-0-v1-x3.m4s",
                "fragment-1-f2-v1-x3.m4s",
                "fragment-1-s2-v1-x3.m4s",
                "fragment-1-f0-v1-x3.m4s",
                "fragment-1-i1-v1-x3.m4s",
                "fragment-1-i0-v1-x3.m4s",
                "init-s2-v1-x3.mp4",
                "encryption.key",
            ][..],
        ),
    ] {
        for fixture in fixtures {
            for shape in shapes {
                keys.insert(format!("/{proto}/{fixture}/{shape}"));
            }
            if matches!(fixture, "avc_aac_movtext.mp4" | "avc_aac_subs.mkv") {
                let extra: &[&str] = if proto == "dash" {
                    &[
                        "manifest-t2.mpd",
                        "manifest-dt2.mpd",
                        "sub-t1.vtt",
                        "sub-t2.vtt",
                        "sub-t3.vtt",
                    ]
                } else {
                    &[
                        "master-t1.m3u8",
                        "master-dt2.m3u8",
                        "index-t1.m3u8",
                        "index-t2.m3u8",
                        "seg-1-t1.vtt",
                        "seg-2-t2.vtt",
                    ]
                };
                for shape in extra {
                    keys.insert(format!("/{proto}/{fixture}/{shape}"));
                }
            }
        }
    }
    keys
}

#[test]
fn handler_snapshots_match_recordings() {
    let Some(corpus) = std::env::var_os("VOD_TEST_CORPUS") else {
        return;
    };
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".");
    let index: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("testdata/snapshots/index.json")).unwrap())
            .unwrap();
    let entries = index.as_array().unwrap();
    let recorded: std::collections::BTreeSet<_> = entries
        .iter()
        .map(|e| {
            format!(
                "/{}/{}/{}",
                e["proto"].as_str().unwrap(),
                e["fixture"].as_str().unwrap(),
                e["artifact"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(
        recorded.len(),
        entries.len(),
        "duplicate snapshot index entries"
    );
    assert_eq!(
        recorded,
        snapshot_matrix(),
        "snapshot index differs from the independently declared request matrix"
    );
    // The recordings come from the Go server, which ignores MP4 edit lists.
    let reference_engine = || {
        let mut engine = Engine::new(
            Arc::new(crate::source::DirSource::new(
                corpus.to_string_lossy().into_owned(),
            )),
            4000,
        )
        .unwrap();
        engine.set_ignore_edit_list(true);
        Arc::new(engine)
    };
    let engine = reference_engine();
    let mut errors = Vec::new();
    let mut text_results = Vec::new();
    for entry in entries {
        let s = |key| entry[key].as_str().unwrap();
        let path = format!("/{}/{}/{}", s("proto"), s("fixture"), s("artifact"));
        let response = engine.handle_request(&Request {
            method: "GET".into(),
            path: path.clone(),
            ..Default::default()
        });
        let hash = format!("{:x}", Sha256::digest(&response.body));
        let expected_status = entry["status"].as_u64().unwrap() as u16;
        let expected_type = s("content_type");
        let expected_length = entry["content_length"].as_u64().unwrap() as usize;
        if response.status != expected_status
            || response
                .headers
                .get("content-type")
                .map_or("", String::as_str)
                != expected_type
            || response.body.len() != expected_length
            || hash != s("sha256")
        {
            errors.push(format!(
                "{path}: status {} vs {}, type {} vs {}, length {} vs {}, hash {} vs {}",
                response.status,
                expected_status,
                response
                    .headers
                    .get("content-type")
                    .map_or("", String::as_str),
                expected_type,
                response.body.len(),
                expected_length,
                hash,
                s("sha256")
            ));
        }
        let body_path = root
            .join("testdata/snapshots/bodies")
            .join(s("proto"))
            .join(s("fixture"))
            .join(s("artifact"));
        let stores_body = (200..300).contains(&expected_status)
            && [".m3u8", ".mpd", ".vtt"]
                .iter()
                .any(|ext| s("artifact").to_ascii_lowercase().ends_with(ext));
        if stores_body {
            match std::fs::read(&body_path) {
                Ok(body) => {
                    let stored_hash = format!("{:x}", Sha256::digest(body));
                    if stored_hash != s("sha256") {
                        errors.push(format!("{path}: stored body differs from index"));
                    }
                }
                Err(error) => errors.push(format!("{path}: stored body: {error}")),
            }
            text_results.push((path, response));
        }
    }
    assert!(
        text_results.len() >= 10,
        "cold/warm sample needs at least ten text responses"
    );
    let cold = reference_engine();
    for i in 0..10 {
        let (path, warm) = &text_results[i * text_results.len() / 10];
        let fresh = cold.handle_request(&Request {
            method: "GET".into(),
            path: path.clone(),
            ..Default::default()
        });
        if fresh.status != warm.status
            || fresh.headers.get("content-type") != warm.headers.get("content-type")
            || fresh.body != warm.body
        {
            errors.push(format!("{path}: cold response differs from warm response"));
        }
    }
    assert!(
        errors.is_empty(),
        "{} of {} snapshots differ:\n{}",
        errors.len(),
        entries.len(),
        errors.join("\n")
    );
}
