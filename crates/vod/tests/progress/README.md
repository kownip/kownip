# H6 progress scoreboard (`tests/progress.py`)

One command that answers "how good is the port right now, and what changed
since yesterday?" — by **running the existing harness tools** and parsing
their verdicts. It reimplements nothing and invents no number: every count
below comes from a tool's own documented output in the same run.

```bash
python3 tests/progress.py --go-base http://127.0.0.1:8080
python3 tests/progress.py --go-base http://127.0.0.1:8080 --json /tmp/progress.json
python3 tests/progress.py --go-base http://127.0.0.1:8080 --update-baseline
```

## What it runs (collect, don't reimplement)

| Check | Rung | Tool entry point (documented) | Verdict source |
|---|---|---|---|
| `timing` | L0 | `verify_timing.py <url> --max-segments N --json` per fixture×protocol cell | `--json` `verdict`; rc==0 with no report file means the tool's own `SKIPPED` path (WebM, exits 0 before writing JSON) |
| `grammar` | L1 | `verify_grammar.py <url> --json` × 3 (hls/hlsfmp4/dash `avc_aac.mp4`) | `--json` `passed`/`failed` rule counts |
| `goldens` | L2 | `verify_goldens.py <go-base> tests/goldens/reference` | `MATCH`/`FAIL` lines + `goldens: matched M, failed F` |
| `differential` | L3 | `compare_servers.py --a <ref> --b <go>` (.mp4 fixtures only) | `differential: N/M ... PASS, K FAIL` + per-row `FAIL(`/`ERROR(`/`DIFFER(` scan for the detail list |
| `http` | meta | `verify_http.py --base <go> --json` (default reference flavour) | `--json` `passed`/`failed`/`skipped` |
| `selftest` | meta | `bash tests/selftest/run.sh` (`REF_URL` pointed at `--ref-base`) | `selftest: passed P, failed F` |
| `freshness` | meta | `check_freshness.py` | `OK - N file(s)` / `STALE: N file(s)` / `could not inspect` counts |
| `gotests` | meta | `cargo test --locked` | `N passed` vs `N failed` lines |

Fragility notes (stated, not hidden):

- `verify_goldens.py` and `compare_servers.py` have **no `--json`**. Their
  parsers are anchored to the documented summary lines (`^goldens:`,
  `^differential:`, `^MATCH`/`^FAIL`). If a tool rewords its output the
  check reports **UNMEASURED** ("output unparseable") — never a guessed
  pass. The per-row detail regexes only feed the human-readable note, never
  the counts (counts come from the summary line only).
- `timing` needs two skip rules that live in `tests/run_reference.sh`, not
  in any tool output, and applies them identically: `*nocues*` files are
  rejected by design (unknown Segment size), and HLS/HLS-fMP4 cells whose
  codecs fall outside the reference's request masks (`hls_accepts_video` /
  `hls_accepts_audio`) are skipped — a 400 there is correct behaviour, not
  a failure. Codecs are probed from the local corpus with `ffprobe`; if
  `ffprobe` is absent the mask is not applied and every cell is attempted
  (failures then show as failures, loudly). Any drift from
  `run_reference.sh`'s masks is a bug in this file.
- Counting unit is the **fixture×protocol cell** (14 media files × 3
  protos = 42 cells), so `timing` skips read higher than
  `run_reference.sh`'s file-level count (which counts `nocues` once, not
  per proto). The arithmetic is printed in the detail column; see below.
- `http` uses the default reference flavour deliberately, so the missing
  MPEG-TS muxer (M4) shows as FAIL rather than hiding in the `fmp4`
  flavour's `skips.json`. Skips stay visible either way.
- `differential` compares `.mp4` fixtures only, like the
  `check-differential-a` positive control: the faithful reference cannot
  read `.mkv` at all, and the MKV-enabled image carries the known last-GOP
  defect, so an MKV byte-diff would be red for reasons that are not the
  port's fault. MKV equivalence is covered by L0/L2 instead.

## Skip arithmetic (one rung, worked)

`timing` on the current tree: 42 cells = 14 fixtures × 3 protos.

- 3 skips: `avc_aac_nocues.mkv` × {hls, hlsfmp4, dash} — rejected by design.
- 4 skips: `vp9_opus.mp4`, `vp9_opus.mkv` × {hls, hlsfmp4} — VP9/Opus is
  outside the HLS codec mask (reference answers 400; so does the Go
  server, correctly).
- 2 fails: `vp9_opus.mp4`, `vp9_opus.mkv` × {dash} — the Go server
  advertises WebM init/fragments in the MPD but serves them as 501 (WebM
  output is unimplemented, W7). The verifier reports every advertised-but-
  unserved segment and exits 1. (Before the 2026-10-20 verifier update
  these two cells were tool-level SKIPs — "no EBML parser" — so a
  `skipped 9→7` + `failed 0→2` delta here is the harness getting stricter,
  not the port regressing. The scoreboard cannot tell those apart; the
  human reading the delta can.)

33 passed + 2 failed + 7 skipped = 42. **A skip is never counted as a
pass**: `passed` increments only on rc==0 *and* a `--json` report file
existing *and* its `verdict` field reading `PASSED`. The WebM path returns
0 with no report (falls into `skip`); a report with errors falls into
`fail` even at rc==0.

## Baseline diff

`tests/progress/baseline.json` is a committed snapshot of per-check
`{passed, failed, skipped}`. Each run prints `[p±,f±,s±]` deltas and:

- **REGRESSION** (red, exit 1): `passed` fell, `failed` rose, **or
  `skipped` rose** versus baseline. A rising skip count is treated as
  loudly as a new failure — "skips must stay visible" (PLAN.md §2, rule 4).
- `improved` (green): the inverse; informational only.
- `--update-baseline` rewrites the snapshot from the current run. Use it
  only when the current state is understood (e.g. after landing a feature
  or accepting a new skip with a recorded reason).

## Exit codes

- `0` — no regression and every required rung measured.
- `1` — regression versus baseline (takes precedence).
- `2` — a **required rung is UNMEASURED**: L0–L3 only. L4 (decoder
  validation — `tests/player/` does not exist) and L5 (WebM/subtitles/
  limits/load/fuzz — no verifier) are aspirational: always shown as
  UNMEASURED, never affecting the exit code. A tool that fails to run
  (unreachable base, timeout, unparseable output) is UNMEASURED with the
  error in the note column — never omitted, never a silent pass.
- No `--go-base`: all Go checks UNMEASURED, exit 2.

## Concurrent-harness caveat

The tools under `tests/verifier/`, `tests/http_semantics/`, etc. are owned
by other workstreams and change during the day. A scoreboard run that races
a harness edit measures a half-written tool (observed 2026-10-20: a run
went `timing 33/0/9 → 19/14/9` with `NameError: run_hls` because
`analysis.py`/`verify_timing.py` were saved mid-edit seconds earlier; the
next run on the stable tree gave the true numbers). If a run shows sudden
tool-internal errors (`NameError`, `ImportError`, `unparseable`), re-run
before updating the baseline — and never `--update-baseline` a run whose
`UNMEASURED`/error cells you have not explained.

## `--oracle-base`

Probed for reachability and reported in `--json` (`servers.oracle`).
No check fetches oracle manifests; the oracle sweep stays
`bash tests/run_checks.sh tests/oracle/ffmpeg` (expect `passed 42,
failed 0`), which gates the verifier itself, not the port.

## The grammar pass count depends on the container (measured 2026-10-20)

`grammar` sums the rules each manifest type applies. An fMP4 HLS index applies 5
rules; a **TS** index applies 4 (there is no `EXT-X-MAP` rule to assert), so when
the `hls` location moved from fMP4 to MPEG-TS the total legitimately fell 21 -> 20
with zero failures on either side. That is a coverage change, not a regression:
accept it with `--update-baseline` when a location changes container, and read the
`failed` column, which stayed 0.

## Differential allowances appear as skips (2026-10-20)

The differential check passes `--allow tests/differential/allow.json`, so rows
excused by a registered deviation are counted in the `skip` column, not as passes.
That is deliberate - a known difference is not a match - and it means an increase
in `skip` for this check is expected whenever a deviation is registered. The
check's `detail` names the count ("N allowed by registered deviations") and the
tool prints each reason.
