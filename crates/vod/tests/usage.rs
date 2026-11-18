//! `-h` is Go's generated `flag` usage, not a hand-written line, and flag
//! errors take the flag package's exit status.
//!
//! Go's `flag.Parse` prints `Usage of <os.Args[0]>:` and `PrintDefaults` to
//! stderr, then exits 0 for `-h`/`-help` (the undefined special case) and 2 for
//! a bad flag, a missing value or a value its `Set` rejects. The port used to
//! print a two-line `usage:` blurb and exit 2 for `-h`.
//!
//! The Go output was compared byte for byte when the port was made (git tag
//! `go-final`); the rows here pin the exit status and the usage format.
#![cfg(unix)]

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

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
fn help_and_flag_errors_use_the_flag_format() {
    // Runs the CLI binary once per case.
    let _slot = vod::test_support::child_slot();
    let rust = Path::new(env!("CARGO_BIN_EXE_vod"));
    // The invoked name is used verbatim: a relative path with a directory.
    let arg0 = "./vod";

    for (label, args) in CASES {
        let got = run(rust, arg0, args);
        // `-h`/`-help`/`--help` exit 0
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
}
