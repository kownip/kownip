#!/usr/bin/env bash
# verify-playback-history: the recorder model (TLC) and the property tests of
# the playback history and Insights logic (cargo + proptest).
#
# Usage (from anywhere):
#   bash .agents/skills/verify-playback-history/scripts/check.sh            # all (~3 min cold, ~1.5 min warm)
#   bash .agents/skills/verify-playback-history/scripts/check.sh --tla-only # the model only (~1.5 min)
#   bash .agents/skills/verify-playback-history/scripts/check.sh --rust-only
#
# Exit 0: every property of the code holds, every broken variant is caught,
# and every open finding still reproduces as recorded in SKILL.md. Exit 1
# otherwise; the lines marked FAIL say what moved.
#
# Environment: TLA2TOOLS (default ~/.local/lib/tla/tla2tools.jar), JAVA (Java 11+).

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../../.." && pwd)"
TLA="$ROOT/docs/tla"
MODE="${1:-all}"
case "$MODE" in all | --tla-only | --rust-only) ;; *)
    echo "usage: check.sh [--tla-only | --rust-only]" >&2
    exit 2
    ;;
esac

failures=0
fail() {
    echo "  FAIL  $*"
    failures=$((failures + 1))
}

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/verify-playback-history.XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT

# --- TLA+ ------------------------------------------------------------------

run_tlc() { # <cfg path> <log path>
    "$JAVA_BIN" -XX:+UseParallelGC -cp "$TLA_JAR" tlc2.TLC \
        -workers auto -nowarning -noGenerateSpecTE \
        -metadir "$WORK_DIR/meta.$(basename "$2")" \
        "$TLA/PlaybackHistoryRecorder.tla" -config "$1" >"$2" 2>&1
}

stats() { grep -E "^[0-9]+ states generated|^Finished in" "$1" | tr '\n' ' ' | sed 's/  */ /g'; }
violated() { grep -E "^Error: .*(Invariant|property) [A-Za-z]+ (is|was) violated" "$1" | head -n 1 | sed -E 's/.*(Invariant|property) ([A-Za-z]+) .*/\2/'; }

# A config the code must pass.
must_pass() { # <cfg name>
    local log="$WORK_DIR/$1.log"
    echo "== TLA+ $1"
    if run_tlc "$TLA/$1.cfg" "$log"; then
        echo "  PASS  $(stats "$log")"
    else
        fail "$1: $(violated "$log") broken; read the trace with /statechart"
        grep -E "^State [0-9]+: <" "$log" | sed -E 's/ line .*//' | head -n 30 | sed 's/^/        /'
    fi
}

# A derived config that must fail with <property>: a broken variant, or an open finding.
must_fail() { # <label> <base cfg> <INVARIANTS|PROPERTIES> <property> <sed script for the constants> <break|finding>
    local label="$1" base="$2" section="$3" property="$4" edit="$5" kind="$6"
    local cfg="$WORK_DIR/$label.cfg" log="$WORK_DIR/$label.log"
    # The base config's constants and spec, checking only <property>.
    sed -n '/^CONSTANTS/,/^SPECIFICATION/p' "$TLA/$base.cfg" | sed -E "${edit:-s/^//}" >"$cfg"
    printf '\n%s %s\n' "$section" "$property" >>"$cfg"
    run_tlc "$cfg" "$log" || true
    local got
    got="$(violated "$log")"
    if [ "$got" = "$property" ]; then
        echo "  ok    $kind $label: $property fails ($(stats "$log"))"
    elif [ -z "$got" ] && grep -q "No error has been found" "$log"; then
        if [ "$kind" = finding ]; then
            fail "finding $label no longer reproduces: $property holds. Confirm the fix, move $property to PlaybackHistoryRecorder.cfg and update SKILL.md"
        else
            fail "broken variant $label is not caught: $property holds. The model no longer guards this code"
        fi
    else
        fail "$kind $label: expected $property to fail, got '${got:-an error}'"
        grep -E "^Error|^State [0-9]+: <" "$log" | sed -E 's/ line .*//' | head -n 20 | sed 's/^/        /'
    fi
}

tla() {
    TLA_JAR="${TLA2TOOLS:-$HOME/.local/lib/tla/tla2tools.jar}"
    if [ -n "${JAVA:-}" ]; then
        JAVA_BIN="$JAVA"
    elif [ -x "/opt/homebrew/opt/openjdk/bin/java" ]; then
        JAVA_BIN="/opt/homebrew/opt/openjdk/bin/java"
    else
        JAVA_BIN="$(command -v java || true)"
    fi
    if [ ! -f "$TLA_JAR" ]; then
        echo "error: tla2tools.jar not found at $TLA_JAR (set TLA2TOOLS)" >&2
        exit 2
    fi
    if [ -z "$JAVA_BIN" ] || [ ! -x "$JAVA_BIN" ]; then
        echo "error: java not found (set JAVA or install openjdk)" >&2
        exit 2
    fi

    # The code: every property holds.
    must_pass PlaybackHistoryRecorder
    must_pass PlaybackHistoryRecorderTwo

    # Broken variants of the code: each must be caught by the property named.
    echo "== TLA+ broken variants (each must fail)"
    local brk='s/Break = "none"/Break = "@"/'
    must_fail forget_dirty PlaybackHistoryRecorder INVARIANTS ForgottenRowIsFinal "${brk/@/forget_dirty}" break
    must_fail forget_open PlaybackHistoryRecorder INVARIANTS ForgottenRowIsFinal "${brk/@/forget_open}" break
    must_fail no_close_newer PlaybackHistoryRecorder PROPERTIES ForgetsOnlyFinalRows "${brk/@/no_close_newer}" break
    must_fail clean_on_failed_write PlaybackHistoryRecorder INVARIANTS CleanMeansStored "${brk/@/clean_on_failed_write}" break
    must_fail measure_no_max PlaybackHistoryRecorder PROPERTIES StoredNeverGoesBack "${brk/@/measure_no_max}" break
    must_fail watch_no_cap PlaybackHistoryRecorder INVARIANTS ClosedRowBounds "${brk/@/watch_no_cap}" break
    must_fail write_changed_only PlaybackHistoryRecorder PROPERTIES FailedWriteWrittenLater "${brk/@/write_changed_only}" break

    # Open findings: each must still fail as recorded in SKILL.md.
    echo "== TLA+ open findings (each must still fail)"
    must_fail F1-sweep PlaybackHistoryRecorderFindings INVARIANTS FinalRowHasWhatTheRegistryCounted 's/Split = TRUE/Split = FALSE/' finding
    must_fail F2-in-flight PlaybackHistoryRecorderFindings INVARIANTS FinalRowHasWhatTheRegistryCounted 's/Sweeps = TRUE/Sweeps = FALSE/' finding
    must_fail F3-save-after-close PlaybackHistoryRecorderFindings INVARIANTS FinalRowHasTheLastSave '' finding
    must_fail F4-startup-write PlaybackHistoryRecorderFindings PROPERTIES EveryStoredRowCloses '' finding
}

# --- Rust ------------------------------------------------------------------

cargo_test() { # <package> <args...>
    local package="$1"
    shift
    cargo test --locked --manifest-path "$ROOT/Cargo.toml" -p "$package" --lib "$@"
}

# An ignored finding test must still fail.
finding_test() { # <package> <test path> <finding>
    local log="$WORK_DIR/rust-$3.log"
    if cargo_test "$1" "$2" -- --ignored --exact >"$log" 2>&1; then
        fail "finding $3 no longer reproduces: $2 passes. Confirm the fix, drop its #[ignore] and update SKILL.md"
    elif grep -q "1 failed" "$log"; then
        echo "  ok    finding $3: $2 fails"
    else
        fail "finding $3: $2 did not run (see $log)"
        tail -n 20 "$log" | sed 's/^/        /'
    fi
}

suite() { # <label> <package> <filter>
    local log="$WORK_DIR/rust-$1.log"
    echo "== Rust: $1"
    if cargo_test "$2" "$3" >"$log" 2>&1; then
        grep -E "^test result" "$log" | sed 's/^/  PASS  /'
    else
        fail "$1 ($2 $3)"
        grep -E "^test .* FAILED|panicked|^error" "$log" | head -n 20 | sed 's/^/        /'
    fi
}

rust() {
    suite "playback history (logic properties, recorder)" moss-playback history::
    suite "insights (buckets, plays, range read)" moss-admin insights::
    suite "daily record" moss-admin metricshistory::daily

    echo "== Rust open findings (each must still fail)"
    finding_test moss-playback history::recorder::tests::findings::finding_bytes_before_expiry_are_lost_when_the_sweep_comes_first F1
    finding_test moss-playback history::recorder::tests::findings::finding_a_save_after_the_close_is_lost F3
    finding_test moss-admin insights::tests::props::prop_range_read_keeps_the_previous_session F6
    finding_test moss-admin insights::tests::props::prop_range_read_groups_like_the_whole_history F6
    finding_test moss-playback history::recorder::tests::findings::finding_close_left_open_takes_a_later_sessions_position F5
}

case "$MODE" in
all)
    tla
    rust
    ;;
--tla-only) tla ;;
--rust-only) rust ;;
esac

echo
echo "Summary: failures=$failures"
[ "$failures" -eq 0 ]
