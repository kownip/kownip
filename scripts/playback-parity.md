# The playback parity check

`crates/moss/tests/playback_parity.rs` compares what the Rust port serves on
`/video/` with what Go moss serves for the same files and the same playback
starts. It is skipped when `MOSS_TEST_CORPUS` is unset:

```sh
MOSS_TEST_CORPUS=/Users/littlerandom/development/kownip/vod/tests/corpus/files \
  cargo test -p moss --test playback_parity
```

The Go answers are in `crates/moss/tests/fixtures/playback_go.json`. Both sides
copy `avc_aac.mkv` and `avc_aac_subs.mkv` from the corpus into a temporary
library (never writing into the corpus), scan it, start playback for four
profiles, follow the signed links and record the status, `Content-Type` and
SHA-256 of the body for:

| case | profile | requests |
|---|---|---|
| `hls-fmp4` | hls + fmp4 | master, media playlist, init, one segment |
| `hls-mpegts` | hls + mpegts | master, media playlist, one segment |
| `dash-fmp4` | dash + fmp4 | manifest, init, one segment |
| `subtitle` | hls + fmp4, subtitles on (eng) | master, media, init, segment, the subtitle document |

Nothing random is recorded: ids, tokens and timestamps never reach the file.

## Re-recording the Go fixture

The fixture comes from `parity/gotools/playbackdump`, which builds the real Go
server (handoff section 4: the untracked `go.work` is required) and drives it
over `httptest`:

```sh
go build -o /tmp/playbackdump ./parity/gotools/playbackdump
/tmp/playbackdump /Users/littlerandom/development/kownip/vod/tests/corpus/files \
  crates/moss/tests/fixtures/playback_go.json
```

Re-record when the vod corpus changes or when Go moss's playback answers change;
a Rust failure that names one case, role and hash is the signal.

To inspect the Rust side's own answers, set `MOSS_PLAYBACK_DUMP`:

```sh
MOSS_TEST_CORPUS=… MOSS_PLAYBACK_DUMP=/tmp/playback_rust.json \
  cargo test -p moss --test playback_parity
```
