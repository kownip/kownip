#!/usr/bin/env bash
# The Usenet engine boundary check (docs/usenet-engine.md, section 1).
#
# The engine is the `moss-usenet` crate in crates/usenet/. Only the
# download-client adapter uses it, and only through the public submodules
# listed below: never a deeper path. Its one `unsafe` code is the yEnc SIMD
# kernels. A crate that does not depend on moss-usenet (moss-vodengine with
# the storage layer, for one) cannot name it: the compiler enforces that, and
# the scan below still covers every crate.
#
# Fails when:
#   - a file other than the allowed ones names `moss_usenet` (or an old
#     `crate::usenet` / `moss::usenet` / `super::usenet` path);
#   - an allowed file reaches below a public submodule (`moss_usenet::nntp::pool::...`);
#   - `allow(unsafe_code)` appears anywhere but crates/usenet/src/yenc/simd.rs, or
#     `unsafe` appears in crates/usenet/src/ outside that file;
#   - a crate root (src/lib.rs, crates/*/src/lib.rs) no longer denies unsafe code.
#
# Usage: scripts/check-usenet-boundary.sh

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

engine=crates/usenet
simd=$engine/src/yenc/simd.rs
public='nntp|nzb|yenc|layout|reader|archive'
status=0

fail() {
    echo "usenet boundary: $1"
    status=1
}

while IFS=: read -r file line text; do
    [[ -z "$file" ]] && continue
    case "$file" in
        "$engine"/*) continue ;;
        crates/download/src/engine_usenet.rs) ;;
        *)
            fail "$file:$line: only crates/download/src/engine_usenet.rs uses the engine: $text"
            continue
            ;;
    esac
    if grep -qE "(moss_usenet|usenet)::($public)::[a-z_]+::" <<<"$text" \
        || ! grep -qE "(moss_usenet|usenet)::(\{|($public)\b)" <<<"$text"; then
        fail "$file:$line: use only the public submodules ($public): $text"
    fi
done < <(grep -rn --include='*.rs' -E '\bmoss_usenet\b|\b(crate|moss|super)::usenet\b' src tests benches examples crates 2>/dev/null || true)

while IFS=: read -r file line text; do
    [[ -z "$file" ]] && continue
    [[ "$file" == "$simd" ]] && continue
    fail "$file:$line: unsafe code is allowed only in $simd: $text"
done < <(grep -rn --include='*.rs' -E 'allow\((.*[ ,])?unsafe_code' src tests benches examples crates 2>/dev/null || true)

while IFS=: read -r file line text; do
    [[ -z "$file" ]] && continue
    [[ "$file" == "$simd" ]] && continue
    fail "$file:$line: unsafe code is allowed only in $simd: $text"
done < <(grep -rn --include='*.rs' -E '(^|[^[:alnum:]_`])unsafe([^[:alnum:]_`]|$)' "$engine/src" || true)

for lib in src/lib.rs crates/*/src/lib.rs; do
    [[ -f "$lib" ]] || continue
    if ! grep -qE '^#!\[(deny|forbid)\(unsafe_code\)\]' "$lib"; then
        fail "$lib: the crate must deny unsafe code"
    fi
done

if [[ $status -ne 0 ]]; then
    echo "usenet boundary: see docs/usenet-engine.md section 1" >&2
fi
exit $status
