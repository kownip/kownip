# Functional parity audit

Answers one question: **does the port accept and answer the same request shapes as
the reference, with the same bytes?**

The verifier proves the artifacts it knows about are correct, but it only fetches
what a playlist advertises. A shape the port answers 404 for, where the reference
serves 200, never enters the sweep — and that is not hypothetical: `iframes.m3u8`
is 200 on the reference and 404 on the port, and nothing in the harness noticed
until this tool existed (measured 2026-10-20).

## What it does

`probe_matrix.py` declares a matrix (4 fixtures x 3 protocols x 10-15 request
shapes = 128 probes) and records, per probe: **status, content type, body length,
body SHA-256**. It compares a server against a recorded matrix.

- Manifests are origin-normalised before hashing (`http://host:port` -> `http://HOST`),
  because the same playlist legitimately embeds a different origin.
- **Non-2xx responses are compared on status only.** The reference's error body is
  nginx's HTML page, ours is a short plain-text message; comparing bodies there
  produced 53 cosmetic diffs and buried the real ones. This is the same policy as
  the HTTP semantics suite (`tests/http_semantics/README.md`).
- A gap that is knowingly open is expressed with `--allow` (`{match, reason}`),
  counted separately and printed as ALLOWED — never as a match.

The matrix deliberately includes shapes that must FAIL on both sides: a clip token
on a single file, segment index 0, a non-existent track, an unknown manifest name,
the AES-128 key route, a thumbnail route. Behaviour on bad requests is part of
parity, and those all match today (status 400 on both).

## Commands

```bash
# record the reference (the golden)
python3 tests/parity/probe_matrix.py record --base http://127.0.0.1:8001

# compare a server against it
python3 tests/parity/probe_matrix.py compare \
    --base http://127.0.0.1:18110 --golden tests/parity/goldens/reference.json

# gate a CI run, declaring the gaps that are knowingly still open
python3 tests/parity/probe_matrix.py compare --base "$BASE" \
    --golden tests/parity/goldens/reference.json --allow tests/parity/allow.json
```

Exit: 0 all match/allowed, 1 a real divergence, 2 the tool could not run.

## Current reading (2026-10-20, after M4)

128 probes: **128 match, 0 differ.** The 12 iframe-playlist rows that were the last
gap now pass (backlog A2 closed 2026-10-20). The 17 are three groups, and none is
mysterious:

All 128 probes match. The iframe rows were closed by a size-only TS simulation
plus `EXT-X-I-FRAMES-ONLY` with relative URIs and `EXT-X-BYTERANGE`; see
docs/backlog.md A2 for the verification (byte-identical playlists, ranges that
slice our own segments exactly, and matching 400 refusals).

One thing the matrix does not cover, found by an extra check and recorded rather
than hidden: `avc_aac_allkey`'s iframe playlist differs from the reference's
because deviation **D7** changes our TS byte layout (we inline SPS/PPS when `stss`
is absent). That playlist is self-consistent against our own segments.

Closed since the first recording (both were real, both are now verified):

- **A1** — a single-track MPD reported the whole asset's duration
  (`PT12.021S` where the reference says `PT12.000S`). Root cause: the handler used
  `asset.DurationMillis`; it now uses the max over the *served* tracks
  (`httpx.TrackSetDurationMillis`).
- **The same class in HLS** — a video-only `index-v1.m3u8` advertised a phantom
  0.021 s fourth segment, because the segment grid came from the asset (which
  includes the filtered-out audio). The grid is now per request
  (`ManifestDurationsForTracks`), with a subtitle-asset exception documented in
  the handler.

Re-run this after M4 lands: the expectation is 128/128 with only the iframes
group remaining, and that group is then a real feature gap with a known size.
