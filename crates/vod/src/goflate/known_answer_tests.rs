//! Go's `compress/zlib` output, pinned. The port writes index blobs that Go
//! readers (and old databases) must accept, so the bytes must not drift. The
//! live comparison against a Go build was removed with the Go code.

use super::zlib_compress;

/// Go's own output for a few inputs, recorded from `compress/zlib` (git tag
/// `go-final`); the port must keep producing the same bytes.
#[test]
fn zlib_output_matches_the_recorded_go_vectors() {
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
