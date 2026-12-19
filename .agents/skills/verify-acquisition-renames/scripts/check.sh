#!/usr/bin/env bash
# verify-acquisition-renames: the rename and delete properties of the
# acquisition settings (cargo + proptest on the real code).
#
# Usage (from anywhere):
#   bash .agents/skills/verify-acquisition-renames/scripts/check.sh           # properties + broken variants (~3 min warm)
#   bash .agents/skills/verify-acquisition-renames/scripts/check.sh --props   # the properties only (~40 s warm)
#
# Exit 0: every property holds on the code, and every broken variant fails
# the property named for it. Exit 1 otherwise; the lines marked FAIL say what.
#
# A broken variant changes one line of the real code, runs the tests and puts
# the file back (also on Ctrl-C). Do not run it while another agent edits the
# same files in this worktree.

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../../.." && pwd)"
cd "$ROOT"
MODE="${1:-all}"
case "$MODE" in all | --props) ;; *)
    echo "usage: check.sh [--props]" >&2
    exit 2
    ;;
esac

failures=0
fail() {
    echo "  FAIL  $*"
    failures=$((failures + 1))
}

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/verify-acquisition-renames.XXXXXX")"
BACKUP=""
restore() {
    if [ -n "$BACKUP" ]; then
        cp "$WORK_DIR/backup" "$BACKUP"
        BACKUP=""
    fi
}
trap 'restore; rm -rf "$WORK_DIR"' EXIT INT TERM

# The tests: <crate> <filter>.
ACQ=(moss-acquisition rename_props::)
REL=(moss-release naming::format_refs_props::)

run_tests() { # <crate> <filter> <log>
    cargo test -q -p "$1" --lib "$2" >"$3" 2>&1
}

props() {
    for t in "ACQ" "REL"; do
        local -n spec="$t"
        local log="$WORK_DIR/$t.log"
        echo "== proptest ${spec[1]}"
        if run_tests "${spec[0]}" "${spec[1]}" "$log"; then
            echo "  PASS  $(grep -E '^test result' "$log" | head -n 1)"
        else
            fail "${spec[1]}: a property is broken"
            grep -E "panicked|minimal failing input|got .* want|^error" "$log" | head -n 12 | sed 's/^/        /'
        fi
    done
}

# A broken variant: replace <old> (it must occur once) with <new> in <file>,
# and expect <test> of <crate> to fail.
must_fail() { # <label> <file> <old> <new> <crate> <test>
    local label="$1" file="$2" old="$3" new="$4" crate="$5" test="$6"
    local log="$WORK_DIR/$label.log"
    local count
    count="$(grep -cF -- "$old" "$file" || true)"
    if [ "$count" != 1 ]; then
        fail "broken variant $label: the line to change occurs $count times in $file. Update the variant to the code"
        return
    fi
    cp "$file" "$WORK_DIR/backup"
    BACKUP="$file"
    OLD="$old" NEW="$new" python3 -c '
import os, sys
p = sys.argv[1]
s = open(p).read()
open(p, "w").write(s.replace(os.environ["OLD"], os.environ["NEW"], 1))
' "$file"
    if run_tests "$crate" "$test" "$log"; then
        fail "broken variant $label is not caught: $test passes. The properties no longer guard this code"
    elif grep -qE "^error\[E[0-9]+\]|could not compile" "$log"; then
        fail "broken variant $label does not compile; update it to the code"
        grep -E "^error" "$log" | head -n 5 | sed 's/^/        /'
    else
        echo "  ok    $label: $test fails"
    fi
    restore
}

breaks() {
    echo "== broken variants"
    local q=crates/acquisition/src/quality.rs g=crates/acquisition/src/grab.rs
    local f=crates/release/src/naming/format_refs.rs
    local store=rename_props::prop_renames_and_deletes_keep_every_reference
    must_fail format-rename-keeps-patterns "$q" \
        '.filter(|c| old.trim() != new && c.names_format(old.trim()));' \
        '.filter(|_| false);' moss-acquisition "$store"
    must_fail format-delete-ignores-naming "$q" \
        'if !fields.is_empty() {' 'if fields.is_empty() && false {' moss-acquisition "$store"
    must_fail first-profile-not-default "$q" \
        'WHERE acquisition_defaults.profile_id IS NULL' 'WHERE 1 = 0' moss-acquisition "$store"
    must_fail profile-delete-ignores-use "$q" \
        'None if !usage.is_unused() =>' 'None if false =>' moss-acquisition "$store"
    must_fail import-ignores-a-refusal "$q" \
        '.map_err(at(&profile.name))?;' '.ok();' moss-acquisition "$store"
    must_fail import-skips-score-check "$q" \
        'self.check_scores_tx(tx, profile).await?;' '' moss-acquisition "$store"
    must_fail rename-matches-case "$f" \
        'if !names.iter().any(|n| n.eq_ignore_ascii_case(old))' 'if !names.iter().any(|n| *n == old)' \
        moss-release naming::format_refs_props::prop_a_format_rename_keeps_what_the_patterns_pick
    must_fail rename-drops-exclude "$f" \
        'let prefix = if exclude { "-" } else { "" };' 'let prefix = if exclude { "" } else { "" };' \
        moss-release naming::format_refs_props::prop_a_format_rename_keeps_what_the_patterns_pick
    must_fail grab-uses-client-category "$g" \
        'if let Some(category) = self.category.as_deref()' 'if let Some(category) = None::<&str>' \
        moss-acquisition rename_props::prop_a_grab_keeps_its_category
    must_fail client-order-by-name "$g" \
        '.then_with(|| a.created_at.0.cmp(&b.created_at.0))' '.then_with(|| a.settings.name.cmp(&b.settings.name))' \
        moss-acquisition rename_props::prop_client_order_ignores_names
}

props
[ "$MODE" = all ] && breaks

if [ "$failures" -gt 0 ]; then
    echo "verify-acquisition-renames: $failures FAIL"
    exit 1
fi
echo "verify-acquisition-renames: all checks pass"
