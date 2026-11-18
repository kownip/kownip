//! Byte-for-byte comparison against the Go oracle.
//!
//! `go run` compiles a tiny program that uses the standard library's
//! `compress/zlib` exactly as `internal/httpx/indexblob.go` does. For every
//! input the test asserts:
//!
//! - Rust's zlib bytes equal Go's, byte for byte;
//! - Go's `zlib.NewReader` decodes Rust's bytes back to the input;
//! - Rust's `flate2` decoder decodes Go's bytes back to the input.
//!
//! The checked-in known-answer vectors run even without a Go toolchain.

use super::{zlib_compress, zlib_compress_level, zlib_decompress_exact, ZlibError};

const GO_PROG: &str = r#"package main

import (
	"bufio"
	"bytes"
	"compress/zlib"
	"encoding/binary"
	"io"
	"os"
	"strconv"
)

func main() {
	level := -1
	if len(os.Args) > 1 {
		level, _ = strconv.Atoi(os.Args[1])
	}
	in := bufio.NewReaderSize(os.Stdin, 1<<20)
	out := bufio.NewWriterSize(os.Stdout, 1<<20)
	defer out.Flush()
	var hdr [4]byte
	for {
		if _, err := io.ReadFull(in, hdr[:]); err != nil {
			return
		}
		plain := make([]byte, binary.LittleEndian.Uint32(hdr[:]))
		if _, err := io.ReadFull(in, plain); err != nil {
			panic(err)
		}
		if _, err := io.ReadFull(in, hdr[:]); err != nil {
			panic(err)
		}
		rust := make([]byte, binary.LittleEndian.Uint32(hdr[:]))
		if _, err := io.ReadFull(in, rust); err != nil {
			panic(err)
		}

		var comp bytes.Buffer
		var zw *zlib.Writer
		if level < 0 {
			zw = zlib.NewWriter(&comp)
		} else {
			var err error
			zw, err = zlib.NewWriterLevel(&comp, level)
			if err != nil {
				panic(err)
			}
		}
		if _, err := zw.Write(plain); err != nil {
			panic(err)
		}
		if err := zw.Close(); err != nil {
			panic(err)
		}

		status := byte(0)
		zr, err := zlib.NewReader(bytes.NewReader(rust))
		if err != nil {
			status = 2
		} else {
			got, err := io.ReadAll(zr)
			if err != nil || !bytes.Equal(got, plain) {
				status = 1
			}
			zr.Close()
		}

		binary.LittleEndian.PutUint32(hdr[:], uint32(comp.Len()))
		out.WriteByte(status)
		out.Write(hdr[:])
		out.Write(comp.Bytes())
	}
}
"#;

pub(crate) const GO_INFLATE_PROG: &str = r#"package main

import (
	"bufio"
	"bytes"
	"compress/zlib"
	"encoding/binary"
	"io"
	"os"
)

func main() {
	in := bufio.NewReaderSize(os.Stdin, 1<<20)
	out := bufio.NewWriterSize(os.Stdout, 1<<20)
	defer out.Flush()
	var hdr [4]byte
	for {
		if _, err := io.ReadFull(in, hdr[:]); err != nil {
			return
		}
		z := make([]byte, binary.LittleEndian.Uint32(hdr[:]))
		if _, err := io.ReadFull(in, z); err != nil {
			panic(err)
		}
		if _, err := io.ReadFull(in, hdr[:]); err != nil {
			panic(err)
		}
		want := binary.LittleEndian.Uint32(hdr[:])
		buf := make([]byte, want)
		kind := byte(0)
		msg := ""
		zr, err := zlib.NewReader(bytes.NewReader(z))
		if err != nil {
			kind = 1
			msg = err.Error()
		} else {
			if _, err = io.ReadFull(zr, buf); err != nil {
				kind = 2
				msg = err.Error()
			}
			zr.Close()
		}
		binary.LittleEndian.PutUint32(hdr[:], uint32(len(msg)))
		out.WriteByte(kind)
		out.Write(hdr[:])
		out.WriteString(msg)
		if kind == 0 {
			binary.LittleEndian.PutUint32(hdr[:], uint32(len(buf)))
			out.Write(hdr[:])
			out.Write(buf)
		}
	}
}
"#;

struct GoOracle {
    dir: tempfile::TempDir,
}

impl GoOracle {
    pub(crate) fn new() -> Option<Self> {
        let ok = std::process::Command::new("go")
            .arg("version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            return None;
        }
        let dir = tempfile::tempdir().ok()?;
        std::fs::write(dir.path().join("main.go"), GO_PROG).ok()?;
        std::fs::write(dir.path().join("inflate.go"), GO_INFLATE_PROG).ok()?;
        Some(Self { dir })
    }

    /// Returns (Go zlib bytes, status of Go's read-back of the Rust bytes) per
    /// record.
    pub(crate) fn run(
        &self,
        level: Option<i32>,
        records: &[(Vec<u8>, Vec<u8>)],
    ) -> Vec<(Vec<u8>, u8)> {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let mut child = Command::new("go")
            .arg("run")
            .arg(self.dir.path().join("main.go"))
            .args(level.map(|l| l.to_string()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("go run starts");
        let stdin = child.stdin.take().unwrap();
        let mut input = Vec::new();
        for (plain, rust) in records {
            input.extend_from_slice(&(plain.len() as u32).to_le_bytes());
            input.extend_from_slice(plain);
            input.extend_from_slice(&(rust.len() as u32).to_le_bytes());
            input.extend_from_slice(rust);
        }
        // Write and read concurrently: the child can fill the stdout pipe
        // while we are still feeding it stdin.
        let writer = std::thread::spawn(move || {
            let mut stdin = stdin;
            stdin.write_all(&input).unwrap();
        });
        let out = child.wait_with_output().unwrap();
        writer.join().unwrap();
        assert!(out.status.success(), "go oracle failed: {:?}", out.status);

        let mut results = Vec::new();
        let mut off = 0usize;
        while off < out.stdout.len() {
            let status = out.stdout[off];
            off += 1;
            let len = u32::from_le_bytes(out.stdout[off..off + 4].try_into().unwrap()) as usize;
            off += 4;
            results.push((out.stdout[off..off + len].to_vec(), status));
            off += len;
        }
        assert_eq!(results.len(), records.len());
        results
    }
}

fn lcg_bytes(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed;
    (0..n)
        .map(|_| {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (x >> 33) as u8
        })
        .collect()
}

/// Inputs chosen for representative content and for the encoder's structural
/// boundaries (empty, short literals, matches, the 64 KiB window slide, block
/// token cap, stored-block crossover).
fn inputs() -> Vec<(String, Vec<u8>)> {
    let mut cases: Vec<(String, Vec<u8>)> = vec![
        ("empty".into(), Vec::new()),
        ("one_zero".into(), vec![0]),
        ("one_a".into(), b"a".to_vec()),
        ("one_ff".into(), vec![255]),
        ("abc".into(), b"abc".to_vec()),
        ("hello".into(), b"hello world".to_vec()),
        (
            "pangram".into(),
            b"the quick brown fox jumps over the lazy dog".to_vec(),
        ),
        (
            "text_1152".into(),
            b"the quick brown fox jumps over the lazy dog. ".repeat(24),
        ),
        ("zeros_300".into(), vec![0; 300]),
        ("a_300".into(), b"a".repeat(300)),
        ("abab_4096".into(), b"ab".repeat(2048)),
        (
            "all_bytes_1024".into(),
            (0..1024).map(|i| i as u8).collect(),
        ),
        (
            "all_bytes_65536".into(),
            (0..65536).map(|i| i as u8).collect(),
        ),
        ("zeros_65536".into(), vec![0; 65536]),
        ("zeros_131072".into(), vec![0; 131072]),
    ];
    // Mixtures of runs and noise exercise both the match inserter and the
    // literal path.
    for &n in &[
        2usize, 3, 4, 5, 7, 8, 15, 16, 17, 31, 32, 63, 64, 117, 118, 127, 128, 129, 255, 256, 258,
        259, 511, 512, 1023,
    ] {
        cases.push((format!("noise_{n}"), lcg_bytes(n, n as u64)));
    }
    for &n in &[
        16383usize, 16384, 16385, 32767, 32768, 32769, 65273, 65274, 65275, 65534, 65535, 65536,
        65537, 65574, 65575, 65576, 131071, 131072, 131073, 200000,
    ] {
        cases.push((format!("mixed_{n}"), mixed(n, n as u64)));
    }
    cases.push(("mixed_slide".into(), mixed(300_000, 9)));
    cases
}

/// Runs of compressible bytes with periodic noise, to move through the window
/// slide and the max-token block boundaries with many matches.
fn mixed(n: usize, seed: u64) -> Vec<u8> {
    let noise = lcg_bytes(n, seed);
    let mut out = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        let run = ((i * 7 + seed as usize) % 300) + 1;
        let end = (i + run).min(n);
        if i % 997 < 700 {
            let b = b'a' + (i % 23) as u8;
            out.resize(end, b);
        } else {
            out.extend_from_slice(&noise[i..end]);
        }
        i = end;
    }
    out
}

#[test]
fn zlib_bytes_match_go_across_representative_and_boundary_inputs() {
    // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(oracle) = GoOracle::new() else {
        eprintln!("skipping Go oracle comparison: go toolchain not found");
        return;
    };
    let cases = inputs();
    let records: Vec<(Vec<u8>, Vec<u8>)> = cases
        .iter()
        .map(|(_, data)| (data.clone(), zlib_compress(data)))
        .collect();
    let results = oracle.run(None, &records);
    for (((name, data), (_, rust)), (go, status)) in
        cases.iter().zip(records.iter()).zip(results.iter())
    {
        assert_eq!(
            status, &0,
            "{name}: Go could not read the Rust stream back to the input"
        );
        assert_eq!(
            rust,
            go,
            "{name}: zlib bytes differ (rust {} bytes, go {} bytes)",
            rust.len(),
            go.len()
        );
        // Rust reads Go's bytes (cross-read, decode side): both the flate2
        // backend used for index decoding and the Go-compatible decoder.
        let mut decoder = flate2::read::ZlibDecoder::new(go.as_slice());
        let mut decoded = Vec::new();
        std::io::Read::read_to_end(&mut decoder, &mut decoded).unwrap();
        assert_eq!(&decoded, data, "{name}: flate2 could not decode Go bytes");
        assert_eq!(
            &zlib_decompress_exact(go, data.len()).unwrap(),
            data,
            "{name}: Go-compatible decoder could not decode Go bytes"
        );
        assert_eq!(
            &zlib_decompress_exact(rust, data.len()).unwrap(),
            data,
            "{name}: Go-compatible decoder could not decode Rust bytes"
        );
    }
}

#[test]
fn every_ported_level_matches_go() {
    // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(oracle) = GoOracle::new() else {
        eprintln!("skipping Go oracle levels: go toolchain not found");
        return;
    };
    let data = b"the quick brown fox jumps over the lazy dog. ".repeat(40);
    for level in [2i32, 3, 4, 5, 6, 7, 8, 9] {
        let rust = zlib_compress_level(&data, level).unwrap();
        let results = oracle.run(Some(level), &[(data.clone(), rust.clone())]);
        assert_eq!(results[0].1, 0, "level {level}: Go read-back failed");
        assert_eq!(rust, results[0].0, "level {level}: zlib bytes differ");
    }
}

/// Go's own output for a few inputs, recorded from the oracle. These run even
/// when no Go toolchain is installed, so a regression cannot slip through.
#[test]
fn known_answer_vectors_match_go() {
    // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let all_bytes: Vec<u8> = (0..1024).map(|i| i as u8).collect();
    let text = b"the quick brown fox jumps over the lazy dog. ".repeat(24);
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("empty", Vec::new(), "789c010000ffff00000001"),
        ("one_a", b"a".to_vec(), "789c4a04040000ffff00620062"),
        ("abc", b"abc".to_vec(), "789c4a4c4a06040000ffff024d0127"),
        (
            "hello",
            b"hello world".to_vec(),
            "789cca48cdc9c95728cf2fca4901040000ffff1a0b045d",
        ),
        (
            "pangram",
            b"the quick brown fox jumps over the lazy dog".to_vec(),
            "789c2ac94855282ccd4cce56482aca2fcf5348cbaf50c82acd2d2856c82f4b2d520049e72456552aa4e4a703020000ffff613c0ffa",
        ),
        ("run_300_a", b"a".repeat(300), "789c4a1c05440340000000ffffd8a871ad"),
        (
            "all_bytes_1024",
            all_bytes,
            "789c6260646266616563e7e0e4e2e6e1e5e3171014121611151397909492969195935750545256515553d7d0d4d2d6d1d5d33730343236313533b7b0b4b2b6b1b5b37770747276717573f7f0f4f2f6f1f5f30f080c0a0e090d0b8f888c8a8e898d8b4f484c4a4e494d4bcfc8cccacec9cdcb2f282c2a2e292d2bafa8acaaaea9adab6f686c6a6e696d6befe8eceaeee9edeb9f3071d2e42953a74d9f3173d6ec3973e7cd5fb070d1e2254b972d5fb172d5ea356bd7addfb071d3e62d5bb76ddfb173d7ee3d7bf7ed3f70f0d0e123478f1d3f71f2d4e93367cf9dbf70f1d2e52b57af5dbf71f3d6ed3b77efdd7ff0f0d1e3274f9f3d7ff1f2d5eb376fdfbdfff0f1d3e72f5fbf7dfff1f3d7ef3f7ffffd1ff5ffa8ff47b2ff01010000ffffe4c9fe10",
        ),
        (
            "text_1152",
            text,
            "789c2ac94855282ccd4cce56482aca2fcf5348cbaf50c82acd2d2856c82f4b2d520049e72456552aa4e4a7eb298c2a1e553caa785471ba9e02200000ffff0bba86b8",
        ),
    ];
    for (name, data, want) in cases {
        let got = zlib_compress(&data);
        assert_eq!(hex(&got), want, "{name}");
    }
}

fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for byte in b {
        s.push_str(&format!("{byte:02x}"));
    }
    s
}

impl GoOracle {
    /// For each (zlib bytes, wanted length): run Go's `zlib.NewReader` +
    /// `io.ReadFull`, reporting the error class, Go's message and the data.
    pub(crate) fn run_inflate(&self, records: &[(Vec<u8>, usize)]) -> Vec<GoInflate> {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let mut child = Command::new("go")
            .arg("run")
            .arg(self.dir.path().join("inflate.go"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("go run inflate starts");
        let stdin = child.stdin.take().unwrap();
        let mut input = Vec::new();
        for (z, want) in records {
            input.extend_from_slice(&(z.len() as u32).to_le_bytes());
            input.extend_from_slice(z);
            input.extend_from_slice(&(*want as u32).to_le_bytes());
        }
        let writer = std::thread::spawn(move || {
            let mut stdin = stdin;
            stdin.write_all(&input).unwrap();
        });
        let out = child.wait_with_output().unwrap();
        writer.join().unwrap();
        assert!(
            out.status.success(),
            "go inflate oracle failed: {:?}",
            out.status
        );
        let mut results = Vec::new();
        let mut off = 0usize;
        while off < out.stdout.len() {
            let kind = out.stdout[off];
            off += 1;
            let len = u32::from_le_bytes(out.stdout[off..off + 4].try_into().unwrap()) as usize;
            off += 4;
            let msg = String::from_utf8_lossy(&out.stdout[off..off + len]).into_owned();
            off += len;
            let mut data = Vec::new();
            if kind == 0 {
                let n = u32::from_le_bytes(out.stdout[off..off + 4].try_into().unwrap()) as usize;
                off += 4;
                data = out.stdout[off..off + n].to_vec();
                off += n;
            }
            results.push(GoInflate { kind, msg, data });
        }
        assert_eq!(results.len(), records.len());
        results
    }
}

/// Go's `zlib.NewReader` + `io.ReadFull` outcome.
pub(crate) struct GoInflate {
    /// 0 = ok, 1 = NewReader error, 2 = read error.
    pub kind: u8,
    pub msg: String,
    pub data: Vec<u8>,
}

/// Compress each input with Go's level-6 zlib and report whether Go could
/// decode the supplied second stream back to the input. `None` when no Go
/// toolchain is installed, so callers can skip instead of failing.
pub(crate) fn go_zlib_roundtrip(records: &[(Vec<u8>, Vec<u8>)]) -> Option<Vec<(Vec<u8>, u8)>> {
    Some(GoOracle::new()?.run(None, records))
}

/// Diagnostics parity: every mutation of a valid zlib stream must fail (or
/// succeed) exactly as Go's `zlib.NewReader` + `io.ReadFull` does, including
/// the corrupted-input offset.
#[test]
fn decoder_errors_match_go_on_mutated_streams() {
    // Spawns a child process (Go oracle, helper or ffmpeg): one slot from
    // the shared child pool for the test's whole body.
    let _slot = crate::test_support::child_slot();
    let Some(oracle) = GoOracle::new() else {
        eprintln!("skipping Go inflate oracle: go toolchain not found");
        return;
    };
    let plains: Vec<Vec<u8>> = vec![
        b"the quick brown fox jumps over the lazy dog".to_vec(),
        (0..300).map(|i| (i % 7) as u8).collect(),
        lcg_bytes(1000, 42),
        mixed(5000, 7),
    ];
    let mut records: Vec<(Vec<u8>, usize)> = Vec::new();
    for plain in &plains {
        let good = zlib_compress(plain);
        let want = plain.len();
        records.push((good.clone(), want));
        records.push((good.clone(), want + 10));
        records.push((good.clone(), 0));
        for n in 0..good.len() {
            records.push((good[..n].to_vec(), want));
        }
        let step = (good.len() / 160).max(1);
        let mut i = 0;
        while i < good.len() {
            for bit in 0..8 {
                let mut z = good.clone();
                z[i] ^= 1 << bit;
                records.push((z, want));
            }
            i += step;
        }
        let mut x = 12345u64;
        for _ in 0..400 {
            let mut z = good.clone();
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
            let count = 1 + (x as usize % 3);
            for _ in 0..count {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
                let pos = (x as usize) % z.len();
                z[pos] = (x >> 32) as u8;
            }
            records.push((z, want));
        }
    }
    records.push((Vec::new(), 1));
    records.push((vec![0x78], 1));
    records.push((vec![0x78, 0x9d], 1));
    // Preset dictionary header (FDICT) with the empty dictionary id (1, which
    // Go accepts) and with a foreign id (rejected).
    let mut fdict = zlib_compress(b"dictionary test");
    fdict[1] = (fdict[1] & 0xc0) | 0x20;
    fdict[1] += (31 - (((fdict[0] as u16) << 8) | fdict[1] as u16) % 31) as u8;
    let mut empty_dict = fdict.clone();
    empty_dict.splice(2..2, 1u32.to_be_bytes());
    records.push((empty_dict, 15));
    let mut foreign = fdict.clone();
    foreign.splice(2..2, 0x1234_5678u32.to_be_bytes());
    records.push((foreign, 15));

    let go = oracle.run_inflate(&records);
    for (i, (z, want)) in records.iter().enumerate() {
        match (zlib_decompress_exact(z, *want), go[i].kind) {
            (Ok(out), 0) => assert_eq!(out, go[i].data, "case {i}: output differs"),
            (Err(ZlibError::Open(m)), 1) => {
                assert_eq!(m, go[i].msg, "case {i}: open error differs")
            }
            (Err(ZlibError::Read(m)), 2) => {
                assert_eq!(m, go[i].msg, "case {i}: read error differs")
            }
            (got, kind) => panic!(
                "case {i}: class mismatch: got {got:?}, Go kind {kind} msg {:?}",
                go[i].msg
            ),
        }
    }
}
