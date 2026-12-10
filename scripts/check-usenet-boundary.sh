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
#   - a crate root (src/lib.rs, crates/*/src/lib.rs) no longer denies unsafe code;
#   - a file outside the InfiniDysk list below names an `infinidysk_*` crate;
#   - a Cargo.toml lets InfiniDysk past the list, or a normal dependency turns
#     on a `testing` feature (scripts/check-usenet-manifests.py).
#
# InfiniDysk fence. The InfiniDysk crates are the stopgap engine that
# moss-usenet replaces (docs/usenet-engine.md: the build order ends with no
# infinidysk in `cargo tree`). Until then they stay in the files that use them
# today, so the swap does not grow. `infinidysk_testkit` is also allowed in
# test files (`tests.rs`, `*_tests.rs`, `tests/`, `testing.rs`). The
# manifests follow the same list: only a crate that owns a listed file (or,
# for infinidysk-testkit, a test file that names it) may depend on InfiniDysk,
# testkit only as a dev-dependency or behind `testing`, and never under
# another name. Delete this section, the list and
# scripts/check-usenet-manifests.py together with InfiniDysk.
#
# Needs a python 3.11 or later on PATH (python3, or python3.11 .. python3.14):
# the manifest check parses with tomllib. make check fails without one.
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

# The InfiniDysk fence (see the header). Text matches count too: log-target
# strings (`"infinidysk_nntp::pool"`) name the crates as well.
infinidysk_files=(
    crates/download/src/engine_prefetch_tests.rs
    crates/download/src/engine_usenet.rs
    crates/download/src/engine_usenet_tests.rs
    crates/download/src/fast_start/prefetch.rs
    crates/download/src/usenet_testkit.rs
    crates/platform/src/logs/tests.rs
    crates/acquisition/src/fast_start_tests.rs
    crates/acquisition/src/usenet_check.rs
    crates/acquisition/src/usenet_health.rs
    crates/acquisition/src/usenet_health_tests.rs
    crates/acquisition/src/usenet_repair.rs
    crates/acquisition/src/usenet_repair_tests.rs
    crates/acquisition/src/testing/usenet_health.rs
)
infinidysk_word='(^|[^[:alnum:]_])infinidysk_[a-z_]+'
build_rs=()
[[ -f build.rs ]] && build_rs=(build.rs)
testkit_files=()
while IFS=: read -r file line text; do
    [[ -z "$file" ]] && continue
    allowed=0
    for f in "${infinidysk_files[@]}"; do
        [[ "$file" == "$f" ]] && allowed=1 && break
    done
    if [[ $allowed -eq 0 ]] && [[ "$file" =~ (^|/)(tests\.rs|[a-z0-9_]+_tests\.rs|testing\.rs)$|(^|/)tests/ ]] \
        && ! grep -qE "$infinidysk_word" <<<"${text//infinidysk_testkit/}"; then
        allowed=1 # only infinidysk_testkit, in a test file
        testkit_files+=("$file")
    fi
    [[ $allowed -eq 1 ]] && continue
    fail "$file:$line: InfiniDysk (the stopgap engine) is used only in the files listed in this script: $text"
done < <(grep -rn --include='*.rs' -E "$infinidysk_word" src tests benches examples crates ${build_rs[@]+"${build_rs[@]}"} 2>/dev/null || true)

# The manifests (see the header). The parser needs tomllib (Python 3.11 or
# later); macOS's own python3 is 3.9, so take the first python3 that has it.
toml_python=
for py in python3 python3.14 python3.13 python3.12 python3.11; do
    if command -v "$py" >/dev/null && "$py" -c 'import tomllib' 2>/dev/null; then
        toml_python=$py
        break
    fi
done
if [[ -z "$toml_python" ]]; then
    fail "no python3 with tomllib (Python 3.11 or later) to parse the manifests"
elif ! {
    printf 'listed %s\n' "${infinidysk_files[@]}"
    if ((${#testkit_files[@]})); then printf 'testkit %s\n' "${testkit_files[@]}"; fi
} | "$toml_python" scripts/check-usenet-manifests.py; then
    status=1
fi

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
