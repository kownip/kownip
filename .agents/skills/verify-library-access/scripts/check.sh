#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../../.." && pwd)"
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

MODE="${1:-all}"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/verify-library-access.XXXXXX")"
trap 'rm -rf "$WORK_DIR"' EXIT

failures=0

check_tlc() {
  local name="$1"
  local cfg="$2"
  local spec="$ROOT/docs/tla/${name}.tla"
  local cfg_path="$ROOT/docs/tla/${cfg}.cfg"
  local meta="$WORK_DIR/meta_${cfg}"
  local out="$WORK_DIR/out_${cfg}.log"
  echo "== TLA+ $cfg =="
  if "$JAVA_BIN" -XX:+UseParallelGC -cp "$TLA_JAR" tlc2.TLC \
      -workers 4 -nowarning -noGenerateSpecTE -metadir "$meta" \
      "$spec" -config "$cfg_path" > "$out" 2>&1; then
    local stats
    stats="$(grep -E "distinct states found|Finished in" "$out" | tr '\n' ' ' | sed 's/  */ /g')"
    printf "  PASS  all invariants (%s)\n" "$stats"
  else
    local trace
    trace="$(grep -E "Error:|State [0-9]+:" "$out" | head -n 20 | tr '\n' ' ' | sed 's/  */ /g')"
    printf "  FAIL  %s\n" "$trace"
    failures=$((failures + 1))
  fi
}

check_tlc LibraryAccess LibraryAccess

if [ "$MODE" = "--tla-only" ]; then
  echo
  echo "Summary: failures=$failures"
  [ "$failures" -eq 0 ]
  exit $?
fi

echo "== Rust enforcement & isolation suites =="
cargo test --locked --manifest-path "$ROOT/Cargo.toml" -p moss-accounts --lib -- access::tests
cargo test --locked --manifest-path "$ROOT/Cargo.toml" -p moss-acquisition title_acquisition
cargo test --locked --manifest-path "$ROOT/Cargo.toml" -p moss-search --lib -- http_tests
cargo test --locked --manifest-path "$ROOT/Cargo.toml" -p moss --lib -- server::app_tests_enforce server::events::tests

echo "== Frontend UI & cache invalidation tests =="
(cd "$ROOT/kow/apps/app" && npx vitest run src/events/refresh.test.ts src/admin/pages/Users.test.tsx)

echo
echo "Summary: failures=$failures"
if [ "$failures" -gt 0 ]; then
  exit 1
fi
exit 0
