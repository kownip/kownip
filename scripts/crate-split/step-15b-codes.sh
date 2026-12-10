#!/usr/bin/env bash
# M-L2 step 15b: ErrorCode is a struct and each code a constant, named by its
# slug in upper case, in moss_platform::api::codes (step 15c then moves the
# constants to their owners).
#
#   [<path>::]ErrorCode::InvalidName -> <path>::codes::INVALID_NAME
#
# A bare `ErrorCode::X` becomes `api::codes::X` (`codes::X` or
# `super::codes::X` inside crates/platform/src/api). `ErrorCode` then leaves
# the `use` lists of the files that no longer name the type.
#
# Hand edits of the step: crates/platform/src/api/codes.rs (the struct, the
# error_codes! macro and the constants) and the two tests that read
# `ErrorCode::ALL`.
#
# Idempotent: a rerun finds nothing to rewrite. A branch that rebases over
# the step runs it to rewrite its own changes, then step-15c-codes.sh; a code
# the branch adds goes into an error_codes! block by hand. It exits non-zero
# if a variant form is left.
#
# Usage: scripts/crate-split/step-15b-codes.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

codes=crates/platform/src/api/codes.rs
if ! grep -q 'macro_rules! error_codes' "$codes"; then
    echo "step-15b-codes: $codes has no error_codes! macro (it comes with the step-15b commit)" >&2
    exit 1
fi

# Tracked and new .rs files that exist in the work tree.
rs_files() {
    git ls-files -z --cached --others --exclude-standard -- "$@" \
        | while IFS= read -r -d '' f; do
            if [[ $f == *.rs && -f $f ]]; then printf '%s\0' "$f"; fi
        done
}
all=(src tests benches examples crates ":!$codes")

rs_files "${all[@]}" | xargs -0 -r perl -0777 -pi -e '
    # A variant starts with a capital and has a small letter (not `ALL`).
    s{(?<![\$\w:])((?:\w+::)*)ErrorCode::([A-Z][A-Za-z]*[a-z][A-Za-z]*)\b}{
        my ($path, $name) = ($1, $2);
        $name =~ s/(?<!^)([A-Z])/_$1/g;
        if ($path eq "") {
            $path = $ARGV =~ m{^crates/platform/src/api/(?:mod|tests)\.rs$} ? ""
                : $ARGV =~ m{^crates/platform/src/api/} ? "super::"
                : "api::";
        }
        $path . "codes::" . uc $name
    }ge;
    # The import, where the type is named nowhere else.
    my $uses = () = /\bErrorCode\b/g;
    if ($uses == 1) {
        s/^(\s*use [\w:]*\bapi::\{[^{}]*?)\bErrorCode, /$1/m
            or s/^(\s*use [\w:]*\bapi::\{[^{}]*?), ErrorCode\}/$1}/m;
    }
'

status=0
while IFS= read -r hit; do
    echo "step-15b-codes: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${all[@]}" | xargs -0 -r perl -ne '
    print "$ARGV:$.: $&\n" while /\bErrorCode::[A-Z][A-Za-z]*[a-z]\w*/g;
    print "$ARGV:$.: $&\n" while /\buse [^;]*\bErrorCode(?:::| as )[^;]*/g;
    close ARGV if eof;
')

cargo fmt --all
exit $status
