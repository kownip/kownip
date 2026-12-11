# Byte-differential runner (harness gap H4, PLAN.md §7)

Compares two VOD servers artifact-by-artifact — manifests, init segments,
media fragments at raw-byte level *and* at sample level — so that "our
goldens match" can be promoted to "our bytes are the reference's bytes".
Written for the W4 gate (byte-differential vs the reference on MP4 inputs);
usable against the Go server the day it serves its first segment.

## Quick start

```bash
# Positive control: the two reference images differ ONLY by the ENABLE_MKV
# compile-time patch, so every .mp4 artifact must be byte-identical.
bash tests/differential/run.sh positive

# Negative control: reference vs the ffmpeg oracle (different
# implementations, differences expected - proves the tool detects them).
bash tests/differential/run.sh negative

# Against the Go server (when it exists): same corpus, reference URL scheme.
python3 tests/differential/compare_servers.py \
  --a http://127.0.0.1:8001 --b http://localhost:8080 \
  --url-template-b '{base}/...your-routes...' --fixtures avc_aac.mp4
```

## What is compared, per fixture × protocol

1. **Manifests** (master + every media playlist / MPD): byte-for-byte after
   the single documented substitution below. Extra media playlists are
   compared as manifests too; role sets (variants, representations, segment
   indices) must align across sides or the row FAILs with the missing roles.
2. **Init segments**: byte-for-byte, with sha prefixes quoted on mismatch.
3. **Media fragments**, two separately reported levels:
   - (i) raw bytes (`raw` column: `N/N identical`);
   - (ii) sample-level equivalence (`samples` column): each fragment is
     walked with the independent parser `tests/verifier/mp4parse.py`
     (sidx/moof/traf/tfhd/tfdt/trun — *all* truns, never just the first;
     tests/README.md finding 3), each track's ordered sample list is
     reconstructed as (duration, size, flags, composition offset, payload
     bytes sliced out of the mdat via the trun `data_offset`, which counts
     from the enclosing moof start), and the lists are compared exactly.
     The first differing sample is reported with the field name
     (`duration@90k`, `size`, `flags`, `composition_offset@90k`, or payload
     sha), so a mismatch characterises itself.
4. **Response headers** (manifest responses): compared case-insensitively
   minus the ignore list below. A header diff is a note, not a verdict —
   bodies decide — except that `Content-Type` agreement is asserted by
   keeping it in the compared set.

Verdicts per column: `PASS` / `FAIL` / `SKIP(reason)` / `ERROR(fetch or
parse failure)`. Exit code is 0 iff no column reads FAIL or ERROR.

## The documented allowances (the only normalisations; PLAN.md rule R2)

- **Base-URL substitution** (manifests only): each side's own `--a`/`--b`
  base string is replaced with `{BASE}` before comparing. Justification:
  manifests embed absolute segment URLs, so two servers with different bases
  necessarily differ in those bytes; path structure, file names and number
  formatting must still match exactly.
- **Header ignore list** (`IGNORE_HEADERS` in compare_servers.py): `Date`
  (per-request time), `Server` (implementation banner), `Connection` /
  `Keep-Alive` / `Transfer-Encoding` (hop-by-hop framing), `Content-Length`
  (determined by the body bytes, compared directly), `ETag` /
  `Last-Modified` (filesystem metadata from static servers; dynamic servers
  never send them), `Accept-Ranges` (capability advertisement, pinned by
  tests/http_semantics instead). Rationale per header is in the code.
- **Timescale normalisation** (sample durations/offsets only): rescaled to
  90 kHz with round-half-up — the same normalisation
  `tests/verifier/analysis.py` applies, because a track timescale is an
  encoder choice, not media content. Sizes, flags and payload bytes are raw.

No allowance is tuned to make a case pass. In particular, none of the
PLAN.md §9 deviations (D1 last-GOP estimate, D4 edit lists, D6 MKV
pre-roll frames, D7 absent-stss) applies to the `.mp4` positive control:
both reference images share the same reader, so any difference there is a
finding, not an allowance (none has been observed).

## What the tool cannot decide (ambiguities)

- **MPEG-TS fragments**: raw bytes only (`samples` = `SKIP(not fMP4)`).
  TS has no sample table to walk; timing equivalence for TS is owned by
  `verify_timing.py`. A raw mismatch between two TS muxers characterises
  nothing beyond "different muxer bytes".
- **WebM fragments**: raw bytes AND sample level since 2026-10-20 (see the section below); the old EBML SKIP is gone.
- **Sample slicing without `data_offset`** (base-offset trun form): the tool
  reports `INCONCLUSIVE(reason)` rather than guessing an offset.
- **Matching non-200 answers** (e.g. HLS 400 for VP9, whose codecs are
  outside the HLS mask — tests/README.md finding 2): reported as
  `PASS(both HTTP 400)`. Identical rejection *is* byte-level agreement on
  behaviour; the status code is quoted so a change is visible.
- **Stale metadata hazard**: nginx-vod caches parsed metadata keyed on
  path with no mtime check (tests/README.md addendum). If a corpus file
  changed under a running container, both sides can be byte-identical *and
  wrong*. Run `python3 tests/tools/check_freshness.py` and restart the
  reference before trusting a green table.

## Make targets to add (NOT yet edited into tests/Makefile)

```make
check-differential-a:
	@bash $(HERE)/differential/run.sh positive

check-differential-ref-vs-ffmpeg:
	@python3 $(HERE)/differential/compare_servers.py \
		--a http://127.0.0.1:$(REF_PORT) --b http://127.0.0.1:$(PORT) \
		--url-template-b '{base}/{file}/{proto_path}/{manifest}' \
		--proto-path-b 'hls=ts hlsfmp4=fmp4 dash=dash' \
		--fixtures 'avc_aac.mp4,hevc_aac.mp4' --protocols 'hls,hlsfmp4,dash'
```

`check-differential-a` (positive control) must exit 0. The ref-vs-ffmpeg
target is expected to exit non-zero (it documents implementation
differences); gate it on "tool reports differences", i.e. invert or inspect
output in CI, or restrict it to the positive control until the Go server
lands and becomes side B.

## WebM is compared at sample level since 2026-10-20

`webmparse.py` (harness gap H1) now feeds the same sample-level comparison the fMP4
path uses: `extract_webm_samples` reconstructs each track's ordered sample list
(duration, size, keyframe bit as the fMP4 per-sample flag convention, composition
offset 0 because the module writes dts == pts, and the payload bytes sliced via the
block offset). Raw-byte comparison stays as its own column, because it is the weaker
signal here: the reference's WebM video does not decode at all (PLAN.md D9), so
byte-equality would encode a defect rather than detect a difference.

Reading the output: the ffmpeg oracle muxes VP9/Opus DASH as **fMP4** (`chunk-*.m4s`)
while the reference uses WebM, so those rows carry a `container mismatch` note and
their sample counts differ for muxing reasons (the oracle chunks 128/128/104 frames,
the reference segments 120/120/120 at 4 s). Compare WebM against WebM (reference vs
the Go server once W7 lands) for a meaningful sample verdict.

## MPEG-TS is compared at sample level since 2026-10-20

`extract_ts_streams` reconstructs, per PID, the ordered PES units with their
timestamps, then converts them to the same tuple shape the fMP4/WebM paths
compare: duration from the next unit's DTS, size, flags 0 (TS carries no
per-frame key flag readable without parsing the elementary stream, so it is 0 on
*both* sides rather than assumed), composition offset PTS-DTS, and the payload
bytes.

That makes the raw-bytes column interpretable. Measured example, reference vs the
ffmpeg oracle on the same fixture: video PID 0x100 has 120/120 units whose sizes
differ by **one byte** (16492 vs 16491) - framing (AUD and start-code handling),
not content - while audio PID 0x101 differs in PES grouping (1394 vs 1723 on the
tail unit). Neither reading is possible from whole-segment hashes.

PID sets are reported when they differ (a PMT difference, and it fails the row),
and a positional remap stops a PID-numbering difference from failing every stream
below it.

## Allowances (since 2026-10-20)

`--allow tests/differential/allow.json` excuses a row only when **every** failing
column is listed in the rule's `columns` **and** every column in `requires` passes.
That conditioning is the point: the multi-track rule requires `samples` to pass, so
if the samples ever stop matching, the allowance stops applying and the row fails
again. An allowance can therefore hide a known, registered difference - never a new
regression.

The current file excuses exactly 11 of 30 rows, each with the reason printed:

| rows | reason |
|---|---|
| 7 multi-track fMP4 (`hlsfmp4`, plus HEVC on `hls`) | one fragment's interleave run-split differs; same samples, same tfdt/durations |
| 3 `avc_aac_allkey` (all protocols) | deviation **D7**: absent `stss` means all-key to us, so we inline SPS/PPS; identical timestamps, +36 B/unit, decodable |
| 1 `vp9_opus.mp4 dash` (init only) | deviations **D9/D10**: the 7-byte Segment size that makes the WebM decodable |

Never pass `--allow` to the reference-vs-reference positive control: there
everything must match, and an allowance could mask a genuine difference between the
two builds.
