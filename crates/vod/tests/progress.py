#!/usr/bin/env python3
"""tests/progress.py - one-command scoreboard for the nginx-vod-module Rust port.

Measures the port against the PLAN.md section 1 verification ladder (L0-L5)
by RUNNING the existing harness tools via subprocess and parsing their
verdicts. It never reimplements a check and never invents a number: every
count comes from a tool's own documented output in this same run.

Usage:
    python3 tests/progress.py --go-base http://127.0.0.1:8080
    python3 tests/progress.py --go-base http://127.0.0.1:8080 --json /tmp/progress.json
    python3 tests/progress.py --go-base http://127.0.0.1:8080 --update-baseline

Bases (see PLAN.md section 13, R6):
    --go-base      the vod server under test (no default: without it every
                   Go check is UNMEASURED, never silently passed).
    --ref-base     faithful reference oracle (default http://127.0.0.1:8001).
                   Feeds the L3 byte-differential and the selftest REF_URL.
    --oracle-base  ffmpeg oracle (default http://127.0.0.1:18080). Probed for
                   reachability and reported; no check fetches oracle
                   manifests (that sweep stays `bash tests/run_checks.sh
                   tests/oracle/ffmpeg`, see the README).

Ladder mapping (PLAN.md section 1, "L0-L5 verification ladder"):
    L0  timing/transport/manifest consistency  <- verify_timing.py per cell
    L1  URL grammar + malformed-input table     <- verify_grammar.py (grammar;
                                                   the mutation table has no Go
                                                   runner yet: reported missing)
    L2  golden comparison, offline, no docker   <- verify_goldens.py
    L3  byte-differential vs the reference       <- compare_servers.py
    L4  decoder validation (ffprobe)             <- NO TOOL (tests/player/
                                                   does not exist): UNMEASURED
    L5  WebM + subtitle verification, limits,   <- NO TOOL: UNMEASURED
        load, fuzz
    Harness health (not ladder rungs, same table): HTTP semantics
    (verify_http.py), fault-injection selftest (selftest/run.sh), freshness
    (check_freshness.py), cargo tests (cargo test).

Exit codes (documented, see README):
    0  no regression vs baseline and every required rung (L0-L3) measured.
    1  REGRESSION: a check's passed count fell, its failed count rose, or its
       skipped count rose versus tests/progress/baseline.json.
    2  a required rung (L0-L3) is UNMEASURED (server unreachable, tool error,
       or no --go-base). L4/L5 are aspirational and never affect the exit.

Stdlib only.
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))  # tests/
TESTS = HERE
REPO = os.path.dirname(HERE)
PLAYER = os.path.join(os.path.dirname(os.path.abspath(__file__)),
                      "player", "validate_playback.py")
SUBTITLES = os.path.join(os.path.dirname(os.path.abspath(__file__)),
                         "verifier", "verify_subtitles.py")
BASELINE_PATH = os.path.join(HERE, "progress", "baseline.json")

PROTOS = ("hls", "hlsfmp4", "dash")
PROTO_PATH = {"hls": "local/hls/content", "hlsfmp4": "local/hlsfmp4/content",
              "dash": "local/dash/content"}
MANIFEST = {"hls": "index.m3u8", "hlsfmp4": "index.m3u8", "dash": "manifest.mpd"}

# Codec masks transcribed from tests/run_reference.sh (hls_accepts_video /
# hls_accepts_audio): a protocol that cannot carry a codec answers 400, which
# is correct behaviour, not a failure - so those cells are SKIPPED exactly as
# the reference sweep skips them. Any drift from run_reference.sh is a bug.
HLS_VIDEO_OK = {"h264", "hevc", "av1"}
HLS_AUDIO_OK = {"aac", "ac3", "eac3", "mp3", "dts", "flac"}

REQUIRED_RUNGS = ("L0", "L1", "L2", "L3")


def run(cmd, timeout, env=None):
    """Run a tool; return (rc, stdout+stderr). Never raises on tool failure."""
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout,
                           env=env, cwd=REPO)
    except FileNotFoundError as e:
        return None, "not found: %s" % e
    except subprocess.TimeoutExpired:
        return None, "timed out after %ds: %s" % (timeout, " ".join(cmd))
    return p.returncode, (p.stdout or "") + (p.stderr or "")


def http_reachable(base, timeout=5):
    """Any HTTP response (even 404) means reachable; an exception means not."""
    try:
        req = urllib.request.Request(base.rstrip("/") + "/", method="GET")
        urllib.request.urlopen(req, timeout=timeout)
        return True, ""
    except urllib.error.HTTPError:
        return True, ""  # the server answered: reachable
    except Exception as e:  # noqa: BLE001 - reachability probe verdict
        return False, "%s: %s" % (type(e).__name__, e)


def corpus_media():
    files = []
    d = os.path.join(TESTS, "corpus", "files")
    for fn in sorted(os.listdir(d)):
        if fn.endswith((".mp4", ".mkv")):
            files.append(fn)
    return files


def probe_codecs(path):
    """'video audio' codec names via ffprobe, or None when unavailable."""
    if shutil.which("ffprobe") is None:
        return None
    out = []
    for sel in ("v:0", "a:0"):
        rc, txt = run(["ffprobe", "-v", "error", "-select_streams", sel,
                       "-show_entries", "stream=codec_name", "-of", "csv=p=0",
                       path], timeout=30)
        name = (txt.strip().split(",")[0].strip() if rc == 0 and txt.strip()
                else "none")
        out.append(name)
    return tuple(out)


def go_url(go_base, proto, fixture):
    return "%s/%s/%s/%s" % (go_base.rstrip("/"), PROTO_PATH[proto], fixture,
                            MANIFEST[proto])


# ---------------------------------------------------------------------------
# checks: each returns {"status", "passed", "failed", "skipped", "detail"}
# ---------------------------------------------------------------------------

def check_timing(go_base, args):
    cells = []  # (proto, fixture, disposition, note)
    corpus_dir = os.path.join(TESTS, "corpus", "files")
    for fixture in corpus_media():
        if "nocues" in fixture:
            # By design: unknown Segment size, no Cues; the server must
            # reject it (run_reference.sh documents the same skip).
            for proto in PROTOS:
                cells.append((proto, fixture, "skip",
                              "unknown Segment size, rejected by design"))
            continue
        codecs = probe_codecs(os.path.join(corpus_dir, fixture))
        for proto in PROTOS:
            if (proto in ("hls", "hlsfmp4") and codecs is not None
                    and (codecs[0] not in HLS_VIDEO_OK
                         or codecs[1] not in HLS_AUDIO_OK)):
                cells.append((proto, fixture, "skip",
                              "codec mask: %s/%s not carried by %s"
                              % (codecs[0], codecs[1], proto)))
                continue
            url = go_url(go_base, proto, fixture)
            with tempfile.TemporaryDirectory() as tmp:
                rep = os.path.join(tmp, "report.json")
                rc, out = run(
                    [sys.executable, "tests/verifier/verify_timing.py", url,
                     "--max-segments", str(args.max_segments),
                     "--json", rep],
                    timeout=args.timeout)
                rep_exists = os.path.exists(rep)
                rep_errors = ""
                rep_verdict = ""
                if rep_exists:
                    try:
                        repj = json.load(open(rep))
                        rep_verdict = repj.get("verdict", "")
                        errs = repj.get("errors", [])
                        if errs:
                            e0 = errs[0]
                            rep_errors = (e0.get("kind", str(e0))
                                          if isinstance(e0, dict)
                                          else str(e0))[:160]
                    except (ValueError, OSError):
                        rep_exists = False
            if rc is None:
                return unmeasured("verify_timing.py did not run: %s" % out)
            if rc == 0 and rep_exists and rep_verdict == "PASSED":
                cells.append((proto, fixture, "pass", ""))
            elif rc == 0 and rep_exists:
                cells.append((proto, fixture, "fail",
                              "rc=0 but verdict=%r %s"
                              % (rep_verdict, rep_errors)))
            elif rc == 0:
                reason = "no verifiable container (WebM)"
                m = re.search(r"SKIPPED[^\n]*\n?(.*)", out)
                if m and m.group(0).strip():
                    reason = m.group(0).strip()[:160]
                cells.append((proto, fixture, "skip", reason))
            else:
                detail = rep_errors
                if not detail:
                    last = [ln for ln in out.splitlines() if ln.strip()]
                    detail = last[-1][:160] if last else "rc=%d" % rc
                cells.append((proto, fixture, "fail", detail))
    passed = sum(1 for c in cells if c[2] == "pass")
    failed = sum(1 for c in cells if c[2] == "fail")
    skipped = sum(1 for c in cells if c[2] == "skip")
    fails = ["%s %s: %s" % (p, f, n) for p, f, d, n in cells if d == "fail"]
    detail = "%d cells (%d fixtures x %d protos)" % (
        len(cells), len(set(f for _, f, _, _ in cells)), len(PROTOS))
    if fails:
        detail += "; failures: " + "; ".join(fails[:8])
        if len(fails) > 8:
            detail += " (+%d more)" % (len(fails) - 8)
    return {"status": "measured", "passed": passed, "failed": failed,
            "skipped": skipped, "detail": detail}


def check_grammar(go_base, args):
    urls = [go_url(go_base, p, "avc_aac.mp4") for p in PROTOS]
    passed = failed = 0
    bad = []
    for url in urls:
        with tempfile.TemporaryDirectory() as tmp:
            rep = os.path.join(tmp, "report.json")
            rc, out = run(
                [sys.executable, "tests/verifier/verify_grammar.py", url,
                 "--json", rep],
                timeout=args.timeout)
            try:
                repj = json.load(open(rep))
                rep_ok = True
            except (ValueError, OSError):
                repj, rep_ok = {}, False
        if rc is None:
            return unmeasured("verify_grammar.py did not run: %s" % out)
        if rep_ok:
            passed += repj.get("passed", 0)
            failed += repj.get("failed", 0)
            for r in repj.get("rules", []):
                if r.get("status") != "PASS":
                    bad.append("%s: %s" % (url.rsplit("/", 2)[-2],
                                           r.get("name", r)))
        else:
            failed += 1
            bad.append("%s: no report (rc=%s)" % (url, rc))
    detail = "%d rules over %d manifests (hls/hlsfmp4/dash avc_aac.mp4)" % (
        passed + failed, len(urls))
    if bad:
        detail += "; failed: " + "; ".join(bad[:8])
    return {"status": "measured", "passed": passed, "failed": failed,
            "skipped": 0, "detail": detail}


def check_goldens(go_base, args):
    # No --json exists; the documented verdict lines are
    # "MATCH <proto> <file>" and the summary "goldens: matched M, failed F".
    # Parsing is line-anchored (^MATCH/^FAIL) so a diff body can never
    # miscount. Flagged as fragile in the README only in that a tool-side
    # rewording would show up as UNMEASURED, never as a pass.
    rc, out = run(
        [sys.executable, "tests/verifier/verify_goldens.py",
         go_base.rstrip("/"), os.path.join(TESTS, "goldens", "reference")],
        timeout=args.timeout * 4)
    if rc is None:
        return unmeasured("verify_goldens.py did not run: %s" % out)
    m = re.search(r"^goldens: matched (\d+), failed (\d+)", out, re.M)
    if not m:
        return unmeasured("verify_goldens.py output unparseable: %s"
                          % out[-500:])
    matched, nfailed = int(m.group(1)), int(m.group(2))
    fails = re.findall(r"^FAIL (\S+ \S+)", out, re.M)
    detail = "reference goldens (%d compared)" % (matched + nfailed)
    if fails:
        detail += "; failed: " + "; ".join(fails[:8])
    return {"status": "measured", "passed": matched, "failed": nfailed,
            "skipped": 0, "detail": detail}


def check_differential(go_base, ref_base, args):
    # Same positive-control shape as tests/differential/run.sh (mp4 fixtures
    # only): .mkv is excluded because the faithful reference cannot read it
    # at all, and the MKV-enabled image carries the known last-GOP defect.
    corpus_dir = os.path.join(TESTS, "corpus", "files")
    fixtures = ",".join(sorted(f for f in os.listdir(corpus_dir)
                               if f.endswith(".mp4")))
    rc, out = run(
        [sys.executable, "tests/differential/compare_servers.py",
         "--a", ref_base.rstrip("/"), "--b", go_base.rstrip("/"),
         "--fixtures", fixtures, "--protocols", ",".join(PROTOS),
         "--allow", os.path.join(TESTS, "differential", "allow.json")],
        timeout=args.timeout * 6)
    if rc is None:
        return unmeasured("compare_servers.py did not run: %s" % out)
    m = re.search(r"^differential: (\d+)/(\d+) fixture x protocol PASS, "
                  r"(\d+) allowed, (\d+) FAIL", out, re.M)
    if not m:
        return unmeasured("compare_servers.py output unparseable: %s"
                          % out[-500:])
    npass, total = int(m.group(1)), int(m.group(2))
    nallowed, nfail = int(m.group(3)), int(m.group(4))
    bad = []
    for ln in out.splitlines():
        # Table rows: "<fixture> <proto> PASS(..)/FAIL(..)/ERROR(..) ...".
        # A row fails if any artifact column carries FAIL/ERROR/DIFFER.
        if re.search(r"\b(FAIL|ERROR|DIFFER)\(", ln):
            parts = ln.split()
            if len(parts) >= 2 and parts[1] in PROTOS:
                bad.append("%s %s" % (parts[0], parts[1]))
    detail = "ref vs go, .mp4 fixtures (%d pairs)" % total
    if nallowed:
        detail += "; %d allowed by registered deviations" % nallowed
    if bad:
        detail += "; differ: " + "; ".join(bad[:8])
    return {"status": "measured", "passed": npass, "failed": nfail,
            "skipped": nallowed, "detail": detail}


def check_http(go_base, args):
    # Default (reference) flavour: the documented entry point, no extra
    # flags. A missing TS muxer (M4) therefore shows as FAIL, not as a skip.
    with tempfile.TemporaryDirectory() as tmp:
        rep = os.path.join(tmp, "report.json")
        rc, out = run(
            [sys.executable, "tests/http_semantics/verify_http.py",
             "--base", go_base.rstrip("/"), "--json", rep, "--quiet"],
            timeout=args.timeout * 2)
        try:
            repj = json.load(open(rep))
            rep_ok = True
        except (ValueError, OSError):
            repj, rep_ok = {}, False
    if rc is None:
        return unmeasured("verify_http.py did not run: %s" % out)
    if not rep_ok:
        return unmeasured("verify_http.py wrote no report (rc=%s): %s"
                          % (rc, out[-500:]))
    fails = [r.get("name", "?") for r in repj.get("results", [])
             if r.get("status") not in ("PASS", "SKIP")]
    detail = "HTTP semantics vs reference goldens"
    if fails:
        detail += "; failed: " + "; ".join(fails[:8])
    return {"status": "measured", "passed": repj.get("passed", 0),
            "failed": repj.get("failed", 0),
            "skipped": repj.get("skipped", 0), "detail": detail}


def check_selftest(ref_base, args):
    # Documented entry point; REF_URL points the no-false-positives control
    # at the configured reference.
    env = dict(os.environ)
    env["REF_URL"] = "%s/local/hls/content/avc_aac.mp4/index.m3u8" % (
        ref_base.rstrip("/"))
    rc, out = run(["bash", "tests/selftest/run.sh"], timeout=args.timeout * 4,
                  env=env)
    if rc is None:
        return unmeasured("selftest/run.sh did not run: %s" % out)
    m = re.search(r"^selftest: passed (\d+), failed (\d+)", out, re.M)
    if not m:
        return unmeasured("selftest/run.sh output unparseable: %s"
                          % out[-500:])
    detail = "fault-injection controls"
    fails = [ln.strip() for ln in out.splitlines()
             if ln.rstrip().endswith("| FAIL")]
    if fails:
        detail += "; failed: " + "; ".join(fails[:5])
    return {"status": "measured", "passed": int(m.group(1)),
            "failed": int(m.group(2)), "skipped": 0, "detail": detail}


def check_freshness(args):
    rc, out = run([sys.executable, "tests/tools/check_freshness.py"],
                  timeout=args.timeout)
    if rc is None:
        return unmeasured("check_freshness.py did not run: %s" % out)
    ok = sum(int(n) for n in re.findall(r"OK - (\d+) file\(s\)", out))
    stale = sum(int(n) for n in re.findall(r"STALE: (\d+) file\(s\)", out))
    skipped = len(re.findall(r"could not inspect", out))
    detail = "reference container bytes vs host corpus"
    if stale:
        detail += "; STALE containers - restart before trusting any sweep"
    return {"status": "measured", "passed": ok, "failed": stale,
            "skipped": skipped, "detail": detail}


def check_gotests(args):
    """Cargo unit and integration tests (name kept for the scoreboard rows)."""
    rc, out = run(["cargo", "test", "--locked"], timeout=args.timeout * 4)
    if rc is None:
        return unmeasured("cargo test did not run: %s" % out)
    ok = sum(int(n) for n in re.findall(r"(\d+) passed", out))
    failed = sum(int(n) for n in re.findall(r"(\d+) failed", out))
    skipped = sum(int(n) for n in re.findall(r"(\d+) ignored", out))
    detail = "cargo test --locked"
    bad = re.findall(r"^test (\S+) \.\.\. FAILED", out, re.M)
    if bad:
        detail += "; failed: " + "; ".join(bad[:8])
    return {"status": "measured", "passed": ok, "failed": failed,
            "skipped": skipped, "detail": detail}


def check_player(go_base, args):
    """L4: a real decoder consumes the Go server's output (ffmpeg + frame
    accounting). HLS-fMP4, DASH, and the DASH WebM representation - the last one
    because the reference's own WebM does not decode and our gate is
    decodability, not byte-equality (PLAN.md D9)."""
    cases = [
        ("hlsfmp4", "/local/hlsfmp4/content/avc_aac.mp4/index.m3u8"),
        ("dash", "/local/dash/content/avc_aac.mp4/manifest.mpd"),
        ("dash-webm", "/local/dash/content/vp9_opus.mp4/manifest.mpd"),
    ]
    passed = failed = 0
    bad = []
    for label, path in cases:
        rc, out = run([sys.executable, PLAYER, go_base.rstrip("/") + path,
                       "--quiet"], timeout=args.timeout * 4)
        if rc is None:
            return unmeasured("player validation did not run: %s" % out)
        if rc == 0:
            passed += 1
        else:
            failed += 1
            bad.append(label)
    detail = "%d manifests decoded with ffmpeg + frame accounting" % len(cases)
    if bad:
        detail += "; failed: " + ", ".join(bad)
    return {"status": "measured", "passed": passed, "failed": failed,
            "skipped": 0, "detail": detail}


def check_subtitles(go_base, args):
    """L5 (first half): the served WebVTT manifests and payloads."""
    rc, out = run([sys.executable, SUBTITLES, "--base", go_base],
                  timeout=args.timeout * 4)
    if rc is None:
        return unmeasured("subtitle verifier did not run: %s" % out)
    m = re.search(r"SUBTITLES (PASS|FAIL): (\d+)/(\d+) checks passed"
                  r"(?:, (\d+) skipped)?", out)
    if not m:
        return unmeasured("subtitle verifier produced no verdict")
    ok, total = int(m.group(2)), int(m.group(3))
    skipped = int(m.group(4) or 0)
    return {"status": "measured", "passed": ok, "failed": total - ok - skipped,
            "skipped": skipped, "detail": "WebVTT manifests + payloads"}


def check_limits(args):
    """L5 (second half): the reference's resource limits, enforced end to end.
    Fuzzing is deliberately NOT run here - it is a long-running target
    (go test -fuzz, minutes), not a scoreboard step."""
    rc, out = run(["go", "test", "-count=1", "-run", "Limit",
                   "./internal/mp4/", "./internal/mkv/", "./internal/media/",
                   "./internal/ebml/"], timeout=args.timeout * 4)
    if rc is None:
        return unmeasured("limit tests did not run: %s" % out)
    ok = len(re.findall(r"^ok\s", out, re.M))
    failed = len(re.findall(r"^FAIL\s", out, re.M))
    return {"status": "measured", "passed": ok, "failed": failed, "skipped": 0,
            "detail": "limits enforced end to end (fuzz is a separate target)"}


def unmeasured(reason):
    return {"status": "unmeasured", "passed": 0, "failed": 0, "skipped": 0,
            "detail": "", "reason": reason}


# ---------------------------------------------------------------------------
# scoreboard
# ---------------------------------------------------------------------------

def build_scoreboard(args):
    go_ok, go_err = (False, "no --go-base given")
    ref_ok, ref_err = http_reachable(args.ref_base)
    oracle_ok, oracle_err = http_reachable(args.oracle_base)
    if args.go_base:
        go_ok, go_err = http_reachable(args.go_base)

    checks = {}
    if not go_ok:
        reason = ("no --go-base given (pass one to measure the port)"
                  if not args.go_base
                  else "go server unreachable at %s: %s"
                  % (args.go_base, go_err))
        for name in ("timing", "grammar", "goldens", "http"):
            checks[name] = unmeasured(reason)
        checks["differential"] = unmeasured(
            reason if args.go_base else
            "no --go-base given (pass one to measure the port)")
    else:
        checks["timing"] = check_timing(args.go_base, args)
        checks["grammar"] = check_grammar(args.go_base, args)
        checks["goldens"] = check_goldens(args.go_base, args)
        checks["http"] = check_http(args.go_base, args)
        if ref_ok:
            checks["differential"] = check_differential(
                args.go_base, args.ref_base, args)
        else:
            checks["differential"] = unmeasured(
                "reference unreachable at %s: %s" % (args.ref_base, ref_err))
    checks["player"] = (check_player(args.go_base, args) if go_ok
                        else unmeasured("go server unreachable"))
    checks["subtitles"] = (check_subtitles(args.go_base, args) if go_ok
                           else unmeasured("go server unreachable"))
    checks["limits"] = check_limits(args)
    checks["selftest"] = check_selftest(args.ref_base, args)
    checks["freshness"] = check_freshness(args)
    checks["gotests"] = check_gotests(args)

    rung_of = {"timing": "L0", "grammar": "L1", "goldens": "L2",
               "differential": "L3", "player": "L4",
               "subtitles": "L5", "limits": "L5"}
    rungs = {}
    for rung, check_name, about in (
            ("L0", ("timing",), "timeline + transport + manifest consistency"),
            ("L1", ("grammar",), "URL grammar (+mutation table: no Go runner)"),
            ("L2", ("goldens",), "golden comparison, offline"),
            ("L3", ("differential",), "byte-differential vs the reference"),
            ("L4", ("player",),
             "decoder validation: ffmpeg decodes every stream, frame accounting"),
            ("L5", ("subtitles", "limits"),
             "WebM + subtitle verification and the reference's resource limits "
             "(fuzz is a separate long-running target)")):
        names = tuple(check_name)
        cs = [checks[n] for n in names]
        if any(c["status"] == "unmeasured" for c in cs):
            status = "unmeasured"
            reason = "; ".join(c.get("reason", "") for c in cs
                               if c["status"] == "unmeasured")
        elif any(c["failed"] > 0 for c in cs):
            status = "gap"
            reason = " / ".join(c.get("detail", "") for c in cs
                                if c.get("detail"))
        else:
            status = "covered"
            reason = " / ".join(c.get("detail", "") for c in cs
                                if c.get("detail"))
        rungs[rung] = {"status": status, "check": "+".join(names),
                       "about": about, "required": rung in REQUIRED_RUNGS,
                       "reason": reason}

    return {"checks": checks, "rungs": rungs,
            "servers": {
                "go": {"base": args.go_base, "reachable": go_ok,
                       "error": "" if go_ok else go_err},
                "ref": {"base": args.ref_base, "reachable": ref_ok,
                        "error": "" if ref_ok else ref_err},
                "oracle": {"base": args.oracle_base, "reachable": oracle_ok,
                           "error": "" if oracle_ok else oracle_err}}}


def load_baseline():
    try:
        with open(BASELINE_PATH) as f:
            return json.load(f)
    except (OSError, ValueError):
        return {"checks": {}}


def diff_baseline(checks, baseline):
    """Per-check delta vs baseline. Returns (lines, regressed_bool)."""
    lines = []
    regressed = False
    base_checks = baseline.get("checks", {})
    for name, cur in checks.items():
        base = base_checks.get(name)
        if base is None or cur["status"] == "unmeasured":
            continue
        deltas = []
        for key in ("passed", "failed", "skipped"):
            b, c = base.get(key, 0), cur.get(key, 0)
            if b != c:
                deltas.append("%s %d->%d (%+d)" % (key, b, c, c - b))
        bad = (cur["passed"] < base.get("passed", 0)
               or cur["failed"] > base.get("failed", 0)
               or cur["skipped"] > base.get("skipped", 0))
        if bad:
            regressed = True
            lines.append("REGRESSION %s: %s" % (name, "; ".join(deltas)))
        elif deltas:
            lines.append("improved %s: %s" % (name, "; ".join(deltas)))
    return lines, regressed


def port_level(rungs):
    """Highest consecutive COVERED rung from L0; and what's missing next."""
    level = None
    missing = ""
    for rung in ("L0", "L1", "L2", "L3", "L4", "L5"):
        r = rungs[rung]
        if r["status"] == "covered":
            level = rung
        else:
            if r["status"] == "gap":
                missing = "%s: %s" % (rung, r["reason"])
            else:
                missing = "%s unmeasured: %s" % (rung, r["reason"])
            break
    return level, missing


def main(argv=None):
    ap = argparse.ArgumentParser(
        description="Scoreboard: measure the Go VOD port against the L0-L5 "
                    "ladder by running the harness tools.")
    ap.add_argument("--go-base", default=None)
    ap.add_argument("--ref-base", default="http://127.0.0.1:8001")
    ap.add_argument("--oracle-base", default="http://127.0.0.1:18080")
    ap.add_argument("--json", default=None)
    ap.add_argument("--update-baseline", action="store_true")
    ap.add_argument("--max-segments", type=int, default=8)
    ap.add_argument("--timeout", type=int, default=60,
                    help="per-tool-call timeout in seconds")
    args = ap.parse_args(argv)

    board = build_scoreboard(args)
    checks, rungs = board["checks"], board["rungs"]
    baseline = load_baseline()
    dlines, regressed = diff_baseline(checks, baseline)

    unmeasured_required = [r for r in REQUIRED_RUNGS
                           if rungs[r]["status"] == "unmeasured"]

    red = green = reset = ""
    if sys.stdout.isatty():
        red, green, reset = "\033[31m", "\033[32m", "\033[0m"

    order = ["timing", "grammar", "goldens", "differential", "player",
             "subtitles", "limits", "http", "selftest", "freshness",
             "gotests"]
    rung_of = {"timing": "L0", "grammar": "L1", "goldens": "L2",
               "differential": "L3", "player": "L4", "subtitles": "L5",
               "limits": "L5", "http": "meta", "selftest": "meta",
               "freshness": "meta", "gotests": "meta"}
    print("%-12s %-5s %-10s %5s %5s %5s  %s" %
          ("check", "rung", "status", "pass", "fail", "skip", "note"))
    print("-" * 100)
    for name in order:
        c = checks[name]
        base = baseline.get("checks", {}).get(name)
        delta = ""
        if base is not None and c["status"] == "measured":
            parts = []
            for key in ("passed", "failed", "skipped"):
                d = c[key] - base.get(key, 0)
                if d:
                    parts.append("%s%+d" % (key[0], d))
            delta = " [%s]" % ",".join(parts) if parts else ""
        note = (c.get("reason") or c.get("detail", ""))[:60]
        line = ("%-12s %-5s %-10s %5d %5d %5d  %s%s" %
                (name, rung_of[name], c["status"].upper(), c["passed"],
                 c["failed"], c["skipped"], note, delta))
        if (c["status"] == "measured" and base is not None
                and (c["passed"] < base.get("passed", 0)
                     or c["failed"] > base.get("failed", 0)
                     or c["skipped"] > base.get("skipped", 0))):
            line = red + line + reset
        print(line)
    print("-" * 100)
    print("rungs: " + "  ".join(
        "%s=%s" % (r, rungs[r]["status"].upper())
        for r in ("L0", "L1", "L2", "L3", "L4", "L5")))
    for dl in dlines:
        if dl.startswith("REGRESSION"):
            print(red + dl + reset)
        else:
            print(green + dl + reset if green else dl)

    level, missing = port_level(rungs)
    covered = sum(1 for r in rungs if rungs[r]["status"] == "covered")
    final = "port at %s; rungs covered %d/6" % (
        level if level else "below L0", covered)
    if missing:
        final += "; next: %s" % missing[:160]
    if regressed:
        final += "; REGRESSION vs baseline"
    if unmeasured_required:
        final += "; UNMEASURED required: %s" % ",".join(unmeasured_required)
    print(final)

    if args.json:
        with open(args.json, "w") as f:
            json.dump(board, f, indent=2, sort_keys=True)
            f.write("\n")
    if args.update_baseline:
        os.makedirs(os.path.dirname(BASELINE_PATH), exist_ok=True)
        tmp = BASELINE_PATH + ".tmp.%d" % os.getpid()
        with open(tmp, "w") as f:
            json.dump({"checks": checks}, f, indent=2, sort_keys=True)
            f.write("\n")
        os.replace(tmp, BASELINE_PATH)
        print("baseline rewritten: %s" % BASELINE_PATH)

    # --update-baseline is a deliberate acceptance of the deltas it just printed:
    # exiting non-zero made a successful baseline update look like a failed gate
    # (measured 2026-10-20, `make scoreboard-baseline` reported Error 1 while
    # having rewritten the file correctly).
    if regressed and not args.update_baseline:
        return 1
    if unmeasured_required:
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
