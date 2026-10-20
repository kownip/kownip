#!/usr/bin/env python3
"""
record.py - record the reference VOD server's HTTP behaviour into goldens.

    python3 tests/http_semantics/record.py --base http://127.0.0.1:8001
    python3 tests/http_semantics/record.py --base http://127.0.0.1:8001 \\
        --file avc_aac.mp4 --out-dir tests/http_semantics/goldens

For each fixed case (method x path x request headers) it stores one JSON file
tests/http_semantics/goldens/<name>.json with: the request, the status code,
a normalised header subset, and the body SHA-256 + length.

WHAT IS RECORDED (see httputil.RECORDED_HEADERS):
    Content-Type, Content-Length, Accept-Ranges, Content-Range,
    Last-Modified, ETag, Cache-Control, Expires,
    Access-Control-Allow-Origin.
Absence is recorded as null and is significant: e.g. the reference sends no
Last-Modified / Cache-Control / Expires on ANY response (measured 2026-10-16),
and a 304 carries no Content-Type. verify_http.py enforces absence too.

WHAT IS DELIBERATELY DROPPED, AND WHY:
    Date                time-varying; can never be golden-compared.
    Server              implementation identity (nginx/1.26.2 vs a Go port).
                        Pinning it would forbid the port. Dropped by design.
    Connection          hop-by-hop transport artefact. Observed to vary by code
                        path (keep-alive on 200/404, close on 400) and by
                        client behaviour; it describes the connection, not the
                        resource. Dropped.
    Content-Encoding / Transfer-Encoding / Content-Language / Vary
                        transport/negotiation artefacts; the reference sends
                        none of them on these paths.
    Set-Cookie          session artefact of mapped/remote modes; local mode
                        sends none (verified: no Set-Cookie on any response).
    Age / X-Cache / Via / X-* proxy artefacts; none observed, never pinned.
    Allow (on 405)      nginx core behaviour, value depends on the build's
                        method table; the status code is the assertion.

ORIGIN NORMALISATION: HLS/DASH manifest bodies embed absolute segment URLs
containing the server origin (scheme://host:port). Comparing raw bytes across
servers would fail on the hostname alone, so for textual bodies the golden
stores BOTH the raw sha/len AND the sha/len of the body with the record-time
origin replaced by the token b"{ORIGIN}". verify_http.py applies the same
replacement with its own --base origin before comparing. Consequence, stated
honestly: ETag and Content-Length on manifests still pin the record-time
values (ETag is "-1-<hexlen>", i.e. length-derived and deterministic --
proven: both reference containers emit identical ETags for identical bytes),
so manifest cases only fully pass when the compared server's origin has the
SAME length and the same URL layout. That is the correct strictness for
reference-vs-reference; see README.md for the cross-shape story.

RANGE CASES: the golden stores the resolved byte range plus which case's
object it slices (slice_of). record.py fetches the whole object live and
asserts the range bytes equal the slice BEFORE writing -- the slice check is
validated at record time, not just at verify time.

If the reference disagrees with a case's expected status, the ACTUAL status
is recorded and a WARNING is printed: the reference is the specification.
Exit non-zero only on transport errors or a failed slice self-check.

Stdlib only.
"""

import argparse
import hashlib
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import httputil  # noqa: E402

ORIGIN_TOKEN = b"{ORIGIN}"

# (name, description, policy)
# policy "full":    status + headers + body must match exactly.
# policy "headers": status + headers match; body is implementation-defined
#                   (nginx error pages) and is only reported, not compared.
#                   Used for 416, where Content-Range (bytes */<len>) is the
#                   assertion worth pinning.
# policy "status":  status must match; Content-Type must be present (any
#                   value); nothing else enforced. Used for 4xx/405 where the
#                   body is the framework's error page, not VOD semantics.
CASE_DEFS = [
    # name                  method  path-template suffix / options
    ("hls_playlist",        "GET",  "/local/hlsfmp4/content/{file}/index.m3u8",
     {}, "full", True, "HLS fMP4 media playlist (text; origin-normalised)"),
    ("hls_init",            "GET",  "/local/hlsfmp4/content/{file}/init-v1-a1.mp4",
     {}, "full", False, "fMP4 init segment for the muxed A/V trackspec"),
    ("segment_whole",       "GET",  "/local/hlsfmp4/content/{file}/seg-1-v1-a1.m4s",
     {}, "full", False, "whole-object GET of media segment 1; range reference"),
    ("ts_segment",          "GET",  "/local/hls/content/{file}/seg-1-v1-a1.ts",
     {}, "full", False, "MPEG-TS media segment 1"),
    ("dash_manifest",       "GET",  "/local/dash/content/{file}/manifest.mpd",
     {}, "full", True, "DASH MPD (text; origin-normalised)"),
    ("dash_init",           "GET",  "/local/dash/content/{file}/init-v1-x3.mp4",
     {}, "full", False, "DASH init segment for the video representation"),
    ("head_segment",        "HEAD", "/local/hlsfmp4/content/{file}/seg-1-v1-a1.m4s",
     {}, "full", False, "HEAD: same headers as GET, Content-Length, no body"),
    ("range_first_byte",    "GET",  "/local/hlsfmp4/content/{file}/seg-1-v1-a1.m4s",
     {"range": "bytes=0-0"}, "full", False, "Range 0-0 -> 206, 1 byte"),
    ("range_middle",        "GET",  "/local/hlsfmp4/content/{file}/seg-1-v1-a1.m4s",
     {"range": "bytes=100-200"}, "full", False, "Range 100-200 -> 206, 101 bytes"),
    ("range_suffix",        "GET",  "/local/hlsfmp4/content/{file}/seg-1-v1-a1.m4s",
     {"range": "bytes=-100"}, "full", False, "Suffix range -> 206, last 100 bytes"),
    ("range_past_eof",      "GET",  "/local/hlsfmp4/content/{file}/seg-1-v1-a1.m4s",
     {"range": "bytes=999999999-1000000000"}, "headers", False,
     "Range past EOF -> 416 + Content-Range bytes */<len>"),
    ("missing_file",        "GET",  "/local/hlsfmp4/content/nonexistent.mp4/index.m3u8",
     {}, "status", False, "unknown source file -> 404"),
    ("bad_segment_index",   "GET",  "/local/hlsfmp4/content/{file}/seg-0-v1-a1.m4s",
     {}, "status", False, "segment index 0 violates 1-based grammar -> 400"),
    ("bad_extension",       "GET",  "/local/hlsfmp4/content/{file}/seg-1-v1-a1.mp3",
     {}, "status", False, "unknown segment extension -> 400"),
    ("unknown_track",       "GET",  "/local/hlsfmp4/content/{file}/seg-1-v9-a9.m4s",
     {}, "status", False, "in-grammar but no such tracks -> 404"),
    ("traversal",           "GET",  "/local/hlsfmp4/content/{file}/../../../../etc/passwd",
     {}, "status", False, "directory traversal attempt -> 404, no file leak"),
    ("method_not_allowed",  "POST", "/local/hlsfmp4/content/{file}/seg-1-v1-a1.m4s",
     {}, "status", False, "POST on a VOD location -> 405"),
    # Conditional cases run against the (small) playlist and use its live
    # ETag; request headers are filled in at record time and stored.
    ("inm_hit",             "GET",  "/local/hlsfmp4/content/{file}/index.m3u8",
     {"if-none-match": True}, "full", True,
     "If-None-Match with the current ETag -> 304, no body"),
    ("inm_miss",            "GET",  "/local/hlsfmp4/content/{file}/index.m3u8",
     {"if-none-match-bogus": True}, "full", True,
     "If-None-Match with a bogus ETag -> 200, full body"),
    ("ims_ignored",         "GET",  "/local/hlsfmp4/content/{file}/index.m3u8",
     {"if-modified-since": "Wed, 21 Oct 2015 07:28:00 GMT"}, "full", True,
     "If-Modified-Since is ignored (no Last-Modified support) -> 200"),
    ("ifrange_hit",         "GET",  "/local/hlsfmp4/content/{file}/index.m3u8",
     {"range": "bytes=0-9", "if-range": True}, "full", True,
     "Range + matching If-Range -> 206, first 10 bytes"),
    ("ifrange_miss",        "GET",  "/local/hlsfmp4/content/{file}/index.m3u8",
     {"range": "bytes=0-9", "if-range-bogus": True}, "full", True,
     "Range + stale If-Range -> 200, Range ignored, full body"),
]

# Flavours: the "reference" flavour records every case (the reference serves
# MPEG-TS on /local/hls/, so ts_segment is a real 200). The "fmp4" flavour is
# for servers with no MPEG-TS muxer (M4/W11): it drops the TS-targeted case
# and records the skip explicitly, so the suite gates the fMP4 container
# choice instead of failing it. The goldens live in goldens_fmp4/; the
# reference passes that flavour too (21 PASS + 1 SKIP), which proves the
# flavour is sound rather than watered down.
FLAVOURS = ("reference", "fmp4")

# Cases a flavour does not record, with the reason verify_http.py reports.
# A skip is a promise (PLAN.md rule 4): it names the missing muxer and the
# workstream that owns it, never a silent failure.
FLAVOUR_SKIPS = {
    "fmp4": {
        "ts_segment": "MPEG-TS muxer is M4/W11; HLS serves fMP4 "
                      "(internal/httpx/router.go deviation note)",
    },
}

EXPECTED_STATUS = {
    "hls_playlist": 200, "hls_init": 200, "segment_whole": 200,
    "ts_segment": 200, "dash_manifest": 200, "dash_init": 200,
    "head_segment": 200, "range_first_byte": 206, "range_middle": 206,
    "range_suffix": 206, "range_past_eof": 416, "missing_file": 404,
    "bad_segment_index": 400, "bad_extension": 400, "unknown_track": 404,
    "traversal": 404, "method_not_allowed": 405, "inm_hit": 304,
    "inm_miss": 200, "ims_ignored": 200, "ifrange_hit": 206,
    "ifrange_miss": 200,
}

# Which full-object case each 206 range case slices (by case name).
SLICE_OF = {
    "range_first_byte": "segment_whole",
    "range_middle": "segment_whole",
    "range_suffix": "segment_whole",
    "ifrange_hit": "hls_playlist",
}


def sha(b):
    return hashlib.sha256(b).hexdigest()


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--base", default="http://127.0.0.1:8001",
                    help="server to record from (default %(default)s)")
    ap.add_argument("--file", default="avc_aac.mp4",
                    help="source fixture (default %(default)s)")
    ap.add_argument("--flavour", default="reference", choices=FLAVOURS,
                    help="case set to record (default %(default)s): "
                         "fmp4 drops the MPEG-TS case for muxer-less servers")
    ap.add_argument("--out-dir", default=None,
                    help="goldens dir (default: goldens/ next to this script, "
                         "goldens_fmp4/ for --flavour fmp4)")
    ap.add_argument("--timeout", type=int, default=20)
    args = ap.parse_args()

    if args.out_dir is None:
        base = os.path.dirname(os.path.abspath(__file__))
        args.out_dir = os.path.join(
            base, "goldens_fmp4" if args.flavour == "fmp4" else "goldens")
    out_dir = args.out_dir
    os.makedirs(out_dir, exist_ok=True)
    record_origin = httputil.origin_of(args.base)

    def fetch(path, method="GET", headers=None):
        try:
            return httputil.raw_request(args.base, path, method,
                                        headers or {}, args.timeout)
        except OSError as e:
            raise SystemExit("ERROR: %s %s failed: %s" % (method, path, e))

    # Learn the playlist ETag first; conditional cases replay it verbatim.
    playlist_path = "/local/hlsfmp4/content/%s/index.m3u8" % args.file
    _, pl_hdrs, _ = fetch(playlist_path)
    playlist_etag = pl_hdrs.get("etag")
    if not playlist_etag:
        raise SystemExit("ERROR: playlist %s sent no ETag; "
                         "conditional cases cannot be recorded" % playlist_path)
    print("playlist ETag: %s" % playlist_etag)

    whole_cache = {}  # case name -> body bytes (for range slice self-checks)

    print("%-20s %-6s %-5s %10s %64s  %s" %
          ("case", "method", "status", "body_len", "body_sha256", "path"))
    written = 0
    skips = FLAVOUR_SKIPS.get(args.flavour, {})
    for name, method, path_tpl, opts, policy, norm, descr in CASE_DEFS:
        if name in skips:
            print("%-20s %-6s %-5s %10s %64s  %s" %
                  (name, method, "SKIP", "", "", "not recorded (%s)" % skips[name]))
            continue
        path = path_tpl.format(file=args.file)
        req_headers = {}
        if opts.get("range"):
            req_headers["Range"] = opts["range"]
        if opts.get("if-none-match"):
            req_headers["If-None-Match"] = playlist_etag
        if opts.get("if-none-match-bogus"):
            req_headers["If-None-Match"] = '"bogus-etag"'
        if opts.get("if-modified-since"):
            req_headers["If-Modified-Since"] = opts["if-modified-since"]
        if opts.get("if-range"):
            req_headers["If-Range"] = playlist_etag
        if opts.get("if-range-bogus"):
            req_headers["If-Range"] = '"stale-etag"'

        status, raw_hdrs, body = fetch(path, method, req_headers)
        norm_hdrs = httputil.normalise_headers(raw_hdrs)

        expected = EXPECTED_STATUS[name]
        flag = ""
        if status != expected:
            # The reference is the specification: record actual, warn loudly.
            flag = "  WARNING: expected %d, reference says %d" % (expected, status)
            print("WARNING case %s: expected status %d, reference returned %d%s"
                  % (name, expected, status, "; recording the actual"), flush=True)

        textual = norm and httputil.is_textual(norm_hdrs.get("content-type"))
        # A 304 has no body and therefore no content type, but its ETag still
        # encodes the representation length. Path-based detection covers it:
        # measured 2026-10-20, inm_hit on index.m3u8 was recorded as
        # not-origin-dependent, which made a five-digit port fail on a correct 304.
        if not textual:
            textual = path.split("?", 1)[0].endswith((".m3u8", ".mpd"))
        norm_body = (body.replace(record_origin.encode("latin1"), ORIGIN_TOKEN)
                     if textual else body)
        if method == "HEAD" and body:
            raise SystemExit("ERROR case %s: HEAD returned %d body bytes" %
                             (name, len(body)))

        slice_info = None
        if name in SLICE_OF:
            src = SLICE_OF[name]
            if src not in whole_cache:
                src_def = next(c for c in CASE_DEFS if c[0] == src)
                src_path = src_def[2].format(file=args.file)
                _, _, whole_cache[src] = fetch(src_path)
            whole = whole_cache[src]
            cr = norm_hdrs.get("content-range") or ""
            # Content-Range: "bytes <first>-<last>/<len>"
            try:
                units, rest = cr.split(" ", 1)
                range_part, total = rest.split("/")
                first, last = (int(x) for x in range_part.split("-"))
            except ValueError:
                raise SystemExit("ERROR case %s: unparseable Content-Range %r" %
                                 (name, cr))
            total = int(total)
            if total != len(whole):
                raise SystemExit(
                    "ERROR case %s: Content-Range total %d != whole object %d" %
                    (name, total, len(whole)))
            if body != whole[first:last + 1]:
                raise SystemExit(
                    "ERROR case %s: range bytes != slice [%d:%d] of %s" %
                    (name, first, last, src))
            slice_info = {"of": src, "first": first, "last": last,
                          "total": total}

        absent_markers = ["root:"] if name == "traversal" else []
        for marker in absent_markers:
            if marker.encode() in body:
                raise SystemExit(
                    "ERROR case %s: response body leaks %r -- possible "
                    "traversal escape" % (name, marker))

        golden = {
            "name": name,
            "description": descr,
            "request": {"method": method, "path": path,
                        "headers": req_headers},
            "recorded_from": args.base,
            "record_origin": record_origin,
            "normalize_origin": bool(textual),
            "policy": policy,
            "slice": slice_info,
            "absent_markers": absent_markers,
            "response": {
                "status": status,
                "headers": norm_hdrs,
                "body_len": len(body),
                "body_sha256": sha(body),
                "body_len_normalized": len(norm_body),
                "body_sha256_normalized": sha(norm_body),
            },
        }
        out = os.path.join(out_dir, name + ".json")
        with open(out, "w") as f:
            json.dump(golden, f, indent=2, sort_keys=True)
            f.write("\n")
        written += 1
        print("%-20s %-6s %-5d %10d %64s  %s%s" %
              (name, method, status, len(body), sha(body), path, flag))

    print("")
    print("RECORDED %d cases from %s -> %s" % (written, args.base, out_dir))
    if skips:
        skip_doc = {}
        for name, reason in skips.items():
            case = next(c for c in CASE_DEFS if c[0] == name)
            skip_doc[name] = {"reason": reason, "method": case[1],
                              "status": EXPECTED_STATUS[name]}
        with open(os.path.join(out_dir, "skips.json"), "w") as f:
            json.dump(skip_doc, f, indent=2, sort_keys=True)
            f.write("\n")
        print("wrote skips.json (%d explicit skip(s))" % len(skips))
    return 0


if __name__ == "__main__":
    sys.exit(main())
