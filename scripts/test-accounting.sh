#!/usr/bin/env bash
# Test accounting for the moss Rust port.
#
# Every Go test function must have either
#   * a Rust test of the same name in snake_case, or
#   * an entry in docs/rust-port-notes.md (a deferred test or a reason it cannot
#     be ported).
#
# The script lists, per Go package, the Go test names that have neither, and
# exits non-zero when a package marked ported in docs/rust-port-handoff.md
# section 5 still has any. Packages from steps 4-8 are reported but do not fail
# the check: their tests are expected to be missing until their step lands.
#
# Usage: scripts/test-accounting.sh [-v]
#   -v   also list the accounted-for names and why they are accounted for.

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

notes="docs/rust-port-notes.md"
verbose=0
[[ "${1:-}" == "-v" ]] && verbose=1

if [[ ! -f "$notes" ]]; then
    echo "test-accounting: $notes is missing" >&2
    exit 2
fi

# The packages this check covers, and whether the handoff marks them done.
# Keep in step with docs/rust-port-handoff.md section 5.
packages=(
    "internal/catalog:ported"
    "internal/catalog/browse:ported"
    "internal/catalog/collections:ported"
    "internal/catalog/libraries:ported"
    "internal/accounts/access:ported"
    "internal/accounts/auth:ported"
    "internal/accounts/preferences:ported"
    "internal/accounts/users:ported"
    "internal/server:ported"
    "api:ported"
    "internal/platform/tasks:ported"
    # Step 8 packages: settings, metricshistory, dashboard, fs, streams,
    # hardware, useradmin and accessadmin are ported; the app composition and
    # the binary are still to come.
    "internal/admin/jobsapi:ported"
    "internal/admin/settings:ported"
    "internal/admin/metricshistory:ported"
    "internal/admin/dashboard:ported"
    "internal/admin/fs:ported"
    "internal/admin/streams:ported"
    "internal/admin/hardware:ported"
    "internal/admin/useradmin:ported"
    "internal/admin/accessadmin:ported"
    # Step 5 packages: every Go test is ported under its name.
    "internal/catalog/scan:ported"
    "internal/catalog/metadata:ported"
    "internal/catalog/metadata/tmdb:ported"
    "internal/catalog/metadata/tmdb/tmdbstub:ported"
    # Step 6 packages: every Go test is ported under its name. The admin
    # search has no Go tests of its own (the server's TestAdminSearch pins its
    # route); its behaviour is covered by the Rust tests listed in the notes.
    "internal/catalog/search:ported"
    "internal/admin/adminsearch:ported"
    # Step 7 packages: every Go test is ported under its name. The three
    # sessions/streams tests that need admin::streams stay for step 8.
    "internal/playback:ported"
    "internal/playback/selection:ported"
    "internal/playback/start:ported"
    "internal/playback/progress:ported"
    "internal/playback/sessions:ported"
    "internal/playback/signedlink:ported"
    "internal/playback/admission:ported"
    "internal/playback/activity:ported"
    "internal/playback/mediabytes:ported"
    # Step 8's composition and binary.
    "internal/app:ported"
    "cmd/moss:ported"
)

# Rust test names: `fn name` right after #[test], #[tokio::test] or #[ignore].
rust_tests=$(mktemp)
trap 'rm -f "$rust_tests"' EXIT
find crates -name '*.rs' -print0 | xargs -0 awk '
    /^[[:space:]]*#\[(tokio::test|test|ignore)/ { armed = 1; next }
    armed && match($0, /^[[:space:]]*(async )?fn [a-z0-9_]+/) {
        name = $0
        sub(/^[[:space:]]*(async )?fn /, "", name)
        sub(/[^a-z0-9_].*$/, "", name)
        print name
    }
    { armed = 0 }
' | sort -u >"$rust_tests"

# snake_case of a Go test name: TestLoginRateLimit -> login_rate_limit, and
# TestYAMLToJSONHandles -> yaml_to_json_handles.
snake() {
    # ETag is an acronym, not "e tag"; a digit run starts its own word, so
    # Answer304While is answer_304_while.
    # A few names carry an acronym the general rules would split; spell them out.
    case "$1" in
        TestSelectEAC3ClientsAndFullTranscode) echo select_eac3_clients_and_full_transcode; return ;;
        TestStartExcludedEAC3ConvertsAudioOnly) echo start_excluded_eac3_converts_audio_only; return ;;
        TestStartExcludedEAC3RefusedIsCannotPlay) echo start_excluded_eac3_refused_is_cannot_play; return ;;
        TestIssueHandlesOddFileIDs) echo issue_handles_odd_file_ids; return ;;
        TestNewFailsOnMissingFFmpeg) echo new_fails_on_missing_ffmpeg; return ;;
    esac
    sed -E 's/^Test//; s/ETag/Etag/g;
            s/([A-Za-z])([0-9])/\1_\2/g; s/([0-9])([A-Za-z])/\1_\2/g;
            s/([a-z0-9])([A-Z])/\1_\2/g; s/([A-Z]+)([A-Z][a-z])/\1_\2/g' <<<"$1" \
        | tr '[:upper:]' '[:lower:]'
}

missing_total=0
failing=0

for entry in "${packages[@]}"; do
    dir=${entry%%:*}
    state=${entry##*:}
    [[ -d "$dir" ]] || continue

    tests=$(grep -rhoE '^func Test[A-Za-z0-9_]+' "$dir"/*_test.go 2>/dev/null \
        | sed 's/^func //' | sort -u) || true

    go_count=0
    [[ -n "$tests" ]] && go_count=$(wc -l <<<"$tests" | tr -d ' ')
    rust_count=0
    deferred=0
    missing=()

    while IFS= read -r name; do
        [[ -z "$name" ]] && continue
        if grep -qxF "$(snake "$name")" "$rust_tests"; then
            rust_count=$((rust_count + 1))
            ((verbose)) && echo "  accounted (rust):     $dir $name"
        elif grep -qF "\`$name\`" "$notes"; then
            deferred=$((deferred + 1))
            ((verbose)) && echo "  accounted (notes):    $dir $name"
        else
            missing+=("$name")
            ((verbose)) && echo "  MISSING:              $dir $name"
        fi
    done <<<"$tests"

    if ((${#missing[@]})); then
        echo "$dir: ${#missing[@]} Go test(s) unaccounted (${go_count} Go, ${rust_count} ported, ${deferred} in notes)"
        for name in "${missing[@]}"; do
            echo "  $name"
        done
        missing_total=$((missing_total + ${#missing[@]}))
        [[ "$state" == "ported" ]] && failing=$((failing + ${#missing[@]}))
    else
        echo "$dir: ${go_count} Go, ${rust_count} ported, ${deferred} deferred/not ported"
    fi
done

if ((missing_total)); then
    echo
    echo "test-accounting: ${missing_total} Go test(s) unaccounted for."
    if ((failing)); then
        echo "test-accounting: ${failing} of them belong to a package the handoff marks ported." >&2
        exit 1
    fi
fi

echo "test-accounting: clean"
