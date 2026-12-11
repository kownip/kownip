# Malformed-input (MP4 corruption) corpus

Machine-readable extraction of the reference test table in
`reference/nginx-vod-module/test/setup_test_entries.py` (`TEST_CASES`,
lines 124-309 plus the conditional `ctts` block at lines 311-317),
for use as Go table tests when porting the MP4 demuxer.

## Files

- `cases.json` — 47 entries, one per named case in `TEST_CASES`.
  Each entry: `name`, human-readable `mutation`, `target_atom`
  (dotted atom path, or `null` for whole-file replacements / ffmpeg
  re-encodes), `parameters` (the exact operation: byte patch offsets
  as symbolic `offset_expr`s plus `replacement`/`replacement_hex`,
  `truncate_atom` sizes, `truncate_file` size expressions, `crafted`
  recipes, `ffmpeg` args), `expectations` (the reference's
  `(uriPrefix, fileName, statusCode, message)` tuples normalised to
  `{protocol, uri, status, error_contains}`), and `source`
  (file + line of the tuple in `setup_test_entries.py`).
  Expectations whose reference message is `None` carry
  `"error_contains": null` plus `"no_error_asserted": true`.
- `make_mutations.py` — stdlib-only tool that materialises the
  corruptions from a seed MP4 (no Kaltura account, no network):
  `python3 tests/mutations/make_mutations.py --seed
  tests/corpus/files/avc_aac.mp4 --out /tmp/mutants`.
  Writes `<CASE>.mp4` per reproducible case plus `manifest.json`
  (`produced`: path + size + sha256; `skipped`: name + reason).
  Skipped cases are printed, never silently dropped.

## How to regenerate

```bash
python3 tests/mutations/make_mutations.py \
  --seed tests/corpus/files/avc_aac.mp4 --out /tmp/mutants
```

Against the default seed this yields **40 produced / 7 skipped**.

## Locally reproducible (40)

All byte-patch cases (`CANT_FIND_*`, `MOOV_TOO_BIG`, `BAD_MEDIA_TYPE`,
`ZERO_TIMESCALE`, `STTS/STCO/STSC/STSZ/STSS_*`), all `truncateAtom`
cases (`HDLR/MDHD/STTS/STCO/STSC/STSZ/STSS/STSD_TOO_SMALL`,
`STSD_NO_ROOM_FOR_ENTRY`), both file truncations
(`TRUNCATED_MOOV`, `TRUNCATED_MDAT`), the `esds`/`avcC` string
replacement (`NO_EXTRA_DATA`), and all crafted streams
(`UNRECOGNIZED_FORMAT`, `MOOV_READ_ATTEMPTS`, `NO_ATOM_PARSED`,
`MISSING_64BIT_ATOM_SIZE`, `ATOM_SIZE_LESS_THAN_HEADER`,
`ATOM_SIZE_OVERFLOW`).

Atom lookup mirrors the reference `mp4_utils.getAtom` semantics:
dotted path, **last sibling wins** with fallback to earlier siblings.
With the 2-track seed, `moov.trak...` mutations therefore land on the
**audio** trak (e.g. `STTS_ENTRIES_TOO_BIG` patches the audio `stts`);
`stss` exists only in the video trak, so `STSS_*` fall back to it.

## Needs the reference's Kaltura entries (7, skipped with reasons)

- `VIDEO_ONLY`, `AUDIO_ONLY`, `NON_FAST_START`, `NON_H264_VIDEO` —
  produced by `convertWithFfmpeg` from the private Kaltura test flavor;
  not reproducible with a stdlib-only local tool.
- `CTTS_TOO_SMALL`, `CTTS_ENTRIES_TOO_BIG`, `CTTS_CANT_HOLD` — the
  reference only registers these `if atomExists(...ctts)`; the seed
  `avc_aac.mp4` has **no `ctts` atom**, so they are skipped
  (`seed lacks atom moov.trak.mdia.minf.stbl.ctts`). A B-frame-heavy
  seed with `ctts` would make them reproducible without code changes.
  (The seed also lacks `co64`; no case targets it.)

## How to use the expectations in the Go port

**Error *strings* are nginx-specific** (they are `ngx_log_error`
messages asserted with `LogTracker.assertContains` in
`verify_test_entries.py`, not response bodies — several 200-status
cases still assert a log string, e.g. `CANT_FIND_FTYP`,
`BAD_MEDIA_TYPE`). The Go port should assert on **status codes plus
its own error classes** and keep the reference's strings only as
documentation (that is what `error_contains` is for).

Caveats, all preserved faithfully from the source:

- `TRUNCATED_MDAT` over `/hls seg-1.ts` has status **0** — that is the
  verify harness's sentinel for `httplib.BadStatusLine` (the truncated
  connection drops mid-response), not an HTTP status.
- The three `CTTS_*` entries are 5-tuples
  `(name, generator, message, fileName, status)` while every other case
  is `(name, generator, [(prefix, file, status, message), ...])`; they
  carry a single hls expectation and no raw/`clipTo` counterpart. This
  shape is incompatible with the upload loop at
  `setup_test_entries.py:349` and looks stale (see below).
- `STSC_ZERO_CHUNK_INDEX` expects *different* substrings per protocol
  (`first chunk index is not 1` for hls vs `chunk index is zero` for
  raw) for the same mutation.
- `STTS_INITIAL_ALLOC_BIG`, `STSZ_FRAME_TOO_BIG`, `STSD_TOO_SMALL`,
  `STSD_NO_ROOM_FOR_ENTRY` have only an hls expectation, no raw
  counterpart.

## Reference inconsistencies / stale spots

1. `CTTS_*` tuple shape (above): iterating the 5-tuple as
   `for uriPrefix, fileName, statusCode, message in tests` would unpack
   string characters, so `setup_test_entries.py` as checked in cannot
   upload those three entries. Stale relative to the loop.
2. `verify_test_entries.py` splits each result line with
   `split(' ', 3)` and compares `expectedStatusCode == str(statusCode)`;
   a status of `0` only ever arises from the `BadStatusLine` except
   branch — worth knowing before copying expectations into Go tests.
3. `HDLR_TOO_SMALL`, `BAD_MEDIA_TYPE`, `NO_EXTRA_DATA` return 200 on
   the raw `clipTo` path while 404ing (or 200-with-log-message) on hls:
   by design (the clip path needs less metadata), not a bug, but Go
   tests must not assume uniform status across protocols.
