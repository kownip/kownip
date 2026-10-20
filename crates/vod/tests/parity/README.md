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

## Current reading (2026-10-20, M4 in flight)

128 probes: **111 match, 17 differ**. The 17 are three groups, and none is
mysterious:

| group | count | cause | status |
|---|---|---|---|
| iframe playlist rows | 12 | of these, **4** are `hls` with TS codecs, where the reference serves 200 (`avc_aac`, `avc_ac3`) and the port answers 404; the other **8** are `hlsfmp4` and masked codecs (HEVC/VP9 over TS), where the reference itself answers 400 and the port answers 404 | **open** — the 200 shapes need M4's TS simulation plus the playlist; the 400 shapes are a status fix in the same handler |
| `hls|<fixture>|index-v1.m3u8` | 2 | single-track playlist for the `hls` location (TS on the reference, fMP4 on the port) | **M4 in flight** — re-judge after it lands |
| `dash|<fixture>|manifest-v1.mpd` | 3 | **real port bug**: a single-track MPD must use the *served* tracks' duration (`PT12.000S` for video-only). The port uses the whole asset (`PT12.021S`), so audio-only happens to match and video-only does not | **fix after M4** (the handler is being edited now) |

12 + 2 + 3 = the 17 differences; the other 111 probes match.

The `hls` rows are **unstable while M4 is in flight** — the location already serves
TS for some fixtures (its segment handler is switched, the index handler not yet),
so a row matching today is mid-flight evidence, not a finished comparison. Judge
the `hls` group only after M4 lands.

Re-run this after M4 lands: the expectation is 128/128 with only the iframes
group remaining, and that group is then a real feature gap with a known size.
