#!/usr/bin/env bash
# M-L2 step 16: the task queue, the schedules registry and the timer loop
# leave moss-platform for the new `moss-jobs` crate (crates/jobs), and the
# HTTPS module (tls, which runs a timer) moves to the top crate.
#
#   crates/platform/src/tasks/           -> crates/jobs/src/tasks/
#   crates/platform/src/schedules.rs(/)  -> crates/jobs/src/schedules.rs(/)
#   crates/platform/src/timer.rs(/)      -> crates/jobs/src/timer.rs(/)
#   crates/platform/src/tls.rs(/)        -> src/tls.rs(/)
#
# schedule.rs (the recurrence parser that config uses) and background.rs
# stay in moss-platform; admin's jobs API stays in moss-admin.
#
# Inside moss-jobs, `crate::<m>` for a module that stayed in platform becomes
# `moss_platform::<m>`; `crate::{tasks,schedules,timer}` keep their names.
# Everywhere else `moss_platform::{tasks,schedules,timer}` become
# `moss_jobs::..`. In the moved tls files `crate::timer` becomes
# `moss_jobs::timer` and the other `crate::<m>` become `moss_platform::<m>`;
# in the top crate's src/ `moss_platform::tls` becomes `crate::tls`.
# Not inside string literals.
#
# The manifest lines: the workspace dependency, moss-jobs for the crates
# that name it (with `testing` as a dev-dependency where the crate turns on
# moss-platform's `testing`), and tls's dependencies (rustls, x509-parser,
# rcgen for its test certificates) leave moss-platform for moss.
# crates/jobs/Cargo.toml comes with the step's commit.
#
# Hand edits of the step (see its commit message): the tls setting keys move
# to moss_platform::config::tls, and tls's paths to them.
#
# Idempotent: the moves run only while the sources exist. A branch that
# rebases over this step runs it to rewrite the paths in its own changes. It
# exits non-zero if a form it must rewrite is left (also a string path).
#
# Usage: scripts/crate-split/step-16-jobs.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

plat=crates/platform/src
dst=crates/jobs/src
if [[ ! -f crates/jobs/Cargo.toml ]]; then
    echo "step-16-jobs: crates/jobs/Cargo.toml is missing (it comes with the step-16 commit)" >&2
    exit 1
fi
move() {
    if [[ -e $1 ]]; then
        mkdir -p "$(dirname "$2")"
        git mv "$1" "$2"
    fi
}
move "$plat/tasks" "$dst/tasks"
move "$plat/schedules.rs" "$dst/schedules.rs"
move "$plat/schedules" "$dst/schedules"
move "$plat/timer.rs" "$dst/timer.rs"
move "$plat/timer" "$dst/timer"
move "$plat/tls.rs" src/tls.rs
move "$plat/tls" src/tls

perl -0pi -e 's/^pub mod (?:tasks|schedules|timer|tls);\n//mg' "$plat/lib.rs"
if [[ ! -f $dst/lib.rs ]]; then
    cat >"$dst/lib.rs" <<'EOF'
//! moss-jobs: background work. The task queue and its scheduler
//! ([`tasks`]), the registry of what runs on a schedule and its runs, shown
//! on the Schedules page ([`schedules`]), and the one loop every timer runs
//! ([`timer`]). The recurrence rules themselves are
//! `moss_platform::schedule`; admin's jobs API is in moss-admin.
#![deny(unsafe_code)]

pub mod schedules;
pub mod tasks;
pub mod timer;
EOF
fi
if ! grep -q '^pub mod tls;' src/lib.rs; then
    perl -0pi -e 's/^(pub mod server;\n)/$1pub mod tls;\n/m' src/lib.rs
    grep -q '^pub mod tls;' src/lib.rs || { echo "step-16-jobs: could not declare tls in src/lib.rs" >&2; exit 1; }
fi

# Tracked and new .rs files that exist in the work tree.
rs_files() {
    git ls-files -z --cached --others --exclude-standard -- "$@" \
        | while IFS= read -r -d '' f; do
            if [[ $f == *.rs && -f $f ]]; then printf '%s\0' "$f"; fi
        done
}
INSTR='sub in_str { my $n = () = $_[0] =~ /(?<!\\)"/g; $n % 2 }'
export INSTR

# Inside moss-jobs.
rs_files crates/jobs | xargs -0 -r perl -pi -e '
    BEGIN { eval $ENV{INSTR} }
    s/(?<![\$\w"])crate::(?!(?:tasks|schedules|timer)\b)([a-z_]+)\b/in_str($`) ? $& : "moss_platform::$1"/ge;
'
# The moved tls files.
tls_files=(src/tls.rs src/tls)
rs_files "${tls_files[@]}" | xargs -0 -r perl -pi -e '
    BEGIN { eval $ENV{INSTR} }
    s/(?<![\$\w"])crate::timer\b/in_str($`) ? $& : "moss_jobs::timer"/ge;
    s/(?<![\$\w"])crate::(?!tls\b)([a-z_]+)\b/in_str($`) ? $& : "moss_platform::$1"/ge;
'
# Everywhere else.
outside=(src tests benches examples crates ':!crates/jobs')
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    BEGIN { eval $ENV{INSTR} }
    s/(?<![\$\w"])moss_platform::(tasks|schedules|timer)\b/in_str($`) ? $& : "moss_jobs::$1"/ge;
'
rs_files src | xargs -0 -r perl -pi -e '
    BEGIN { eval $ENV{INSTR} }
    s/(?<![\$\w"])moss_platform::tls\b/in_str($`) ? $& : "crate::tls"/ge;
'
# The tls setting keys are moss_platform::config::tls's (a hand edit moves
# them): config's paths to them, and the top crate's outside src/tls.
keys='ON|PORT|CERT|KEY|DEFAULT_PORT'
rs_files crates/platform | xargs -0 -r perl -pi -e '
    s/(?<![\$\w"])crate::tls::('"$keys"')\b/crate::config::tls::$1/g;
    s/\[`crate::tls::Tls`\]/moss'"'"'s `tls::Tls`/g;
'
rs_files src ':!src/tls.rs' ':!src/tls' | xargs -0 -r perl -pi -e '
    s/(?<![\$\w":])(?:crate::)?tls::('"$keys"')\b/moss_platform::config::tls::$1/g;
'

# The manifests.
manifest_line() { # <file> <after-regex> <line>: insert <line> after the first match, once
    local file=$1 after=$2 line=$3
    if ! grep -qxF -- "$line" "$file"; then
        AFTER=$after LINE=$line perl -0pi -e 'my $after = $ENV{AFTER}; s/^((?:$after).*\n)/$1$ENV{LINE}\n/m' "$file"
        grep -qxF -- "$line" "$file" || { echo "step-16-jobs: could not add '$line' to $file" >&2; exit 1; }
    fi
}
manifest_line Cargo.toml 'moss-platform = \{ path' 'moss-jobs = { path = "crates/jobs" }'
# Every package whose source names moss_jobs depends on it; where its
# dev-dependencies turn on moss-platform's `testing`, they turn on
# moss-jobs's too (the fake clock and the scheduler's test hooks).
for manifest in Cargo.toml crates/*/Cargo.toml; do
    dir=$(dirname "$manifest")
    [[ $dir == crates/jobs ]] && continue
    if [[ $dir == . ]]; then srcs=(src tests benches examples); else srcs=("$dir"); fi
    rs_files "${srcs[@]}" | xargs -0 -r grep -lq 'moss_jobs' 2>/dev/null || continue
    manifest_line "$manifest" 'moss-platform\.workspace = true' 'moss-jobs.workspace = true'
    if grep -q '^moss-platform = { workspace = true, features = \["testing"\] }' "$manifest"; then
        manifest_line "$manifest" 'moss-platform = \{ workspace = true, features = \["testing"\] \}' \
            'moss-jobs = { workspace = true, features = ["testing"] }'
    fi
    # A `testing` feature that turned on moss-platform's (for the fake clock,
    # among others) turns on moss-jobs's too.
    perl -pi -e 's/^(testing = \[.*)"moss-platform\/testing"/$1"moss-jobs\/testing", "moss-platform\/testing"/ if /^testing = \[/ && !/moss-jobs\/testing/' "$manifest"
done
# tls's dependencies.
perl -0pi -e '
    s/^rustls\.workspace = true\n//m;
    s/^x509-parser\.workspace = true\n//m;
    s/^rcgen = \{ workspace = true, optional = true \}\n//m;
    s/^rcgen\.workspace = true\n//m;
    s/^# For the `testing` feature only \(tls::testing makes test certificates\)\.\n//m;
    s/^testing = \["dep:rcgen"\]/testing = []/m;
    s/^# Test helpers \(golden files, log capture, scheduler hooks\)/# Test helpers (golden files, log capture)/m;
' crates/platform/Cargo.toml
manifest_line Cargo.toml 'tokio-rustls\.workspace = true' 'x509-parser.workspace = true'
manifest_line Cargo.toml 'moss-platform = \{ workspace = true, features = \["testing"\] \}' 'rcgen.workspace = true'

status=0
while IFS= read -r hit; do
    echo "step-16-jobs: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files src tests benches examples crates | xargs -0 -r perl -ne '
    print "$ARGV:$.: $&\n" while /(?<![\$\w"])moss_platform::(?:tasks|schedules|timer|tls)\b/g;
    print "$ARGV:$.: $&\n" while $ARGV =~ m{^crates/platform/} && /(?<![\$\w])crate::(?:tasks|schedules|timer|tls)\b/g;
    print "$ARGV:$.: $&\n" while $ARGV =~ m{^crates/jobs/} && /(?<![\$\w"])crate::(?!(?:tasks|schedules|timer)\b)[a-z_]+\b/g;
    print "$ARGV:$.: $&\n" while $ARGV =~ m{^src/tls[/.]} && /(?<![\$\w"])crate::(?!tls\b)[a-z_]+\b/g;
    print "$ARGV:$.: $&\n" while /"(?:moss_platform|crate)::(?:tasks|schedules|timer|tls)\b/g;
    close ARGV if eof;
' || true)
if [[ -e $plat/tasks || -e $plat/schedules.rs || -e $plat/timer.rs || -e $plat/tls.rs ]]; then
    echo "step-16-jobs: sources left in $plat" >&2
    status=1
fi

cargo fmt --all
exit $status
