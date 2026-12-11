#!/usr/bin/env bash
#
# tests/selftest/run.sh - mutation-testing driver for the verifier.
#
# For every fault class, corrupt a known-good artifact (inject.py), run the
# verifier against the corrupted copy, and check the verifier fails with the
# EXPECTED error kind (exit code 1). Control runs with no injection must exit 0.
#
# Usage:
#   bash tests/selftest/run.sh [oracle-file]
#     oracle-file: basename under tests/oracle/ffmpeg (default: avc_aac.mp4)
#
# Environment:
#   REF_URL   faithful-reference URL used for the no-false-positives control
#             (default http://127.0.0.1:8001/local/hls/content/avc_aac.mp4/index.m3u8)
#
# Exit code: 0 iff every injection is detected AND every control is clean.
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
TESTS="$(cd "$HERE/.." && pwd)"
ORACLE_FILE="${1:-avc_aac.mp4}"
TS_ART="$TESTS/oracle/ffmpeg/$ORACLE_FILE/ts"
FMP4_ART="$TESTS/oracle/ffmpeg/$ORACLE_FILE/fmp4"
# WebM faults run against the VP9/Opus DASH artifact (the only oracle output
# in Matroska/WebM), whatever --file was given for ts/fmp4.
WEBM_ART="$TESTS/oracle/ffmpeg/vp9_opus.mp4/dash"
REF_URL="${REF_URL:-http://127.0.0.1:8001/local/hls/content/avc_aac.mp4/index.m3u8}"
PYTHON="${PYTHON:-python3}"

for d in "$TS_ART" "$FMP4_ART" "$WEBM_ART"; do
  [ -d "$d" ] || { echo "missing artifact dir: $d" >&2; exit 2; }
done

TMP="$(mktemp -d "${TMPDIR:-/tmp}/selftest.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

pass=0
fail=0
declare -a ROWS

record() { # label injected expected observed verdict
  ROWS+=("$(printf '%-22s | %-9s | %-45s | %-52s | %s' \
    "$1" "$2" "$3" "$4" "$5")")
  if [ "$5" = "PASS" ]; then pass=$((pass + 1)); else fail=$((fail + 1)); fi
}

# run_case <label> <artifact-dir> <proto> <fault> <mode:fail|clean>
#   fail  -> PASS iff verifier exits 1 AND the expected kind(s) are observed
#   clean -> PASS iff verifier exits 0 (negative control / clean control)
run_case() {
  local label="$1" art="$2" proto="$3" fault="$4" mode="$5"
  local res="$TMP/res.$label.json"
  if ! "$PYTHON" "$HERE/inject.py" --artifact "$art" --proto "$proto" \
      --fault "$fault" --result-json "$res" > "$TMP/out.$label.log" 2>&1; then
    record "$label" "$fault" "harness-error" "inject.py failed" "FAIL"
    return
  fi
  local verdict observed expected
  verdict="$("$PYTHON" - "$res" "$mode" <<'EOF'
import json, sys
res = json.load(open(sys.argv[1])); mode = sys.argv[2]
obs = res["observed"]; exp = res["expected"]
if mode == "clean":
    ok = (res["verifier_exit"] == 0 and not obs)
else:
    if res["accept_any"]:
        ok = (res["verifier_exit"] == 1
              and any(k in obs for k in exp))
    else:
        ok = (res["verifier_exit"] == 1
              and all(k in obs for k in exp))
print("PASS" if ok else "FAIL")
EOF
)"
  observed="$("$PYTHON" -c \
    'import json,sys; print("; ".join(json.load(open(sys.argv[1]))["observed"]) or "(none)")' \
    "$res")"
  expected="$("$PYTHON" -c \
    'import json,sys; r=json.load(open(sys.argv[1])); print(("ANY-of: " if r["accept_any"] else "") + ("; ".join(r["expected"]) or "(clean)"))' \
    "$res")"
  record "$label" "$fault" "$expected" "$observed" "$verdict"
}

echo "artifact: tests/oracle/ffmpeg/$ORACLE_FILE  (ffmpeg oracle, known good)"
echo "injector: tests/selftest/inject.py  verifier: tests/verifier/verify_timing.py --full"
echo ""

# --- TS protocol -----------------------------------------------------------
run_case "ts-gap"          "$TS_ART" ts gap          fail
run_case "ts-overlap"      "$TS_ART" ts overlap      fail
run_case "ts-overlap1"     "$TS_ART" ts overlap1     clean
run_case "ts-nonmonotonic" "$TS_ART" ts nonmonotonic fail
run_case "ts-missing"      "$TS_ART" ts missing      fail
run_case "ts-ccerror"      "$TS_ART" ts ccerror      fail
run_case "ts-nopat"        "$TS_ART" ts nopat        fail
run_case "ts-avshift"      "$TS_ART" ts avshift      fail
run_case "ts-control"      "$TS_ART" ts none         clean

# --- fMP4 protocol ---------------------------------------------------------
run_case "fmp4-gap"          "$FMP4_ART" fmp4 gap          fail
run_case "fmp4-overlap"      "$FMP4_ART" fmp4 overlap      fail
run_case "fmp4-overlap1"     "$FMP4_ART" fmp4 overlap1     clean
run_case "fmp4-nonmonotonic" "$FMP4_ART" fmp4 nonmonotonic fail
run_case "fmp4-fragdur"      "$FMP4_ART" fmp4 fragdur      fail
run_case "fmp4-missing"      "$FMP4_ART" fmp4 missing      fail
run_case "fmp4-avshift"      "$FMP4_ART" fmp4 avshift      fail
run_case "fmp4-ptsspan"      "$FMP4_ART" fmp4 ptsspan      fail
run_case "fmp4-control"      "$FMP4_ART" fmp4 none         clean

# --- WebM protocol (same checks, EBML path) ---------------------------------
run_case "webm-gap"          "$WEBM_ART" webm gap          fail
run_case "webm-overlap1"     "$WEBM_ART" webm overlap1     clean
run_case "webm-nonmonotonic" "$WEBM_ART" webm nonmonotonic fail
run_case "webm-missing"      "$WEBM_ART" webm missing      fail
run_case "webm-avshift"      "$WEBM_ART" webm avshift      fail
run_case "webm-fragdur"      "$WEBM_ART" webm fragdur      fail
run_case "webm-control"      "$WEBM_ART" webm none         clean

# --- faithful-reference control (no false positives on known-good server) --
if "$PYTHON" "$TESTS/verifier/verify_timing.py" "$REF_URL" \
    --max-segments 12 > "$TMP/out.ref-control.log" 2>&1; then
  record "ref-control" "(none)" "(clean)" "(none)" "PASS"
else
  record "ref-control" "(none)" "(clean)" "verifier exit=$? (see log)" "FAIL"
fi

printf '\n%-22s | %-9s | %-45s | %-52s | %s\n' \
  "case" "injected?" "expected error kind" "observed error kind(s)" "verdict"
printf '%s\n' \
  "------------------------+-----------+-----------------------------------------------+------------------------------------------------------+--------"
for r in "${ROWS[@]}"; do printf '%s\n' "$r"; done
printf '\nselftest: passed %d, failed %d\n' "$pass" "$fail"
echo "per-case logs: $TMP/out.<case>.log (deleted on exit; rerun to inspect)"
[ "$fail" -eq 0 ]
