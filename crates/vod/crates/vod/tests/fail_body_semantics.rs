//! Go's `failBody` answer, against the Go implementation itself.
//!
//! `writeResponse` reads an attachment payload *after* it has set the success
//! headers. When that read fails, Go answers `failBody`: the read error's page,
//! with the CORS header already on `ResponseWriter.Header()` still set, the
//! ETag withdrawn, and `(0, err)` as the write result because `http.Error`'s
//! own write is discarded. The port reads the payload while building the
//! response, so it must reproduce both halves of that: the wire page (status,
//! body, headers) and the request event (`bytes` 0, the read error).
//!
//! This test drives the same attachment requests through Go and Rust, each
//! behind a `Source` whose payload reads fail (`error` and short-EOF modes) and
//! a `ResponseWriter` this file controls, and compares status, event bytes,
//! event error, the response headers the header contract owns, and the body
//! bytes exactly. `Content-Length` is excluded: net/http computes it for the
//! real wire and a synthetic writer never sees it, while the port states it on
//! the response it hands its transport (the in-crate tests pin that value).
//!
//! The test skips when the Go toolchain, the module root or the corpus is
//! unavailable.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use vod::api::{new, Engine, Hooks, Options, Request, RequestEvent, WriteOutcome};
use vod::context::Context;
use vod::error::Error;
use vod::gotime::Time;
use vod::source::DirSource;
use vod::{File, Id, Source};

const ATTACHMENT: &str = "avc_aac_meta.mkv";

const GO_PROGRAM: &str = r#"package main

import (
	"context"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"sort"
	"time"

	"github.com/kownip/vod"
)

const attachment = "avc_aac_meta.mkv"

// failFile fails reads that start inside the attachment payload range.
type failFile struct {
	vod.File
	from, to int64
	mode     string
}

func (f *failFile) ReadAt(p []byte, off int64) (int, error) {
	if off >= f.from && off < f.to {
		switch f.mode {
		case "error":
			return 0, errors.New("read: attachment gone")
		case "short":
			return 0, io.EOF
		}
	}
	return f.File.ReadAt(p, off)
}

type failSource struct {
	inner    vod.Source
	from, to int64
	mode     string
}

func (s *failSource) Open(ctx context.Context, id string) (vod.File, error) {
	f, err := s.inner.Open(ctx, id)
	if err != nil {
		return nil, err
	}
	if id != attachment {
		return f, nil
	}
	return &failFile{File: f, from: s.from, to: s.to, mode: s.mode}, nil
}

// writer is the transport stand-in: it records the status, headers and body
// writeResponse produced and always accepts the whole write, so an event that
// reports 0 bytes can only mean the engine discarded the write result.
type writer struct {
	h      http.Header
	status int
	body   []byte
}

func (w *writer) Header() http.Header { return w.h }

func (w *writer) WriteHeader(status int) {
	if w.status == 0 {
		w.status = status
	}
}

func (w *writer) Write(p []byte) (int, error) {
	if w.status == 0 {
		w.status = 200
	}
	w.body = append(w.body, p...)
	return len(p), nil
}

func headerLine(h http.Header) string {
	names := []string{
		"access-control-allow-origin", "etag", "content-type", "accept-ranges",
		"content-range", "x-content-type-options", "retry-after",
	}
	sort.Strings(names)
	line := ""
	for _, name := range names {
		values := h.Values(name)
		if len(values) == 0 {
			continue
		}
		if line != "" {
			line += ","
		}
		line += fmt.Sprintf("%s=%q", name, values[0])
	}
	return line
}

func quiet() *slog.Logger {
	return slog.New(slog.NewTextHandler(io.Discard, nil))
}

func main() {
	root := os.Args[1]
	ctx := context.Background()
	base, err := vod.New(vod.Options{Root: root, Logger: quiet()})
	if err != nil {
		panic(err)
	}
	info, err := base.Probe(ctx, attachment)
	if err != nil {
		panic(err)
	}
	if info.Extra == nil || len(info.Extra.Attachments) == 0 {
		panic("corpus file has no attachments")
	}
	a := info.Extra.Attachments[0]
	if err := base.Close(); err != nil {
		panic(err)
	}

	target := "/hls/" + attachment + "/attachment-0"
	scenarios := []struct {
		name, method, mode, rang, inm string
	}{
		{"get_error", "GET", "error", "", ""},
		{"get_range_error", "GET", "error", "bytes=0-3", ""},
		{"get_tail_error", "GET", "error", fmt.Sprintf("bytes=%d-", a.SizeBytes-1), ""},
		{"head_error", "HEAD", "error", "", ""},
		{"get_short", "GET", "short", "", ""},
		{"get_range_short", "GET", "short", "bytes=2-5", ""},
		{"get_if_none_match", "GET", "error", "", "*"},
		{"get_416", "GET", "error", "bytes=999999999-", ""},
		{"get_ok", "GET", "ok", "", ""},
		{"get_range_ok", "GET", "ok", "bytes=1-12", ""},
		{"head_ok", "HEAD", "ok", "", ""},
	}
	for _, sc := range scenarios {
		var src vod.Source = vod.DirSource{Root: root}
		if sc.mode != "ok" {
			src = &failSource{inner: src, from: a.Offset, to: a.Offset + a.SizeBytes, mode: sc.mode}
		}
		var ev vod.RequestEvent
		e, err := vod.New(vod.Options{
			Source:       src,
			CloseTimeout: 2 * time.Second,
			Logger:       quiet(),
			Hooks:        vod.Hooks{OnRequest: func(e vod.RequestEvent) { ev = e }},
		})
		if err != nil {
			panic(err)
		}
		// net/http cancels r.Context() when ServeHTTP returns; the engine
		// releases its file lease from that, so a synthetic request must too.
		reqCtx, cancel := context.WithCancel(ctx)
		req := httptest.NewRequest(sc.method, target, nil).WithContext(reqCtx)
		if sc.rang != "" {
			req.Header.Set("Range", sc.rang)
		}
		if sc.inm != "" {
			req.Header.Set("If-None-Match", sc.inm)
		}
		w := &writer{h: http.Header{}}
		e.Handler().ServeHTTP(w, req)
		cancel()
		if err := e.Close(); err != nil {
			panic(err)
		}
		errText := "nil"
		if ev.Err != nil {
			errText = ev.Err.Error()
		}
		fmt.Printf("%s|%d|%d|%s|%s|%x\n", sc.name, ev.Status, ev.Bytes, errText, headerLine(w.h), w.body)
	}
}
"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum FailMode {
    Error,
    Short,
}

/// FailingSource wraps DirSource and fails payload reads of one item, exactly
/// like the Go oracle's failSource.
struct FailingSource {
    inner: DirSource,
    only: Vec<u8>,
    from: i64,
    to: i64,
    mode: FailMode,
}

impl Source for FailingSource {
    fn open(&self, ctx: &Context, id: &Id) -> vod::error::Result<Box<dyn File>> {
        let file = self.inner.open(ctx, id)?;
        if id.as_bytes() != self.only.as_slice() {
            return Ok(file);
        }
        Ok(Box::new(FailingFile {
            inner: file,
            from: self.from,
            to: self.to,
            mode: self.mode,
        }))
    }
}

struct FailingFile {
    inner: Box<dyn File>,
    from: i64,
    to: i64,
    mode: FailMode,
}

impl File for FailingFile {
    fn read_at(&self, buf: &mut [u8], off: i64) -> (usize, Option<Error>) {
        if off >= self.from && off < self.to {
            return match self.mode {
                FailMode::Error => (0, Some(Error::new("read: attachment gone"))),
                // io.EOF with no bytes: the io.ReaderAt short-read form.
                FailMode::Short => (0, Some(vod::error::EOF.clone())),
            };
        }
        self.inner.read_at(buf, off)
    }

    fn close(&self) -> vod::error::Result<()> {
        self.inner.close()
    }

    fn size(&self) -> i64 {
        self.inner.size()
    }

    fn mod_time(&self) -> Time {
        self.inner.mod_time()
    }

    fn version(&self) -> String {
        self.inner.version()
    }
}

fn header_line(headers: &BTreeMap<String, String>) -> String {
    let names = [
        "accept-ranges",
        "access-control-allow-origin",
        "content-range",
        "content-type",
        "etag",
        "retry-after",
        "x-content-type-options",
    ];
    let mut parts = Vec::new();
    for name in names {
        if let Some(value) = headers.get(name) {
            parts.push(format!("{name}={value:?}"));
        }
    }
    parts.join(",")
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

fn module_root() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2)?;
    (root.join("go.mod").is_file() && root.join("cmd/vod/main.go").is_file())
        .then(|| root.to_path_buf())
}

fn corpus_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("VOD_TEST_CORPUS").map(PathBuf::from)?;
    dir.join(ATTACHMENT).is_file().then_some(dir)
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

fn build_go_oracle(root: &Path, dir: &Path) -> PathBuf {
    std::fs::write(
        dir.join("go.mod"),
        format!(
            "module failbodyprobe\n\ngo 1.26\n\nrequire github.com/kownip/vod v0.0.0\n\nreplace github.com/kownip/vod => {}\n",
            root.display()
        ),
    )
    .expect("write go.mod");
    std::fs::copy(root.join("go.sum"), dir.join("go.sum")).expect("copy go.sum");
    std::fs::write(dir.join("main.go"), GO_PROGRAM).expect("write main.go");
    let binary = dir.join("failbodyprobe");
    let output = Command::new("go")
        .args(["build", "-o"])
        .arg(&binary)
        .arg(".")
        .current_dir(dir)
        .output()
        .expect("run go build");
    assert!(
        output.status.success(),
        "go build of the failBody oracle failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    binary
}

/// One scenario, shared by both implementations.
struct Scenario {
    name: &'static str,
    method: &'static str,
    mode: Option<FailMode>,
    range: Option<&'static str>,
    if_none_match: bool,
}

const SCENARIOS: [Scenario; 11] = [
    Scenario {
        name: "get_error",
        method: "GET",
        mode: Some(FailMode::Error),
        range: None,
        if_none_match: false,
    },
    Scenario {
        name: "get_range_error",
        method: "GET",
        mode: Some(FailMode::Error),
        range: Some("bytes=0-3"),
        if_none_match: false,
    },
    Scenario {
        name: "get_tail_error",
        method: "GET",
        mode: Some(FailMode::Error),
        range: Some("tail"),
        if_none_match: false,
    },
    Scenario {
        name: "head_error",
        method: "HEAD",
        mode: Some(FailMode::Error),
        range: None,
        if_none_match: false,
    },
    Scenario {
        name: "get_short",
        method: "GET",
        mode: Some(FailMode::Short),
        range: None,
        if_none_match: false,
    },
    Scenario {
        name: "get_range_short",
        method: "GET",
        mode: Some(FailMode::Short),
        range: Some("bytes=2-5"),
        if_none_match: false,
    },
    Scenario {
        name: "get_if_none_match",
        method: "GET",
        mode: Some(FailMode::Error),
        range: None,
        if_none_match: true,
    },
    Scenario {
        name: "get_416",
        method: "GET",
        mode: Some(FailMode::Error),
        range: Some("bytes=999999999-"),
        if_none_match: false,
    },
    Scenario {
        name: "get_ok",
        method: "GET",
        mode: None,
        range: None,
        if_none_match: false,
    },
    Scenario {
        name: "get_range_ok",
        method: "GET",
        mode: None,
        range: Some("bytes=1-12"),
        if_none_match: false,
    },
    Scenario {
        name: "head_ok",
        method: "HEAD",
        mode: None,
        range: None,
        if_none_match: false,
    },
];

fn engine_over(source: Arc<dyn Source>, events: Arc<Mutex<Vec<RequestEvent>>>) -> Engine {
    new(Options {
        source: Some(source),
        hooks: Hooks {
            on_request: Some(Arc::new(move |event: &RequestEvent| {
                events.lock().unwrap().push(event.clone());
            })),
            ..Default::default()
        },
        logger: Some(vod::transcode::log::Logger::discard()),
        close_timeout: Duration::from_secs(2),
        ..Default::default()
    })
    .expect("vod engine")
}

fn rust_rows(root: &Path) -> Vec<String> {
    let read_engine = new(Options {
        root: root.to_string_lossy().into_owned(),
        logger: Some(vod::transcode::log::Logger::discard()),
        ..Default::default()
    })
    .expect("probe engine");
    let info = read_engine
        .probe(&Context::background(), ATTACHMENT)
        .expect("probe the attachment item");
    let attachment = info
        .extra
        .as_ref()
        .and_then(|extra| extra.attachments.first())
        .expect("corpus file has an attachment")
        .clone();
    read_engine.close().expect("close probe engine");

    let mut rows = Vec::new();
    for scenario in &SCENARIOS {
        let source: Arc<dyn Source> = match scenario.mode {
            Some(mode) => Arc::new(FailingSource {
                inner: DirSource::new(root.to_string_lossy().into_owned()),
                only: ATTACHMENT.as_bytes().to_vec(),
                from: attachment.offset,
                to: attachment.offset + attachment.size_bytes,
                mode,
            }),
            None => Arc::new(DirSource::new(root.to_string_lossy().into_owned())),
        };
        let events = Arc::new(Mutex::new(Vec::new()));
        let engine = engine_over(source, events.clone());
        let handler = engine.handler();
        let mut request = Request {
            method: scenario.method.into(),
            path: format!("/hls/{ATTACHMENT}/attachment-0"),
            ..Default::default()
        };
        if let Some(range) = scenario.range {
            let value = if range == "tail" {
                format!("bytes={}-", attachment.size_bytes - 1)
            } else {
                range.to_string()
            };
            request.headers.insert("range", value.into_bytes());
        }
        if scenario.if_none_match {
            request.headers.insert("if-none-match", b"*".to_vec());
        }
        let (response, completion) = handler.serve(&request);
        // The transport accepted the whole page it was given, which is what a
        // failBody response must ignore: Go discards http.Error's result.
        completion
            .expect("a parsed route has a completion")
            .complete_with(WriteOutcome::written(response.body.len() as i64));
        let event = events
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("the completion fired the hook");
        engine.close().expect("close engine");
        let error = event
            .err
            .as_ref()
            .map_or("nil".to_string(), |error| error.message().to_string());
        rows.push(format!(
            "{}|{}|{}|{}|{}|{}",
            scenario.name,
            event.status,
            event.bytes,
            error,
            header_line(&response.headers),
            hex(&response.body)
        ));
    }
    rows
}

#[test]
fn failed_attachment_read_matches_go() {
    // Builds and runs a Go oracle: hold one of the shared child slots.
    let _slot = vod_test_support::child_slot();
    let Some(root) = module_root() else {
        eprintln!("skipping failed_attachment_read_matches_go: Go module sources are not here");
        return;
    };
    let Some(corpus) = corpus_dir() else {
        eprintln!(
            "skipping failed_attachment_read_matches_go: set VOD_TEST_CORPUS to the corpus files"
        );
        return;
    };
    if !go_available() {
        eprintln!("skipping failed_attachment_read_matches_go: no Go toolchain");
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
    let go_rows: Vec<String> = String::from_utf8(output.stdout)
        .expect("oracle stdout")
        .lines()
        .map(str::to_string)
        .collect();
    let rust = rust_rows(&corpus);
    assert_eq!(
        go_rows.len(),
        SCENARIOS.len(),
        "the Go oracle reported every scenario"
    );
    assert_eq!(
        rust, go_rows,
        "failBody status, event and wire answer must match Go row by row"
    );
}
