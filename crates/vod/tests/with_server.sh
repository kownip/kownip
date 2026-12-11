#!/usr/bin/env bash
#
# Runs a command against a vod-test-server over the corpus, then stops it.
#
#   VOD_TEST_SERVER=<binary> bash tests/with_server.sh make -C tests check-server
#
# The command sees the server's address in BASE.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
SERVER="${VOD_TEST_SERVER:?set VOD_TEST_SERVER to a vod-test-server binary}"
LOG="$(mktemp)"
PORT="$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')"

# -ignore-edit-list: the goldens come from a reference that ignores edit lists.
"$SERVER" -root "$HERE/corpus/files" -listen "127.0.0.1:$PORT" -ignore-edit-list >"$LOG" 2>&1 &
PID=$!
trap 'kill $PID 2>/dev/null || true; rm -f "$LOG"' EXIT

for _ in $(seq 1 50); do
  BASE="$(sed -n 's/^listening on //p' "$LOG")"
  [ -n "$BASE" ] && break
  kill -0 $PID 2>/dev/null || break
  sleep 0.1
done
if [ -z "$BASE" ]; then
  echo "with_server: $SERVER did not start:" >&2
  cat "$LOG" >&2
  exit 2
fi

export BASE
"$@"
