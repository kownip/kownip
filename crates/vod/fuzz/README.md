# vod fuzz harnesses

Seven targets are ports of the Go native fuzz targets:

| Go target | libFuzzer target | Input |
|---|---|---|
| `mp4.FuzzMP4` | `FuzzMP4` | raw MP4 bytes |
| `mkv.FuzzMKV` | `FuzzMKV` | raw Matroska bytes |
| `mkv.FuzzMKVExtra` | `FuzzMKVExtra` | raw Matroska bytes |
| `ebml.FuzzEBML` | `FuzzEBML` | raw EBML bytes |
| `subtitles.FuzzBuildASSFile` | `FuzzBuildASSFile` | `start_ms i64 LE`, `duration_ms i64 LE`, `codec_private_len u32 LE`, codec private, payload |
| `subtitles.FuzzConverters` | `FuzzConverters` | kind byte (`% 3` = SRT/ASS/WebVTT), blocks with 0x1e between two |
| `subtitles.FuzzBuildPGSFile` | `FuzzBuildPGSFile` | `start_ms i64 LE`, Matroska display-set segments |

The others go through the engine, as a request does (`src/serve.rs`):

| Target | Input | What it reaches |
|---|---|---|
| `FuzzServe` | a file | a request of each kind and the probe. A Matroska file is loaded whole and through its Cues; the seeds have header stripping, zlib and laces |
| `FuzzRequest` | a path, and after a newline a `Range` value | the router and the HLS and DASH names, on two small files |
| `FuzzMoov` | a `moov` box | the compressed movie box (`cmov`/`cmvd`) |
| `FuzzIndex` | the field stream of a stored index | the index decoder, and requests that use what it gives |
| `FuzzWebVTT` | a `.vtt` file | the WebVTT parser and a segment of it |

Their media seeds are 1 s of ffmpeg test patterns and tones.

The assertions live once in `src/lib.rs`; the targets and the smoke driver call
the same functions. Every ported target keeps the Go containment argument in a
comment on its check function and preserves the Go seeds under
`seeds/<target>/` (raw bytes). The MP4/MKV files are decoded byte-for-byte from
`internal/*/testdata/fuzz`; the tuple targets are framed as documented above;
`FuzzMKVExtra`'s three in-code seeds are rebuilt byte-for-byte by
`generated_seeds` from ports of the Go `testEBML`/`richFile` helpers, and the
`lib` test `mkv_extra_generated_seeds_match_the_checked_in_files` proves the
checked-in copies agree and still parse to the fixture Go's `checkRichExtra`
asserts.

## Run

Coverage-guided (nightly + `cargo install cargo-fuzz`):

```sh
cd fuzz
cargo +nightly fuzz run FuzzMKV corpus/FuzzMKV seeds/FuzzMKV -- -max_len=262144
```

CI runs each target for 60 s with `-rss_limit_mb=512 -timeout=5`. ASan keeps freed
memory, so that limit needs `ASAN_OPTIONS=quarantine_size_mb=16`.

A bounded smoke run (stable toolchain, deterministic mutations over the seed
corpus, no libFuzzer):

```sh
cargo run --release --bin fuzz_smoke -- 100000          # all targets
cargo run --release --bin fuzz_smoke -- --write-seeds seeds   # regenerate FuzzMKVExtra seeds
cargo run --release --bin fuzz_smoke -- FuzzMP4         # one target
VOD_FUZZ_ITERS=50000 VOD_FUZZ_SEED=7 cargo run --release --bin fuzz_smoke
```

Failures write the offending input to `target/fuzz-failures/` and exit 1. The
smoke driver replays every seed unchanged before mutating, so a stale or broken
seed is reported without relying on the mutator.
