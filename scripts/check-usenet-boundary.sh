#!/usr/bin/env bash
# The Usenet engine boundary check (docs/usenet-engine.md, section 1).
#
# The engine lives in src/usenet/. Only the download-client adapter and the
# storage layer use it, and only through the public submodules listed below:
# never a deeper path, and never one of its crate-visible helpers. Its one
# `unsafe` code is the yEnc SIMD kernels.
#
# Fails when:
#   - a file other than the allowed ones names `usenet::` (crate, moss or super paths);
#   - an allowed file reaches below a public submodule (`usenet::nntp::pool::...`);
#   - `allow(unsafe_code)` appears anywhere but src/usenet/yenc/simd.rs, or
#     `unsafe` appears in src/usenet/ outside that file;
#   - src/lib.rs no longer denies unsafe code.
#
# Usage: scripts/check-usenet-boundary.sh

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

public='nntp|nzb|yenc|layout|reader|archive'
status=0

fail() {
    echo "usenet boundary: $1"
    status=1
}

while IFS=: read -r file line text; do
    [[ -z "$file" ]] && continue
    case "$file" in
        src/usenet/*) continue ;;
        src/download/engine_usenet.rs|src/storage/*) ;;
        *)
            fail "$file:$line: only src/download/engine_usenet.rs and src/storage/ use the engine: $text"
            continue
            ;;
    esac
    if grep -qE "usenet::($public)::[a-z_]+::" <<<"$text" \
        || ! grep -qE "usenet::(\{|($public)\b)" <<<"$text"; then
        fail "$file:$line: use only the public submodules ($public): $text"
    fi
done < <(grep -rn --include='*.rs' -E '\b(crate|moss|super)::usenet\b' src tests benches examples 2>/dev/null || true)

while IFS=: read -r file line text; do
    [[ -z "$file" ]] && continue
    [[ "$file" == src/usenet/yenc/simd.rs ]] && continue
    fail "$file:$line: unsafe code is allowed only in src/usenet/yenc/simd.rs: $text"
done < <(grep -rn --include='*.rs' -E 'allow\((.*[ ,])?unsafe_code' src tests benches examples 2>/dev/null || true)

while IFS=: read -r file line text; do
    [[ -z "$file" ]] && continue
    [[ "$file" == src/usenet/yenc/simd.rs ]] && continue
    fail "$file:$line: unsafe code is allowed only in src/usenet/yenc/simd.rs: $text"
done < <(grep -rn --include='*.rs' -E '(^|[^[:alnum:]_`])unsafe([^[:alnum:]_`]|$)' src/usenet || true)

if ! grep -qE '^#!\[(deny|forbid)\(unsafe_code\)\]' src/lib.rs; then
    fail "src/lib.rs: the crate must deny unsafe code"
fi

if [[ $status -ne 0 ]]; then
    echo "usenet boundary: see docs/usenet-engine.md section 1" >&2
fi
exit $status
