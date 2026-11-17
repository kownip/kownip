//! `-h` is Go's generated `flag` usage, not a hand-written line, and flag
//! errors take the flag package's exit status.
//!
//! Go's `flag.Parse` prints `Usage of <os.Args[0]>:` and `PrintDefaults` to
//! stderr, then exits 0 for `-h`/`-help` (the undefined special case) and 2 for
//! a bad flag, a missing value or a value its `Set` rejects. The port used to
//! print a two-line `usage:` blurb and exit 2 for `-h`.
//!
//! Every row is compared byte-for-byte with `go build ./cmd/vod` from the same
//! tree, with the same invoked program name (`argv[0]`) for both.
#![cfg(unix)]

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn module_root() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2)?;
    (root.join("go.mod").is_file() && root.join("cmd/vod/main.go").is_file())
        .then(|| root.to_path_buf())
}

fn go_toolchain() -> bool {
    Command::new("go")
        .arg("version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn build_go_oracle(root: &Path, dir: &Path) -> PathBuf {
    let binary = dir.join("vod-go");
    let output = Command::new("go")
        .args(["build", "-o"])
        .arg(&binary)
        .arg("./cmd/vod")
        .current_dir(root)
        .output()
        .expect("run go build");
    assert!(
        output.status.success(),
        "go build ./cmd/vod failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    binary
}

struct Output {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

/// Run a binary with a chosen `argv[0]`, so both implementations print the
/// same `Usage of ...` name.
fn run(binary: &Path, arg0: &str, args: &[&str]) -> Output {
    let output = Command::new(binary)
        .arg0(arg0)
        .args(args)
        .output()
        .unwrap_or_else(|error| panic!("spawn {}: {error}", binary.display()));
    Output {
        code: output.status.code(),
        stdout: output.stdout,
        stderr: output.stderr,
    }
}

const CASES: &[(&str, &[&str])] = &[
    ("-h", &["-h"]),
    ("-help", &["-help"]),
    ("--help", &["--help"]),
    ("undefined flag", &["-bogus"]),
    ("invalid uint", &["-segment-duration", "nope"]),
    ("invalid duration", &["-revalidate", "nope"]),
    ("missing value", &["-root"]),
];

#[test]
fn help_and_flag_errors_match_go() {
    // Runs the CLI binary once per case, plus the Go oracle build.
    let _slot = vod_test_support::child_slot();
    let rust = Path::new(env!("CARGO_BIN_EXE_vod"));
    // The invoked name is used verbatim: a relative path with a directory.
    let arg0 = "./vod";

    for (label, args) in CASES {
        let got = run(rust, arg0, args);
        // Pinned regardless of a Go toolchain: `-h`/`-help`/`--help` exit 0
        // with the generated usage; every error exits 2.
        let want_code = if *label == "-h" || *label == "-help" || *label == "--help" {
            0
        } else {
            2
        };
        assert_eq!(got.code, Some(want_code), "{label}");
        assert!(got.stdout.is_empty(), "{label} wrote to stdout");
        let stderr = String::from_utf8_lossy(&got.stderr);
        assert!(
            stderr.starts_with(&format!("Usage of {arg0}:\n"))
                || stderr.contains(&format!("\nUsage of {arg0}:\n")),
            "{label}: invoked name missing from usage:\n{stderr}"
        );
        assert!(
            stderr.contains("  -close-timeout duration\n"),
            "{label}: generated flag list missing:\n{stderr}"
        );
    }

    let Some(root) = module_root() else {
        eprintln!("Go sources are not here; the Go half was skipped");
        return;
    };
    if !go_toolchain() {
        eprintln!("no Go toolchain; the Go half was skipped");
        return;
    }
    let work = tempfile::tempdir().expect("tempdir");
    let go = build_go_oracle(&root, work.path());

    for (label, args) in CASES {
        let rust_output = run(rust, arg0, args);
        let go_output = run(&go, arg0, args);
        assert_eq!(rust_output.code, go_output.code, "{label}: exit status");
        assert_eq!(rust_output.stdout, go_output.stdout, "{label}: stdout");
        assert_eq!(
            rust_output.stderr, go_output.stderr,
            "{label}: stderr must be Go's flag output byte for byte"
        );
    }
}
