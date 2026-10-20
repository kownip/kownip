#!/usr/bin/env python3
"""
verify_http.py - replay recorded HTTP cases against any VOD server.

    python3 tests/http_semantics/verify_http.py --base http://127.0.0.1:8001
    python3 tests/http_semantics/verify_http.py --base http://127.0.0.1:8002
    python3 tests/http_semantics/verify_http.py --base http://localhost:8080 \\
        --template '{base}{path}' --remap /local/hlsfmp4/content=/hlsfmp4
    python3 tests/http_semantics/verify_http.py --base http://127.0.0.1:8001 \\
        --json report.json --only range_middle

URL construction per case: each golden stores the reference request path.
--template (default "{base}{path}") builds the URL from {base}, {path},
{file} (source fixture, if the path contains one -- not parsed, passed as
{file} only when --file is given... see below), and {name} (case name).
--remap OLD=NEW (repeatable) rewrites a path prefix before templating, e.g.
a Go server that serves the fMP4 tree at /hlsfmp4 instead of
/local/hlsfmp4/content. Placeholders available in --template:
{base} {path} {name}.

Comparison policy is per case (stored in the golden by record.py):
  full:    status + every recorded header (presence AND value, absence too)
           + body bytes (SHA-256) + Content-Length consistency.
  headers: status + headers; body reported but not compared (error pages are
           the framework's, not VOD semantics). Used for 416 where the
           pinned assertion is Content-Range: bytes */<len>.
  status:  status exact + Content-Type present (any value). Used for 4xx/405.

Plus, for every 206 case, the real check: the returned bytes must equal the
corresponding slice of the whole object, fetched live in this run (not just
compared to the golden bytes -- both are done). For HEAD: the body must be
empty and Content-Length must equal the golden value. For textual manifests:
the compared body is origin-normalised (record origin -> {ORIGIN} <-
verify origin); Content-Length is then checked structurally (== actual raw
body length) instead of against the golden, because it legitimately varies
with the origin length. See record.py for why ETag/Content-Length on
manifests still pin record-time values otherwise.

Exit code 0 = all PASS. 1 = any FAIL (including per-case connection
errors, reported as FAIL with the errno). 2 = harness error (no goldens
found, bad arguments).

Stdlib only.
"""

import argparse
import hashlib
import json
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import httputil  # noqa: E402

ORIGIN_TOKEN = b"{ORIGIN}"

QUIET = False


def log(msg):
    if not QUIET:
        print(msg, flush=True)


def sha(b):
    return hashlib.sha256(b).hexdigest()


def first_byte_diff(a, full, first):
    """First differing offset of range bytes vs the whole-object slice."""
    for i, (x, y) in enumerate(zip(a, full)):
        if x != y:
            return "byte %d of range (object offset %d): expected 0x%02x, got 0x%02x" % (
                i, first + i, y, x)
    if len(a) != len(full):
        return "lengths differ: range returned %d bytes, slice is %d" % (len(a), len(full))
    return "identical"


def apply_remaps(path, remaps):
    for old, new in remaps:
        if path == old or path.startswith(old + "/"):
            return new + path[len(old):]
    return path


def build_url(template, base, path, name):
    url = template.replace("{base}", base.rstrip("/"))
    url = url.replace("{path}", path)
    url = url.replace("{name}", name)
    return url


def check_case(g, args, remaps, whole_cache, fetch):
    """Returns (status_str, details:list). status_str in PASS/FAIL/SKIP."""
    name = g["name"]
    req = g["request"]
    exp = g["response"]
    fails = []
    notes = []

    path = apply_remaps(req["path"], remaps)
    url = build_url(args.template, args.base, path, name)
    req_headers = dict(req.get("headers") or {})
    # Conditional "hit" cases carry the reference's own ETag, which is
    # "-1-<hex body length>" and therefore depends on the origin string length
    # when the body embeds absolute URLs: the same playlist served from :8001 and
    # from :18110 differs by one byte per URL, so a literal ETag from the golden
    # only matches when the port is four digits. Measured 2026-10-20 (M4 report):
    # the suite passed 22/22 on :8003 and failed on a five-digit port.
    #
    # Fix: for a HIT, ask the server for the representation it is actually
    # serving and use ITS ETag (falling back to "-1-<len>" if it sends none). The
    # assertion is unchanged - the conditional request must still produce the
    # recorded 304/206 - but it no longer encodes the reference's origin length.
    # MISS cases keep their deliberately-wrong ETag, which must not match.
    for hname in ("If-None-Match", "If-Range"):
        if hname in req_headers and re.fullmatch(r'"-1-[0-9a-f]+"', req_headers[hname]):
            probe_status, probe_hdrs, probe_body = fetch(url, "GET", {})
            probe = {k.lower(): v for k, v in probe_hdrs.items()}
            etag = probe.get("etag")
            if not etag:
                etag = '"-1-%x"' % len(probe_body)
            req_headers[hname] = etag
            notes.append("%s derived from the served representation (%s)"
                         % (hname, etag))
            break
    try:
        status, raw_hdrs, body = fetch(url, req["method"], req_headers)
    except OSError as e:
        return "FAIL", ["request failed: %s" % e], url
    hdrs = httputil.normalise_headers(raw_hdrs)

    # --- status ---
    if status != exp["status"]:
        fails.append("status: expected %d, got %d" % (exp["status"], status))
    if g["policy"] == "status":
        ct = hdrs.get("content-type")
        if not ct:
            fails.append("content-type: expected present, got absent")
        if status != exp["status"]:
            pass  # already reported
        for marker in g.get("absent_markers", []):
            if marker.encode() in body:
                fails.append("body leaks %r -- possible traversal escape" % marker)
        detail = "; ".join(fails) if fails else (
            "status %d, content-type %s, body %d bytes (not compared, policy=status)"
            % (status, ct, len(body)))
        return ("PASS" if not fails else "FAIL", [detail] if detail else [], url)

    # --- headers (policies "full" and "headers") ---
    exp_hdrs = exp["headers"]
    for hname in httputil.RECORDED_HEADERS:
        ev, av = exp_hdrs.get(hname), hdrs.get(hname)
        if g.get("normalize_origin") and hname == "content-length":
            # Origin length legitimately changes manifest byte length; the
            # structural check below (== actual body length) is the assertion.
            notes.append("content-length checked structurally (origin-normalised)")
            continue
        if g.get("normalize_origin") and hname == "content-range":
            # The total in "bytes a-b/TOTAL" is the representation length, which
            # legitimately differs when the origin string length differs (a
            # manifest embeds absolute URLs). Keep the semantic assertion - the
            # range itself, and a total that equals the object the server really
            # has - but stop encoding the reference's origin length.
            me = re.fullmatch(r"bytes (\d+)-(\d+)/(\d+)", ev or "")
            ma = re.fullmatch(r"bytes (\d+)-(\d+)/(\d+)", av or "")
            if not (me and ma):
                if ev != av:
                    fails.append("header %s: expected %r, got %r" % (hname, ev, av))
                continue
            if (me.group(1), me.group(2)) != (ma.group(1), ma.group(2)):
                fails.append("header %s: range %s-%s, expected %s-%s"
                             % (hname, ma.group(1), ma.group(2),
                                me.group(1), me.group(2)))
                continue
            whole = whole_cache.get(url)
            if whole is None:
                _s, _h, whole = fetch(url, "GET", {})
                whole_cache[url] = whole
            if int(ma.group(3)) != len(whole):
                fails.append("header %s: total %s != served object %d bytes"
                             % (hname, ma.group(3), len(whole)))
            else:
                notes.append("content-range total verified against the served object")
            continue
        if g.get("normalize_origin") and hname == "etag":
            # The reference's ETag is "-1-<hex byte length>" (measured), so a
            # manifest that embeds absolute URLs has an ETag that legitimately
            # changes with the origin string length: the same MPD served from
            # :8001 and from :18102 differs by one byte per URL (measured
            # 2026-10-20: "-1-8a6" vs "-1-8aa" with four URLs). Compare the FORM
            # and the length it must encode - never the reference's literal digits.
            import re as _re
            if av is None:
                fails.append("header etag: expected a %r-shaped value, got none" % ev)
            elif not _re.fullmatch(r'"-1-[0-9a-f]+"', av):
                fails.append("header etag: expected %r-shaped, got %r" % ('"-1-<hexlen>"', av))
            elif (req["method"] == "GET" and status == 200
                  and not (req.get("headers") or {}).get("Range")
                  and int(av.strip('"').split("-")[-1], 16) != len(body)):
                # Only a full-body GET carries the representation. HEAD and 304
                # describe the length without sending it, and a Range response
                # sends a slice, so the ETag cannot match the transferred bytes.
                fails.append("header etag: %r does not encode the body length %d" % (av, len(body)))
            else:
                notes.append("etag form%s verified (origin-normalised)" %
                             ("+length" if req["method"] == "GET" and status == 200 else ""))
            continue
        if ev != av:
            fails.append("header %s: expected %r, got %r" % (hname, ev, av))

    # --- body ---
    if g["policy"] == "headers":
        notes.append("body %d bytes reported, not compared (policy=headers)" % len(body))
    else:
        raw_body = body
        if g.get("normalize_origin"):
            verify_origin = httputil.origin_of(args.base)
            raw_body = body.replace(verify_origin.encode("latin1"), ORIGIN_TOKEN)
            if len(body) and raw_body == body and exp.get("body_len_normalized") != exp.get("body_len"):
                notes.append("warning: verify origin %r not found in body; "
                             "URL layout may differ" % verify_origin)
        if req["method"] == "HEAD":
            if body:
                fails.append("HEAD returned %d body bytes" % len(body))
        elif exp.get("status") == 304:
            if body:
                fails.append("304 returned %d body bytes" % len(body))
        else:
            if sha(raw_body) != exp["body_sha256_normalized"]:
                fails.append("body sha256: expected %s.., got %s.. (%d bytes)" %
                             (exp["body_sha256_normalized"][:16], sha(raw_body)[:16],
                              len(body)))
                fails.append("body length: expected normalised %d, got %d" %
                             (exp["body_len_normalized"], len(raw_body)))

    # --- structural: Content-Length == actual bytes on the wire ---
    cl = hdrs.get("content-length")
    if req["method"] != "HEAD" and exp.get("status") != 304 and cl is not None:
        try:
            if int(cl) != len(body):
                fails.append("content-length %r != actual body %d bytes" % (cl, len(body)))
        except ValueError:
            fails.append("content-length %r is not a number" % cl)

    # --- the real range check: bytes == slice of the whole object, live ---
    sl = g.get("slice")
    status_ok = (status == exp["status"])
    if sl and status_ok:
        src = sl["of"]
        if src not in whole_cache:
            src_g = whole_cache.get("__goldens__", {}).get(src)
            if src_g is None:
                fails.append("slice check: source case %r not available" % src)
            else:
                src_path = apply_remaps(src_g["request"]["path"], remaps)
                src_url = build_url(args.template, args.base, src_path, src)
                try:
                    s, _, whole_cache[src] = fetch(
                        src_url, "GET", {})
                    if s != 200:
                        whole_cache[src] = None
                        fails.append("slice check: source %s GET -> %d" % (src, s))
                except OSError as e:
                    whole_cache[src] = None
                    fails.append("slice check: source %s unreachable: %s" % (src, e))
        whole = whole_cache.get(src)
        if whole is None and src in whole_cache:
            notes.append("slice check SKIPPED: whole object unavailable")
        elif whole is not None:
            if g.get("normalize_origin"):
                # The object is a manifest whose length depends on the origin string, so
                # the golden total is advisory: the served object must CONTAIN the slice
                # (the byte comparison below is the real assertion), not match the
                # reference length exactly.
                if len(whole) < sl["last"] + 1:
                    fails.append("slice check: served object is %d bytes, shorter "
                                 "than the slice end %d" % (len(whole), sl["last"] + 1))
                elif body != whole[sl["first"]:sl["last"] + 1]:
                    fails.append("slice check: bytes != object[%d:%d]"
                                 % (sl["first"], sl["last"]))
                else:
                    notes.append("slice check: bytes == object[%d:%d]; length "
                                 "origin-normalised (%d vs golden %d)"
                                 % (sl["first"], sl["last"], len(whole), sl["total"]))
            elif len(whole) != sl["total"]:
                fails.append("slice check: whole object is %d bytes, "
                             "golden says %d -- layout changed?" %
                             (len(whole), sl["total"]))
            elif body != whole[sl["first"]:sl["last"] + 1]:
                fails.append("slice check: bytes != object[%d:%d]: %s" %
                             (sl["first"], sl["last"],
                              first_byte_diff(body, whole[sl["first"]:sl["last"] + 1],
                                              sl["first"])))
            else:
                notes.append("slice check: bytes == object[%d:%d] (%d bytes)" %
                             (sl["first"], sl["last"], len(body)))

    detail = "; ".join(fails + notes)
    return ("PASS" if not fails else "FAIL", [detail] if detail else [], url)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--base", required=True, help="server under test")
    ap.add_argument("--flavour", default="reference",
                    choices=("reference", "fmp4"),
                    help="golden set to verify (default %(default)s): "
                         "fmp4 uses goldens_fmp4/ plus its skips.json, for "
                         "servers with no MPEG-TS muxer (M4/W11)")
    ap.add_argument("--dir", default=None,
                    help="goldens dir (default: goldens/ next to this script, "
                         "goldens_fmp4/ for --flavour fmp4; explicit --dir "
                         "wins over --flavour)")
    ap.add_argument("--template", default="{base}{path}",
                    help="URL template with {base} {path} {name} "
                         "(default %(default)s)")
    ap.add_argument("--remap", action="append", default=[],
                    help="path prefix rewrite OLD=NEW (repeatable)")
    ap.add_argument("--only", action="append", default=[],
                    help="run only this case (repeatable)")
    ap.add_argument("--timeout", type=int, default=20)
    ap.add_argument("--json", default=None, help="write the report as JSON here")
    ap.add_argument("--quiet", action="store_true",
                    help="only print the table and verdict")
    args = ap.parse_args(argv)

    global QUIET
    QUIET = args.quiet

    goldens_dir = args.dir
    if goldens_dir is None:
        goldens_dir = os.path.join(
            os.path.dirname(os.path.abspath(__file__)),
            "goldens_fmp4" if args.flavour == "fmp4" else "goldens")
    try:
        names = sorted(f for f in os.listdir(goldens_dir) if f.endswith(".json"))
    except OSError as e:
        print("ERROR: cannot list goldens dir %s: %s" % (goldens_dir, e))
        return 2
    if not names:
        print("ERROR: no goldens found under %s (run record.py first)" % goldens_dir)
        return 2

    remaps = []
    for r in args.remap:
        if "=" not in r:
            print("ERROR: --remap must be OLD=NEW, got %r" % r)
            return 2
        old, new = r.split("=", 1)
        remaps.append((old, new))

    goldens = {}
    for fn in names:
        if fn == "skips.json":
            continue
        with open(os.path.join(goldens_dir, fn)) as f:
            g = json.load(f)
        goldens[g["name"]] = g

    # Explicit skips (a skip is a promise: reason recorded at record time,
    # reported here, never a silent failure). Skipped cases are not run.
    skips = {}
    try:
        with open(os.path.join(goldens_dir, "skips.json")) as f:
            skips = json.load(f)
    except OSError:
        pass

    if args.only:
        missing = [n for n in args.only if n not in goldens and n not in skips]
        if missing:
            print("ERROR: unknown case(s): %s (have: %s)" %
                  (", ".join(missing), ", ".join(sorted(set(goldens) | set(skips)))))
            return 2

    def fetch(url, method, headers):
        parts = url.split("/", 3)
        # rebuild base + raw path without normalising dot-segments
        base = "/".join(parts[:3])
        path = "/" + parts[3] if len(parts) > 3 else "/"
        return httputil.raw_request(base, path, method, headers, args.timeout)

    # Preload whole objects for slice checks (also warms the cache so each
    # 206 case does not re-download; failures here surface per-case).
    whole_cache = {"__goldens__": goldens}

    results = []
    for name in sorted(set(goldens) | set(skips)):
        if args.only and name not in args.only:
            continue
        if name in skips and name not in goldens:
            info = skips[name]
            reason = info["reason"] if isinstance(info, dict) else info
            method = info.get("method", "-") if isinstance(info, dict) else "-"
            exp = info.get("status", 0) if isinstance(info, dict) else 0
            results.append({"name": name, "method": method,
                            "url": "-", "expected": exp,
                            "policy": "skipped", "status": "SKIP",
                            "details": ["SKIP: %s" % reason]})
            continue
        g = goldens[name]
        status, details, url = check_case(g, args, remaps, whole_cache, fetch)
        results.append({"name": g["name"], "method": g["request"]["method"],
                        "url": url, "expected": g["response"]["status"],
                        "policy": g["policy"], "status": status,
                        "details": details})

    passed = sum(1 for r in results if r["status"] == "PASS")
    skipped = sum(1 for r in results if r["status"] == "SKIP")
    failed = len(results) - passed - skipped

    print("")
    print("%-20s %-6s %-5s %-6s %s" % ("case", "method", "exp", "result", "detail"))
    for r in results:
        print("%-20s %-6s %-5d %-6s %s" %
              (r["name"], r["method"], r["expected"], r["status"],
               "; ".join(r["details"])))
    print("")
    if failed:
        print("HTTP FAIL: %d/%d cases failed (%d passed, %d skipped) against %s" %
              (failed, len(results), passed, skipped, args.base))
    else:
        print("HTTP PASS: %d/%d cases passed (%d skipped) against %s" %
              (passed, len(results), skipped, args.base))

    if args.json:
        report = {"base": args.base, "template": args.template,
                  "remaps": args.remap, "cases": results,
                  "passed": passed, "failed": failed, "skipped": skipped,
                  "verdict": "FAILED" if failed else "PASSED"}
        tmp = "%s.tmp.%d" % (args.json, os.getpid())
        with open(tmp, "w") as f:
            json.dump(report, f, indent=2, sort_keys=True)
            f.write("\n")
        os.replace(tmp, args.json)
        log("report written to %s (verdict=%s)" % (args.json, report["verdict"]))

    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
