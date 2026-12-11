# Verifier selftest (mutation testing of the test suite)

The verifier (`tests/verifier/`) is the acceptance gate for the Go port, so
the verifier itself must be proven: for each failure class it claims to
detect, we inject that exact fault into a known-good artifact and show the
verifier fails with the expected error kind. A row that does not fire is a
finding about the harness (a false negative), never a reason to weaken a check.

## Tools

| File | Purpose |
|---|---|
| `inject.py` | stdlib-only fault injector: copies an artifact to a temp dir, corrupts one segment, serves it over HTTP (ephemeral port), runs `verify_timing.py --full` against it, prints expected-vs-actual |
| `run.sh` | driver: runs every injection + clean controls, prints the table, exits non-zero on any miss |
| `README.md` | this file: fault → check mapping, evidence, unproven checks |

```bash
bash tests/selftest/run.sh [oracle-file]   # default oracle-file: avc_aac.mp4
```

`run.sh` uses `tests/oracle/ffmpeg/<file>/ts` and `.../fmp4` (the ffmpeg
oracle, known good: `bash tests/run_checks.sh tests/oracle/ffmpeg` prints
`passed 42, failed 0`). PASS = verifier exits 1 with the expected kind;
controls (no injection, 1-frame overlap) must exit 0.

## Fault → check mapping and observed evidence

Artifact: ffmpeg oracle `avc_aac.mp4` (3 × 4.000s segments; video track 1
@15360 Hz, audio track 2 @48000 Hz; TS: video PES `0xE0`, audio `0xC0`).

| Fault (inject.py) | How injected | Expected kind (exact string) | Observed |
|---|---|---|---|
| `gap` (TS) | seg002: +90000 ticks on every PES PTS/DTS | `in-stream DTS gap (missing media)` | FIRES (+ `in-stream PTS gap` as side effect: TS keeps PTS absolute) |
| `gap` (fMP4) | seg002: tfdt +1 track-second per track | same | FIRES (+ PTS gap side effect) |
| `overlap` (TS) | seg002: −10 video frames (30000 ticks) on every PES | `in-stream DTS overlap beyond pre-roll` | FIRES |
| `overlap` (fMP4) | seg002: tfdt −10 frames per track (video −5120, audio −1024×10) | same | FIRES (+ A/V end/start/total side effects: 10 video frames ≠ 10 audio frames in wall time) |
| `overlap1` (both) | seg002: exactly −1 frame per track | **clean (exit 0)** — pre-roll is legitimate | CLEAN on both protocols: proves the pre-roll allowance is real and the overlap check is not a hair-trigger |
| `nonmonotonic` (TS) | seg001: all PES shifted back past seg000's start | `non-monotonic DTS` | FIRES (plus gap/overlap/A/V/fragment-duration cascade: one shifted segment trips every downstream invariant — expected) |
| `nonmonotonic` (fMP4) | seg001 ↔ seg002 tfdt swapped on every track | same | FIRES (plus gap/overlap/PTS-gap cascade) |
| `fragdur` (fMP4) | seg002 video trun rebuilt with explicit per-sample durations, last = 15206 ticks @15360 Hz (0.99 s ≈ 89100 @90 kHz — the reference MKV bug shape) | `fragment duration disagrees with the manifest` | FIRES (+ `PTS span…` and `A/V total duration mismatch`: the inflated decode span also stretches the PTS span and the video total — correct, they measure the same distortion three ways) |
| `missing` (both) | seg001 deleted → HTTP 404 | `advertised segment is not served` | FIRES (+ DTS/PTS gap cascade across the hole) |
| `ccerror` (TS) | one payload packet's CC nibble += 7 | `TS continuity counter error` | FIRES, isolated (no other kinds) |
| `nopat` (TS) | every PID-0x0000 packet's payload zeroed (CCs preserved, so no spurious CC errors; PMT still parses, so no spurious `no PMT`) | `no PAT in TS segment` | FIRES, isolated |
| `avshift` (TS) | seg001: audio PES (`0xC0–0xDF`, `0xBD`) +90000 ticks, video untouched | `A/V coverage gap` and/or `A/V segment end misalignment` | FIRES: both (plus start-misalignment and DTS/PTS gap/overlap cascade on the audio stream) |
| `avshift` (fMP4) | seg001: audio tfdt +1 track-second, video untouched | same | FIRES: both (plus start-misalignment and audio gap/overlap cascade) |
| `ptsspan` (fMP4) | seg001 video trun rebuilt adding per-sample cts (0x800), last sample +2 track-seconds; durations untouched | `PTS span does not match DTS span in fragment` | FIRES, isolated (no duration or A/V side effects — the decode span is unchanged) |

Controls: `ts-control`, `fmp4-control` (no mutation) exit 0; `ref-control`
(verifier straight at the faithful reference,
`http://127.0.0.1:8001/local/hls/content/avc_aac.mp4/index.m3u8`) exits 0 —
no false positives on a known-good server.

## Checks with NO dedicated injection (remain unproven)

These error kinds exist in the verifier but no fault isolates them.
"Observed as side effect" means the kind fired during another fault's
cascade — the check runs, but it has not been proven against a fault aimed
at it alone:

- `in-stream PTS gap (missing media)` — observed as a side effect of every
  `gap`/`missing` run (TS and fMP4). Unproven against a PTS-only fault
  (DTS continuous, PTS jumped). Recommended injection: shift only PTS fields
  in one TS segment (leave DTS), or corrupt one cts so `end_pts` jumps.
- `A/V segment start misalignment` — observed as a side effect of `avshift`
  runs. No fault produces it WITHOUT also producing end-misalignment (both
  use the same 2-audio-frame tolerance, so any rigid shift fires both).
  Recommended injection: shift one stream's first timestamp only, keeping its
  end fixed (e.g. retime the first audio PES unit of a TS segment).
- `A/V total duration mismatch` — observed as a side effect of `fragdur`
  (video total stretched) and `ts-avshift`. No dedicated truncation fault.
  Recommended injection: drop the last audio PES unit of the last TS segment.
- `no PMT in TS segment` — no injection at all (the `nopat` fault deliberately
  preserves the PMT). Trivially injectable the same way (zero PID-0x1000
  payloads); not done.

## Findings (harness bugs found by this selftest, not fixed here)

`tests/verifier/*` is read-only for this exercise, so these are reported,
not patched:

1. **`verify_timing.py --json` always crashes** (`TypeError: vars()
   argument must have __dict__ attribute`, `verify_timing.py:293`):
   `FragmentTiming` uses `__slots__` without `__dict__`, and the report
   path calls `vars(t)`. Any `--json` run with ≥1 fragment dies AFTER
   printing FAILED but BEFORE returning the right exit path cleanly (the
   traceback still exits non-zero, so `run_checks.sh` is unaffected — but
   no JSON report is ever written). `inject.py` therefore parses error kinds
   from stdout instead of `--json`. Recommended fix: add `"__dict__"` to
   `FragmentTiming.__slots__`, or serialise explicitly
   (`{s: getattr(t, s) for s in t.__slots__}`).
2. **Selftest tooling bug, fixed during development** (recorded so the
   evidence trail is honest): the first revision of `inject.py` mapped trun
   flags `0x100`/`0x200` backwards (size↔duration). Effect: `fmp4-overlap`
   crashed (tfdt underflow → `struct.error`), `fmp4-overlap1` false-positive
   fired, `fmp4-fragdur` overwrote a sample SIZE and stayed clean. The three
   failures were injector bugs, not verifier false negatives — confirmed by
   the corrected per-track values (video default duration 512 @15360 Hz from
   tfhd, audio 1024 @48000 Hz) and the all-PASS rerun.

## Regression

`bash tests/run_checks.sh tests/oracle/ffmpeg` → `passed 42, failed 0`,
both before this work and after (this change owns only
`tests/selftest/**` and touches no verifier, runner, or reference code).
