#!/usr/bin/env bash
# Checks and tests infinidysk/, unless it already passed in this state.
#
# A pass leaves a file named after a hash of every input (the files, the compiler) in ~/.cache/kownip. The next run, in
# any worktree, skips the work when the hash is the same. A changed, added or deleted file always runs it again.
#
# Usage: scripts/infinidysk-check.sh <target-dir>    FORCE=1 runs it anyway.

set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
target=${1:?usage: infinidysk-check.sh <target-dir>}
passed=${XDG_CACHE_HOME:-$HOME/.cache}/kownip/infinidysk-check

state() {
    {
        # An untracked file counts; a deleted one is listed by git but is not on disk.
        git ls-files -z --cached --others --exclude-standard infinidysk rust-toolchain.toml scripts/infinidysk-check.sh |
            while IFS= read -r -d '' file; do
                if [ -f "$file" ]; then shasum -a 256 "$file"; fi
            done
        (cd infinidysk && rustc -vV)
        echo "${RUSTFLAGS:-}"
    } | shasum -a 256 | cut -d' ' -f1
}

now=$(state)
if [ -z "${FORCE:-}" ] && [ -e "$passed/$now" ]; then
    echo "infinidysk: not changed since it last passed, skipped (FORCE=1 runs it)"
    exit 0
fi

cd infinidysk
cargo fmt --all -- --check
cargo clippy --locked --target-dir "$target" --workspace --all-targets -- -D warnings
cargo test --locked --target-dir "$target" --workspace
cd ..
# A file that changed during the run was perhaps not tested.
if [ "$(state)" = "$now" ]; then
    mkdir -p "$passed"
    touch "$passed/$now"
fi
