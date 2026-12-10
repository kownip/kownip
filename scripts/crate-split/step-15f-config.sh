#!/usr/bin/env bash
# M-L2 step 15f: the settings list, `Config` and its loader leave moss-platform
# for the new `moss-config` crate (crates/config), which only the top crate
# depends on (and moss-admin's tests).
#
#   crates/platform/src/config/load.rs(/)   -> crates/config/src/load.rs(/)
#   crates/platform/src/config/registry.rs  -> crates/config/src/registry.rs
#   moss_platform::config::{Config, load, settings, ...} -> moss_config::...
#
# What a setting is (Setting, Rule, Resolved, the Settings trait, ...) and the
# defaults lower crates use stay in moss_platform::config.
#
# Hand edits of the step, in its commit: crates/config/Cargo.toml and
# src/lib.rs, the module list in crates/platform/src/config/mod.rs, the
# manifests and Cargo.lock, the README, the import in src/main_tests.rs, and the
# .strm key test, which moves from moss-files to the top crate.
#
# Idempotent: the moves run only while the sources exist. A branch that
# rebases over this step runs it to rewrite the paths in its own changes. It
# exits non-zero if an old path is left.
#
# Usage: scripts/crate-split/step-15f-config.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

src=crates/platform/src/config
dst=crates/config/src
if [[ ! -f crates/config/Cargo.toml ]]; then
    echo "step-15f-config: crates/config/Cargo.toml is missing (it comes with the step-15f commit)" >&2
    exit 1
fi
move() {
    if [[ -e $1 ]]; then
        if [[ -e $2 ]]; then
            echo "step-15f-config: both $1 and $2 exist; move what is in $1 by hand" >&2
            exit 1
        fi
        mkdir -p "$(dirname "$2")"
        git mv "$1" "$2"
    fi
}
move "$src/load.rs" "$dst/load.rs"
move "$src/load" "$dst/load"
move "$src/registry.rs" "$dst/registry.rs"

# Tracked and new .rs files that exist in the work tree.
rs_files() {
    git ls-files -z --cached --others --exclude-standard -- "$@" \
        | while IFS= read -r -d '' f; do
            if [[ $f == *.rs && -f $f ]]; then printf '%s\0' "$f"; fi
        done
}

# The names that moved.
MOVED='Config|Env|SystemEnv|Registry|load|load_with|apply_stored|config_value|lookup_setting|resolve|secret_value|settings'
MOVED+='|DEFAULT_(?:TITLE_METADATA_MAX_AGE|METADATA_CHANGES_SCHEDULE|METADATA_SWEEP_SCHEDULE|JOBS_PRUNE_SCHEDULE|SEGMENTS_SCHEDULE'
MOVED+='|TASK_AGE_AFTER|JOB_KEEP|JOB_MAX_AGE|JOB_LOG_MAX_AGE|TMDB_RATE|TMDB_BURST|TMDB_TASK_SHARE|PLAYBACK_LINK_TTL|SESSION_IDLE|SESSION_DROP)'
export MOVED

# Inside moss-config: paths into moss-platform and between the two files.
rs_files "$dst" | xargs -0 -r perl -0777 -pi -e '
    s/\bcrate::config::($ENV{MOVED})\b/crate::$1/g;
    s/\bcrate::(config|schedule|secrets|timestamp|http)::/moss_platform::$1::/g;
    s/\bsuper::super::load::/crate::load::/g;
    s/\bsuper::super::(apply_stored)\b/crate::$1/g;
    s/\[`super::load::load`\]/[`crate::load`]/g;
    if ($ARGV =~ m{/src/(?:load|registry)\.rs$}) {
        s/^use super::(load|registry)::/use crate::$1::/gm;
        s/^use super::\{/use moss_platform::config::{/gm;
    }
'

# Every user: the top crate, and the tests of the crates that take
# moss-config as a dev-dependency.
users=(src tests benches examples crates/admin)
rs_files "${users[@]}" | xargs -0 -r perl -0777 -pi -e '
    my $m = qr/(?:$ENV{MOVED})/;
    # `use moss_platform::config::{..}`: the moved names get a use of their own.
    s{^([ \t]*)use moss_platform::config::\{([^{}]*)\};\n}{
        my ($in, $list) = ($1, $2);
        my @all = grep { length } map { s/^\s+|\s+$//gr } split /,/, $list;
        my @gone = grep { /^$m(?: as \w+)?$/ } @all;
        my @kept = grep { !/^$m(?: as \w+)?$/ } @all;
        @gone ? (@kept ? "${in}use moss_platform::config::{" . join(", ", @kept) . "};\n" : "")
              . "${in}use moss_config::{" . join(", ", @gone) . "};\n" : $&
    }gme;
    # Full paths, then paths through an import of the module.
    s/\bmoss_platform::config::($m)\b/moss_config::$1/g;
    s/(?<![\w:])config::($m)\b/moss_config::$1/g;
    # The module import goes when nothing uses it any more.
    if (/^[ \t]*use moss_platform::config(?:;|::\{self\b)/m) {
        (my $body = $_) =~ s/^\s*use [^;]*;\n//gm;
        unless ($body =~ /(?<![\w:])config::\w/) {
            s/^[ \t]*use moss_platform::config;\n//gm;
            s/(use moss_platform::config::\{)self(?:, )?/$1/g;
            s/^[ \t]*use moss_platform::config::\{\};\n//gm;
        }
    }
    s/\buse moss_platform::config::\{self\};/use moss_platform::config;/g;
'
cargo fmt --all

status=0
leftover() { # <why> <regex> <paths...>: fail if a file still matches
    local why=$1 re=$2
    shift 2
    if ! rs_files "$@" | RE=$re xargs -0 -r perl -ne '
        if (/$ENV{RE}/) { print "$ARGV:$.: $_"; $found = 1 }
        close ARGV if eof; # each file counts its lines from 1
        END { $? = 1 if $found }
    '; then
        echo "step-15f-config: $why" >&2
        status=1
    fi
}
leftover "moved names still named in moss_platform::config" "\\bmoss_platform::config::(?:$MOVED)\\b" src tests benches examples crates
leftover "a moved name behind an import of moss_platform::config" "(?<![\\w:])config::(?:$MOVED)\\b" src tests benches examples crates/admin
leftover "moss-config names its old place" "\\b(?:super::super::|crate::(?:config|schedule|secrets|timestamp|http)::)" "$dst"
leftover "moss-platform names what left it" "\\b(?:crate|super)::config::(?:$MOVED)\\b" crates/platform
if [[ -e $src/load.rs || -e $src/load || -e $src/registry.rs ]]; then
    echo "step-15f-config: files left in $src" >&2
    status=1
fi
exit $status
