//! The request-hook completion contract against the Go implementation.
//!
//! Go fires `OnRequest` from `ServeHTTP` after `writeResponse`, so the event it
//! carries is the transport's result: the status written, the body bytes
//! `ResponseWriter.Write` accepted, and that write's error for a successful
//! status. The port splits that into `Handler::serve` (builds the response and
//! a `RequestCompletion`) and `RequestCompletion::complete[_with]` (reports the
//! result). This test runs the same scenarios through both implementations —
//! Go behind a synthetic `ResponseWriter` this file controls — and compares
//! the reported `(status, bytes, error)` exactly, with the corpus as the media
//! under test.
//!
//! The Go side is a generated program in a temporary module that imports the
//! public `github.com/kownip/vod` package by relative replace, so it exercises
//! the same public surface an embedder does. The test skips when the Go
//! toolchain, the module root or the corpus is unavailable.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use vod::api::{
    new, Engine, Hooks, Options, Request, RequestCompletion, RequestEvent, WriteOutcome,
};
use vod::error::Error;

const GO_PROGRAM: &str = r#"package main

import (
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"

	"github.com/kownip/vod"
)

// writer is the transport stand-in: it records what writeResponse wrote and
// can fail like a socket does.
type writer struct {
	mode   string
	status int
	bytes  int
}

func (w *writer) Header() http.Header { return http.Header{} }

func (w *writer) WriteHeader(status int) {
	if w.status == 0 {
		w.status = status
	}
}

func (w *writer) Write(p []byte) (int, error) {
	if w.status == 0 {
		w.status = 200
	}
	switch w.mode {
	case "fail":
		return 0, errors.New("write: boom")
	case "partial":
		n := 7
		if n > len(p) {
			n = len(p)
		}
		w.bytes += n
		return n, errors.New("write: broken pipe")
	}
	w.bytes += len(p)
	return len(p), nil
}

func main() {
	events := make(chan vod.RequestEvent, 8)
	e, err := vod.New(vod.Options{
		Root:  os.Args[1],
		Hooks: vod.Hooks{OnRequest: func(ev vod.RequestEvent) { events <- ev }},
	})
	if err != nil {
		panic(err)
	}
	h := e.Handler()
	scenarios := []struct {
		name   string
		method string
		target string
		mode   string
		range_ string
	}{
		{"whole_get_master", "GET", "/hls/avc_aac.mp4/master.m3u8", "whole", ""},
		{"head_master", "HEAD", "/hls/avc_aac.mp4/master.m3u8", "whole", ""},
		{"fail_get_master", "GET", "/hls/avc_aac.mp4/master.m3u8", "fail", ""},
		{"partial_segment", "GET", "/hls/avc_aac.mp4/seg-1-v1-a1.ts", "partial", "bytes=0-99"},
		{"missing_master", "GET", "/hls/no-such.mp4/master.m3u8", "whole", ""},
		{"missing_fail", "GET", "/hls/no-such.mp4/master.m3u8", "fail", ""},
		{"range416", "GET", "/hls/avc_aac.mp4/master.m3u8", "whole", "bytes=999999999-"},
		{"head_missing", "HEAD", "/hls/no-such.mp4/master.m3u8", "whole", ""},
	}
	for _, s := range scenarios {
		req := httptest.NewRequest(s.method, s.target, nil)
		if s.range_ != "" {
			req.Header.Set("Range", s.range_)
		}
		w := &writer{mode: s.mode}
		h.ServeHTTP(w, req)
		ev := <-events
		errText := "nil"
		if ev.Err != nil {
			errText = ev.Err.Error()
		}
		fmt.Printf("%s %d %d %s\n", s.name, ev.Status, ev.Bytes, errText)
	}
	select {
	case <-events:
		fmt.Println("EXTRA_EVENT")
	default:
	}
}
"#;

fn module_root() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2)?;
    (root.join("go.mod").is_file() && root.join("cmd/vod/main.go").is_file())
        .then(|| root.to_path_buf())
}

fn corpus_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("VOD_TEST_CORPUS").map(PathBuf::from)?;
    dir.join("avc_aac.mp4").is_file().then_some(dir)
}

fn go_available() -> bool {
    Command::new("go")
        .arg("version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Build the Go oracle in a temporary module that replaces the vod module with
/// this checkout. The checkout's go.sum supplies the dependency hashes, so the
/// build needs no network once the module cache is warm.
fn build_go_oracle(root: &Path, dir: &Path) -> PathBuf {
    let module = dir.join("go.mod");
    std::fs::write(
        &module,
        format!(
            "module hookprobe\n\ngo 1.26\n\nrequire github.com/kownip/vod v0.0.0\n\nreplace github.com/kownip/vod => {}\n",
            root.display()
        ),
    )
    .expect("write go.mod");
    std::fs::copy(root.join("go.sum"), dir.join("go.sum")).expect("copy go.sum");
    std::fs::write(dir.join("main.go"), GO_PROGRAM).expect("write main.go");
    let binary = dir.join("hookprobe");
    let output = Command::new("go")
        .args(["build", "-o"])
        .arg(&binary)
        .arg(".")
        .current_dir(dir)
        .output()
        .expect("run go build");
    assert!(
        output.status.success(),
        "go build of the hook oracle failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    binary
}

/// The scenario table both implementations run.
const SCENARIOS: [(&str, &str, &str, Option<&str>); 8] = [
    (
        "whole_get_master",
        "GET",
        "/hls/avc_aac.mp4/master.m3u8",
        None,
    ),
    ("head_master", "HEAD", "/hls/avc_aac.mp4/master.m3u8", None),
    (
        "fail_get_master",
        "GET",
        "/hls/avc_aac.mp4/master.m3u8",
        None,
    ),
    (
        "partial_segment",
        "GET",
        "/hls/avc_aac.mp4/seg-1-v1-a1.ts",
        Some("bytes=0-99"),
    ),
    (
        "missing_master",
        "GET",
        "/hls/no-such.mp4/master.m3u8",
        None,
    ),
    ("missing_fail", "GET", "/hls/no-such.mp4/master.m3u8", None),
    (
        "range416",
        "GET",
        "/hls/avc_aac.mp4/master.m3u8",
        Some("bytes=999999999-"),
    ),
    ("head_missing", "HEAD", "/hls/no-such.mp4/master.m3u8", None),
];

/// What the transport did for one scenario, mirroring the Go oracle's writer.
fn outcome(name: &str, response: &vod::api::Response) -> WriteOutcome {
    match name {
        "fail_get_master" => WriteOutcome::failed(0, Error::new("write: boom")),
        "partial_segment" => WriteOutcome::failed(7, Error::new("write: broken pipe")),
        "missing_fail" => WriteOutcome::failed(0, Error::new("write: boom")),
        _ => WriteOutcome::written(response.body.len() as i64),
    }
}

fn engine_over(root: &Path, events: Arc<Mutex<Vec<RequestEvent>>>) -> Engine {
    new(Options {
        root: root.to_string_lossy().into_owned(),
        hooks: Hooks {
            on_request: Some(Arc::new(move |event: &RequestEvent| {
                events.lock().unwrap().push(event.clone());
            })),
            ..Default::default()
        },
        ..Default::default()
    })
    .expect("vod engine")
}

fn rust_rows(root: &Path) -> Vec<(String, u16, i64, String)> {
    let events = Arc::new(Mutex::new(Vec::new()));
    let engine = engine_over(root, events.clone());
    let handler = engine.handler();
    let mut rows = Vec::new();
    for (name, method, path, range) in SCENARIOS {
        let mut request = Request {
            method: method.into(),
            path: path.into(),
            ..Default::default()
        };
        if let Some(range) = range {
            request.headers.insert("range", range);
        }
        let (response, completion): (_, Option<RequestCompletion>) = handler.serve(&request);
        completion
            .expect("a parsed route has a completion")
            .complete_with(outcome(name, &response));
        let event = events
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("the completion fired the hook");
        let error = event
            .err
            .as_ref()
            .map_or("nil".to_string(), |error| error.message().to_string());
        rows.push((name.to_string(), event.status, event.bytes, error));
    }
    assert_eq!(
        events.lock().unwrap().len(),
        SCENARIOS.len(),
        "one hook event per served request"
    );
    let _ = engine.close();
    rows
}

#[test]
fn hook_completion_matches_go() {
    // Builds and runs a Go oracle: hold one of the shared child slots.
    let _slot = vod_test_support::child_slot();
    let Some(root) = module_root() else {
        eprintln!("skipping hook_completion_matches_go: Go module sources are not here");
        return;
    };
    let Some(corpus) = corpus_dir() else {
        eprintln!("skipping hook_completion_matches_go: set VOD_TEST_CORPUS to the corpus files");
        return;
    };
    if !go_available() {
        eprintln!("skipping hook_completion_matches_go: no Go toolchain");
        return;
    }
    let work = tempfile::tempdir().expect("tempdir");
    let oracle = build_go_oracle(&root, work.path());
    let output = Command::new(&oracle)
        .arg(&corpus)
        .env("TZ", "UTC")
        .output()
        .expect("run the Go oracle");
    assert!(
        output.status.success(),
        "Go oracle failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).expect("oracle stdout");
    assert!(
        !text.contains("EXTRA_EVENT"),
        "Go fired more than one hook event for a request:\n{text}"
    );
    let go_rows: Vec<(String, u16, i64, String)> = text
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let mut parts = line.splitn(4, ' ');
            let name = parts.next().unwrap().to_string();
            let status = parts.next().unwrap().parse().unwrap();
            let bytes = parts.next().unwrap().parse().unwrap();
            let error = parts.next().unwrap_or("").to_string();
            (name, status, bytes, error)
        })
        .collect();
    assert_eq!(go_rows.len(), SCENARIOS.len(), "oracle rows:\n{text}");
    let rust_rows = rust_rows(&corpus);
    for (go, ours) in go_rows.iter().zip(&rust_rows) {
        assert_eq!(ours, go, "scenario {:?} differs from Go", go.0);
    }
}
