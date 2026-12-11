# HTTP-semantics suite

Status/headers/body behaviour of a VOD server, recorded from the reference
and replayable against **any** server (the faithful reference today, the Go
port tomorrow). Pure python3, stdlib only, no containers needed to verify.

## Files

| File | Role |
|---|---|
| `record.py` | fetches the fixed case list from a base URL, writes `goldens/<name>.json` |
| `verify_http.py` | replays the cases against `--base`, compares status/headers/body |
| `httputil.py` | shared request + header-normalisation layer (so record and verify agree) |
| `goldens/*.json` | one golden per case, recorded from `http://127.0.0.1:8001` |
| `README.md` | this file |

## What is asserted

For each case: the exact **status code**; the exact value-or-absence of 9
headers (`Content-Type`, `Content-Length`, `Accept-Ranges`, `Content-Range`,
`Last-Modified`, `ETag`, `Cache-Control`, `Expires`,
`Access-Control-Allow-Origin`); and the **body bytes** (SHA-256), except
where the policy below says otherwise. Structural checks on top:

* `Content-Length` == actual bytes on the wire (when present, non-HEAD,
  non-304).
* `HEAD` returns headers with `Content-Length` and an empty body.
* Every `206`: `Content-Range` is exact AND the bytes equal the live slice of
  the whole object fetched in the same run (status + golden bytes alone would
  not prove this).
* `416`: `Content-Range: bytes */<len>` disclosing the full length.
* Traversal: `404` AND the body must not contain `root:` (no `/etc/passwd`
  leak).

Per-case policy (stored in the golden by `record.py`):

* `full` (all 2xx/304/206): status + headers + body.
* `headers` (`range_past_eof` → 416): status + headers; the 416 body is
  nginx's error page and is reported, not compared.
* `status` (404/400/405): status exact + `Content-Type` present. Error-page
  bytes are the framework's, not VOD semantics; pinning them would forbid the
  Go port from writing its own 404 page.

## Reference behaviour this pins (measured 2026-10-16, not assumed)

* `ETag` is `"-1-<hexlen>"` (length-derived), deterministic across containers
  and restarts -- both references emit byte-identical ETags for identical
  bodies, so it is compared exactly.
* `If-None-Match` with the current ETag → `304` (no `Content-Type`, empty
  body); bogus ETag → `200`. `If-Range` match → `206`, stale → `200` full.
* `If-Modified-Since` is **ignored** (→ `200`): the reference never sends
  `Last-Modified`, so time-based conditional requests do not exist here.
* No `Cache-Control` / `Expires` on any response: there are no cache
  directives to verify; absence is asserted instead.
* CORS is only `Access-Control-Allow-Origin: *` (from `add_header` without
  `always`, so it is present on 2xx/206/304/416 and absent on 404/400/405 --
  the suite does NOT require its absence on errors, a Go server may add it).
* `seg-0` (0-based index) → `400`; unknown extension → `400`; in-grammar but
  nonexistent tracks (`-v9-a9`) → `404`; `../` traversal → `404`; `POST` →
  `405` (no `Allow` pin: nginx-core value, build-dependent).
* Suffix ranges (`bytes=-100`) → `206`; start>end or past-EOF → `416`;
  multi-range is served as `multipart/byteranges` with a random boundary
  (see "not asserted").

## What is deliberately NOT asserted

* `Date`, `Server`, `Connection` (see `record.py` header comment for why --
  time-varying, implementation identity, hop-by-hop transport artefact).
* Error-page bodies (policy `status`/`headers` above).
* Multipart byte-ranges: the boundary nonce makes golden comparison
  meaningless; single-range semantics (the portable part) are covered.
* `OPTIONS` / CORS preflight: the reference answers `200 text/plain` with a
  degenerate `ETag: "-1-0"` -- recorded here as observed, not gated, because
  it is nginx-level behaviour with no VOD semantics to pin.
* Manifest bodies across different URL layouts: manifests embed absolute
  segment URLs, so origin (`scheme://host:port`) is normalised to `{ORIGIN}`
  before hashing, but the *path* layout is compared exactly. A server with a
  different path layout will fail manifest *body* sha while status/headers
  still gate -- that failure message names the layout difference. Use
  `--remap OLD=NEW` for prefix differences and `--template` for shape
  differences (placeholders `{base} {path} {name}`).

## Commands

```bash
# record from the faithful reference (22 cases; warns if a status changed)
python3 tests/http_semantics/record.py --base http://127.0.0.1:8001

# verify the reference (must be all PASS)
python3 tests/http_semantics/verify_http.py --base http://127.0.0.1:8001

# cross-check the MKV-enabled reference (.mp4 cases must agree byte-for-byte)
python3 tests/http_semantics/verify_http.py --base http://127.0.0.1:8002

# a server with a different path prefix / URL shape
python3 tests/http_semantics/verify_http.py --base http://localhost:8080 \
    --remap /local/hlsfmp4/content=/hlsfmp4 \
    --template '{base}{path}' --json /tmp/http_report.json

# single case
python3 tests/http_semantics/verify_http.py --base http://127.0.0.1:8001 \
    --only range_middle
```

Exit codes: `0` all pass, `1` any mismatch (per-case connection errors
are FAILs with the errno, not harness errors), `2` harness error (no
goldens, bad flags).

## Provenance

Recorded 2026-10-16 from the faithful reference (`vod-ref :8001`) for
fixture `avc_aac.mp4`, chosen because both reference builds serve it and
must agree on it byte-for-byte (verified: 22/22 PASS on `:8002` with zero
differences). No corpus change, no container restart involved.

## ETag is origin-dependent on manifests (measured 2026-10-20)

The reference's ETag is `"-1-<hex byte length>"`. Manifests embed absolute URLs, so
the SAME MPD served from `:8001` and from `:18102` differs by one byte per URL and
therefore carries a different ETag (observed `"-1-8a6"` vs `"-1-8aa"` with four
URLs). For the cases recorded with `normalize_origin`, the verifier therefore
checks the ETag's *form* and, for a full-body 200 GET, that it encodes the served
body length - never the reference's literal digits. HEAD, 304 and Range responses
are form-checked only, because they describe a representation they do not send.
