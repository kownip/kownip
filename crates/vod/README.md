# vod

A video-on-demand engine in Rust. It serves HLS and DASH from MP4, MKV and WebM
files by **remuxing**: compressed frames are copied out of the source, never
re-encoded. An optional transcode mode re-encodes to H.264/AAC HLS (MPEG-TS or
fMP4) on demand, segment by segment, when ffmpeg is configured. It is both a CLI
(`vod`) and a library crate (`vod`) that the moss media server embeds.

The output is byte-verified against the pinned nginx-vod-module reference
(`reference/nginx-vod-module`, see `docs/parity-report.md`). The original Go
implementation was removed; it lives at git tag `go-final`.

## Build and run

Install the toolchain pinned by `rust-toolchain.toml`, then:

```bash
cargo build --locked --release
target/release/vod --help
target/release/vod --root /srv/media --listen 127.0.0.1:8000
```

Ask for what a player asks for:

```bash
# URL grammar: /<hls|hlsfmp4|dash>/<id>/<artifact>
curl -s http://127.0.0.1:8000/hls/avc_aac.mp4/master.m3u8
curl -s http://127.0.0.1:8000/hls/avc_aac.mp4/index-v1-a1.m3u8
curl -o seg1.ts http://127.0.0.1:8000/hls/avc_aac.mp4/seg-1-v1-a1.ts
```

Manifests contain only relative URLs, so they work behind any mount path or TLS
terminator. The binary also accepts the older `/local/<proto>/content/<id>/<x>`
grammar as a compatibility shim.

Flags (see `--help` for all): `-root`, `-listen`, `-segment-duration`,
`-revalidate`, `-index-db` (SQLite file for the persistent MKV index),
`-close-timeout`, `-log-level`, `-ignore-edit-list` (off by default: MP4 edit
lists are honoured, by track, which differs from nginx-vod-module; see "Edit lists" in `docs/api.md`), and the transcode flags `-ffmpeg`,
`-transcode-storage`, `-transcode-dir`, `-transcode-cache`, `-transcode-max`
and `-hwaccel*`.

Transcoding is off unless `-ffmpeg` names a binary. With it on, an HLS URL
carrying the `-q` token is encoded on demand:

```bash
target/release/vod --root tests/corpus/files -ffmpeg ffmpeg
curl -s http://127.0.0.1:8080/hls/avc_aac.mp4/master-v1-a1-qh480r1000.m3u8
```

## Embed it

Add `vod = { path = "../vod" }` (moss does this) and build an engine from the
library crate; `src/api` holds the embedding surface and `src/main.rs` is a
complete example.

## Test

```bash
make rust-check     # corpus verify, fmt, clippy, cargo test
make -C tests help  # reference, golden and corpus gates
```

`tests/README.md` describes the harness. The pinned media corpus is local; it
is not available in CI. Work to do is in `TODO.md`; deferred work in
`docs/backlog.md`.

## Documentation

- `docs/request-flow.md`: a guided tour from file to playing stream
- `docs/library.md`, `docs/api.md`: embedding guide and public API, written
  against the Go library (historical; the Rust API in `src/api` is current)
- `docs/rust-port-notes.md`: notes from the port (historical)

## Scope

MP4, Matroska/WebM and WebVTT side files are read; HLS (MPEG-TS and fMP4) and
DASH (fMP4 and WebM) are written. ffmpeg is needed only when transcoding is
enabled; transcoded output is H.264/AAC in HLS. No live, no DRM.
