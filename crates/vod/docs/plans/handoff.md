# Pass-off: turning `vod` into an importable video engine

Written 2026-10-21 for the next model/session. Read this first, then
`docs/plans/test-plan.md` and `~/development/kownip/vod-test/docs/plans/perf-test-plan.md`.

## 1. What this project is

A Go VOD remuxer (HLS TS/fMP4, DASH, WebVTT; MP4 + Matroska input, no re-encode)
ported from Kaltura's nginx-vod-module (`reference/`, AGPLv3, C). Goal: become
the **video engine** under a Plex/Jellyfin-style media server. The media server
is a library browser (users, libraries, watch data); vod owns everything about
video (probing, packaging, serving, later thumbnails and transcoding).

- Repo: `~/development/kownip/vod` (moved from `~/development/learning/vod-server`
  on 2026-10-21; the old path no longer exists).
- Module: `github.com/kownip/vod` (GitHub org `kownip`, NOT pushed yet, no remote).
- Exported package: `vod` at the **module root** (`vod.go`: `Options`, `New`). Everything
  else is under `internal/`. `cmd/vod` is a thin binary wrapper.
- Go 1.26. `git log`: HEAD `fed6d0c` (merge of "HLS playback fixes", authored by
  another agent called opencode). **Nothing from this session is committed.** Many
  files show as modified (import-path rewrite); new untracked: `snapshot_test.go`,
  `replace_test.go`, `testdata/`, `docs/plans/`, and an unexplained empty
  `.commandcode/` (created by subagent tooling; ask before deleting).
- Background docs: `CONTEXT.md` (how the reference works), `PLAN.md` (original port
  plan, still says `vodserver`: historical), `docs/library.md` (embedding guide),
  `docs/parity-report.md`, `docs/backlog.md`, `docs/request-flow.md`.

## 2. Owner decisions (do not re-litigate)

1. **Source, not Root.** The engine takes a `Source` interface that opens a media
   item by ID and returns a `File` (`io.ReaderAt` + `Size` + `ModTime`, plus a
   version/ETag for cache validation). `DirSource{Root}` is the built-in. This
   removes the flat-directory + hardlink workaround and gives a place for access
   control. URL grammar changes from `<file>` to `<id>`.
2. **Concern split.** vod = video; media server = library/users/watch data.
3. **Negotiation model.** The client reports what it can play; the media server
   (or client) chooses protocol/codec/packager; the engine advertises what it can
   and cannot do. Engine API: `Capabilities()` (static, versioned matrix of
   protocol x packager x codec, each tagged `Remux`/`Transcode`) and
   `CanServe(info, target) (Verdict)` (per-file check). Transcoding arrives later
   as a new `Mode` value, not a new method shape. The `Plan` type was dropped.
4. **Engine returns a location, the media server builds the link**
   (`Location(id, Target) (string, error)` returns a relative path). `Options.BaseURL`
   and `ManifestURL` were dropped.
5. **Manifests become relative-URL only** (no option flag). The HLS writers already
   support an empty base URL (`internal/hls`: `BaseURL ""` = relative; iframe
   playlists are already relative). DASH SegmentTemplate URLs must resolve against the
   MPD URL and the MPD must not contain a `BaseURL` element. This also lets the
   metadata cache stop keying on `r.Host` (`LoadAsset(host, mapped)` currently keys by
   host, which duplicates entries per Host header and lets a client fill the
   64-entry cache).
6. **Authorizer hook stays** (`func(r *http.Request, id string) error`): segment
   requests hit the handler directly, so the media server issues signed tokens and
   the engine verifies them. Metrics callbacks and typed errors
   (`ErrNotFound`, `ErrUnsupportedFormat`, `ErrUnsupportedCodec`) also planned.
7. **Library only for now.** `cmd/vod` stays as a wrapper for dev/testing.
8. **Parity tests against the nginx reference are retired.** Do not start the
   Docker oracles (:8001/:8002/:18080) or re-record parity goldens. Our own net is
   the Go snapshot suite (below). The Python harness under `tests/` stays in the repo
   as integration/verification tests and is not to be used for the new suites.
9. **Performance is not a priority yet.** A benchmark effort comes later via the
   `vod-test` repo; running the reference in Docker for the baseline is acceptable
   (the goal is trends, not extremes).
10. **AGPL question: deferred. Do not raise it.**
11. **Probe through the cache?** Planned: `Probe` bypasses (or uses a separate)
    serving cache so a library scan cannot evict hot assets.

### Proposed `vod.Engine` surface (sketch, not final; approve in `docs/api.md`)

```go
func New(opts Options) (*Engine, error)
func (e *Engine) Close() error
func (e *Engine) Handler() http.Handler
func (e *Engine) Probe(ctx, id) (*MediaInfo, error)          // tracks, RFC 6381 codecs, duration
func (e *Engine) Capabilities() Capabilities
func (e *Engine) CanServe(info *MediaInfo, t Target) (Verdict, error)
func (e *Engine) Location(id string, t Target) (string, error) // relative path only
func (e *Engine) Invalidate(id string)
type Options struct { Source Source; SegmentDurationMS uint64; CacheSize int;
    Authorizer Authorizer; Hooks Hooks; Logger *slog.Logger }
```

DTOs (`MediaInfo`, `Track`, `Target`, `Verdict`, `ClientProfile`, `Capabilities`) are
new flat structs with JSON tags, not re-exports of `internal/media`.

## 3. Open items (ask the owner)

- **The owner wants to make some changes to the project first** (said before the
  move). Ask what they are before writing the implementation plan.
- Thumbnails / subtitle extraction: should they move into vod (a thumbnail is a
  frame from the video)? `docs/library.md` currently says media server. Unanswered.
- Corpus size for perf work: default is "yes, but report the real total before
  generating the 2-hour files".
- Where Phase-T tests live: **decided, stay in this repo**.

## 4. Work status

| Item | State |
|---|---|
| Move + rename to `github.com/kownip/vod`, package at root | **Done**, `go build/vet/test ./...` all pass |
| Test plan (`docs/plans/test-plan.md`) | Done, includes lead-verified results (section 7) |
| T1 snapshot suite (`snapshot_test.go`, `testdata/snapshots/`) | **Done and verified** (672 cells) |
| T2 replaced-file tests (`replace_test.go`) | Done; 2 tests encode a **real bug** and are gated |
| Implementation plan for the library refactor | **NOT written yet** (next) |
| `vod-test` repo (`~/development/kownip/vod-test`) | Created (`git init`, files staged, not committed); perf plan written, nothing built |
| Regression plan for `vod-test` | Not written |

### The snapshot suite (the refactor's safety net)

`go test . -run TestHandlerSnapshots -count=1` compares 16 corpus fixtures x 42
request shapes (hls 17, hlsfmp4 9, dash 16) to `testdata/snapshots/index.json` plus
169 stored text bodies. `-update` re-records (this repo's own flag, because
`internal/testutil` registers `-update-goldens`). Requests use host `vod.test`, so
absolute URLs in manifests are in the snapshot; the relative-URL change must show up
as a reviewed diff. A missing corpus FAILS (set `VOD_ALLOW_NO_CORPUS=1` to skip;
`VOD_CORPUS_DIR` overrides the corpus path). Corpus: `make -C tests corpus`
(16 files in `tests/corpus/files`, gitignored; needs ffmpeg).

Pinned oddity: `dash/subs_en.vtt/manifest.mpd` is 200 (duration `PT0.000S`) but all
its init requests are 500 (`cannot synthesise stsd for media type 2`). Backlog
candidate, not fixed.

### The cache race (risk #1, measured)

`VOD_KNOWN_GAPS=1 go test -race . -run TestReplace -count=1` fails 2 tests:
- With validation OFF, a replaced file yields **hybrid segments** (old frame table +
  new bytes) because since C1 stages 1-2 sample bytes are re-read live from the path.
- With validation ON, a swap between `LoadAsset` (validates once) and the later read
  still yields hybrids: ~1-6 per ~4000 requests, every run.
By default these two are skipped (`replaceKnownGap`) so the suite stays green. Fix
direction (implementation stage 3): version-aware cache key from `File`, open the
file once per request and read through that handle (an atomic rename leaves the old
inode readable), refcount handles so `Invalidate` cannot close one mid-read, make
validation the default in the library. Then unskip both. Test 3 (same size + same
mtime) is skipped and its construction does not yet demonstrate the gap (flipping an
`mdat` byte leaves tables identical); it needs a same-size replacement with a
different `moov`.

## 5. Next steps (suggested order)

1. Ask the owner about the pending project changes; re-run `go test ./... -count=1`
   to confirm a green baseline (if the corpus is missing: `make -C tests corpus`).
2. Write `docs/api.md` with the exact exported declarations for approval
   (stage 0), then `docs/plans/implementation-plan.md`. Stages from the discussion:
   0 API spec; 1 (module path: done); 2 `Source`/`File`/`DirSource` refactor, cache
   re-keyed by ID, ID in URL grammar; 3 cache correctness (risk #1 above);
   4 `Probe` + `MediaInfo` (RFC 6381 codec strings from `internal/codec`);
   5 `Capabilities`/`CanServe` driven by ONE table that the handler also reads (the
   old 400 rules for VP9/Opus over HLS etc.), plus a Go test that `CanServe` agrees
   with the handler status for every corpus file; 6 relative URLs, `Authorizer`,
   hooks, typed errors; 7 wrap in `vod.Engine`, in-repo consumer test module.
3. Phase I tests are written test-first inside each stage (table in
   `docs/plans/test-plan.md` section 6): counting `Source` for Open calls, blocking
   `ReadAt` + `Invalidate` under `-race`, short-read `File`, `Authorizer` Range/HEAD
   statuses, `Probe` not evicting hot assets, MKV bytes read <= file size.
4. After the refactor: build `vod-test` (work items W1-W11 in its perf plan).

Blocking risks to carry into the implementation plan (from the regression
analysis): stale metadata/hybrid segments (above); closing a `File` mid-read;
per-segment `Source.Open` cost (cache the open file per item); URL grammar cutover;
capability-table drift; `ReadAt` short reads must error; MKV still reads the whole
file (C1 stage 2 changed frame offsets but verify the memory behaviour via `File`).

## 6. How the owner wants to work (preferences)

- **Subagents:** use paseo (`mcp__paseo__create_agent`, load with ToolSearch) with
  provider `commandcode/deepseek/deepseek-v4.1-flash`, `modeId: "build"`, for noisy
  tasks and for bounded implementation work. The model cannot be selected through
  the built-in Agent tool. **You are the orchestrator and verifier.** Process: write
  a detailed plan file (facts, files to create, acceptance commands, rules), launch
  independent items in parallel, then verify yourself: re-run acceptance commands,
  `git status/diff`, read tests for weakened assertions, mutation-check. Never accept
  a subagent report as verification. Reports get truncated: use `get_agent_activity`.
  Subagent rules: only create the listed files, no git add/commit/stash/checkout/
  reset, no formatting files they did not create, no network/Docker, never weaken
  an assertion.
- **Git:** do not commit or push unless asked. (In `vod-test` I staged files with
  `git add -A` once; nothing is committed anywhere.)
- **Decisions:** the owner answers open design questions in short messages; give a
  recommendation with trade-offs, then act. Do not re-derive settled decisions.
- **Pronouns:** use they/them for the user and anyone else unless stated.
- **Honesty about verification:** say what was run and what was not; this project
  has a history of claims that outran measurements (see `docs/parity-report.md` s7).

## 7. Environment notes and traps

- macOS (Darwin), zsh. **zsh does not word-split unquoted `$var`**: use `xargs` or
  arrays when passing file lists (this broke a `sed` run once).
- System Python is 3.9 and has no pytest. `uv` is installed (`~/.local/bin/uv`):
  use it for `vod-test` (Python >=3.11 pinned). `ffmpeg` and `docker` are installed;
  `wrk`/`vegeta`/`hey` are not.
- The shell's cwd can point at the deleted old path (`learning/vod-server`); if Bash
  refuses to run, start from an existing directory, or use file tools with absolute
  paths. Do not recreate the old directory.
- Claude memory for this project was copied to
  `~/.claude/projects/-Users-littlerandom-development-kownip-vod/memory/`.
- `gofmt -l` flags `internal/media/model.go` and `rescale_test.go`: pre-existing,
  not ours.
- Reference config (for the later perf work): `worker_processes 1`, metadata cache
  256m, mapping cache 5m, **response cache 32m** (warm manifests may be cache hits).
- `tests/corpus/make_real_fixture.sh` has a hard-coded path under
  `learning/hls-player`.

## 8. `vod-test` repo (separate, `~/development/kownip/vod-test`)

Black-box HTTP test container for any vod build; engine is **pytest** managed by
`uv`; two suites `perf/` and `regression/` sharing fixtures and a container layer
(`vodperf` package, async aiohttp/httpx client). Targets: `reference`,
`reference-mkv`, `port` (Dockerfile to be written there). Perf plan has 15 scenarios
(L1-L5 latency, T1-T3 throughput, C1-C4 concurrency, R1-R3 resources), a generated
ffmpeg corpus spec, A/A noise control, ratio-based baselines stamped with an
environment fingerprint, and work items W1-W11. Reference baseline is captured once.
Nothing is built yet.
