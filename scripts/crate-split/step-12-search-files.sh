#!/usr/bin/env bash
# M-L2 step 12: the search module becomes the `moss-search` crate and the
# export module the `moss-files` crate. One script, because both crates'
# manifests come with the step: `cargo fmt` (last) needs both crates moved.
#
# Part 1: move the search module into the `moss-search`
# crate (crates/search) and rewrite the paths that name it.
#
#   src/search/mod.rs -> crates/search/src/lib.rs
#   src/search/*      -> crates/search/src/*
#
# Inside the crate `crate::search::` becomes `crate::`, `moss::search`
# becomes `crate`, and paths from CARGO_MANIFEST_DIR to the repo root gain
# `../../` (golden::check gets `concat!(env!("CARGO_MANIFEST_DIR"), "/../..")`;
# the fixtures stay in the root tests/fixtures). Everywhere else
# `crate::search` / `moss::search` become `moss_search`, except inside string
# literals (log targets and log lines name modules as text). A
# `use moss_search::{self, ..}` or `use moss_search;` goes, and the bare
# `search::` paths of that file, and of its child module files that take its
# names through `use super::*`, name the crate. No other bare `search::` path
# is rewritten: admin has a `titles::search` module of its own.
#
# Idempotent: the moves run only while the sources exist. A branch that rebases
# over this step runs it to rewrite the paths in its own changes. It exits
# non-zero if a form it must rewrite is left (also a "crate::.." string path),
# and warns about forms it does not rewrite (grouped `use crate::{..}` imports,
# `super::` paths to the root).
#
# Part 2: move the export module into the `moss-files`
# crate (crates/files), in a new layout, and rewrite the paths that name it.
#
#   src/export/mod.rs              -> crates/files/src/lib.rs
#   keys, tree, bytes              -> core/{keys,tree,bytes}       (moss_files::core::..)
#   fstree                         -> core/tree/fs                 (moss_files::core::tree::fs)
#   dav, mount (the /x/ links), nfs -> serve/{dav,mount,nfs}       (moss_files::serve::..)
#   localmount/fuseops             -> serve/fuse                   (moss_files::serve::fuse)
#   strm                           -> jobs/strm                    (moss_files::jobs::strm)
#   localmount                     -> jobs/mount                   (moss_files::jobs::mount)
#   http, download, tests          -> http, download, tests        (unchanged)
#
# core/mod.rs, serve/mod.rs and jobs/mod.rs are written here, the module list
# and header of lib.rs are rewritten, `fs` becomes a module of core/tree.rs,
# and `fuse` moves from localmount's module list to serve's.
#
# First, while the files are still in src/export, a `super::<m>` path that
# leaves a top-level export module (`super::keys` in src/export/dav/mod.rs)
# becomes `crate::export::<m>`, and so does `super::fuseops` in localmount and
# `super::linux` / `super::<item>` in fuseops (it leaves localmount). Then
# every `crate::export::<m>` / `moss::export::<m>` path is mapped to its new
# place: `crate::<new>` inside the crate, `moss_files::<new>` everywhere else
# (not inside string literals: log targets and log lines name modules as
# text). Grouped imports (`use crate::export::{keys, strm};`) map each name.
# The test names in the mount tests' CHILD_TEST strings and in their doc
# commands follow the move.
#
# Idempotent: the moves run only while the sources exist. A branch that rebases
# over this step runs it to rewrite the paths in its own changes. It exits
# non-zero if a form it must rewrite is left (also a "crate::export" string
# path), and warns about forms it does not rewrite (grouped `use crate::{..}`
# imports, `super::` paths to the root).
#
# Usage: scripts/crate-split/step-12-search-files.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

dst=crates/search/src
if [[ -f src/search/mod.rs ]]; then
    mkdir -p "$dst"
    git mv src/search/mod.rs "$dst/lib.rs"
fi
if [[ -d src/search ]]; then
    for f in src/search/*; do
        if [[ -e "$f" ]]; then git mv "$f" "$dst/"; fi
    done
    rmdir src/search 2>/dev/null || true
fi
if [[ ! -f crates/search/Cargo.toml ]]; then
    echo "step-12-search-files: crates/search/Cargo.toml is missing (it comes with the step-12 commit)" >&2
    exit 1
fi

perl -0pi -e 's/^pub mod search;\n//mg' src/lib.rs
# Every crate root denies unsafe code (scripts/check-usenet-boundary.sh).
if ! grep -q '^#!\[deny(unsafe_code)\]' "$dst/lib.rs"; then
    perl -0pi -e 's/\A((?:\/\/![^\n]*\n)*)/$1#![deny(unsafe_code)]\n/' "$dst/lib.rs"
fi

# Tracked and new .rs files that exist in the work tree.
rs_files() {
    git ls-files -z --cached --others --exclude-standard -- "$@" \
        | while IFS= read -r -d '' f; do
            if [[ $f == *.rs && -f $f ]]; then printf '%s\0' "$f"; fi
        done
}

# Inside the crate.
rs_files crates/search | xargs -0 -r perl -pi -e '
    s/(?<![\$\w])crate::search::/crate::/g;
    s/(?<![\$\w"])moss::search\b/crate/g;
'
# Paths from the manifest dir (the repo root before, crates/search after)
# gain `../../`; a path that already starts with it (or is `/../..`, from
# the golden::check rewrite below) was rewritten.
# golden::check(env!("CARGO_MANIFEST_DIR"), ..) reads <dir>/tests/fixtures.
rs_files crates/search | xargs -0 -r perl -0pi -e '
    s{(env!\("CARGO_MANIFEST_DIR"\),\s*")/(?!\.\./\.\.(?:/|"))}{$1/../../}g;
    s/golden::check\(\s*env!\("CARGO_MANIFEST_DIR"\)\s*,/golden::check(concat!(env!("CARGO_MANIFEST_DIR"), "\/..\/.."),/g;
'

# Everywhere else.
outside=(src tests benches examples crates ':!crates/search')
# Not inside a string literal (an odd number of quotes before the match on
# its line): log targets and log lines name modules as text.
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    sub in_str { my $n = () = $_[0] =~ /(?<!\\)"/g; $n % 2 }
    s/(?<![\$\w"])(?:crate|moss)::search\b/in_str($`) ? $& : "moss_search"/ge;
    s{`src/search}{`crates/search/src}g;
'
# `use moss_search::{self, ..}` / `use moss_search;`: name the crate, in
# that file and in the child module files that take its names through
# `use super::*` (src/a/b.rs under src/a/mod.rs or src/a.rs; a `#[path]`
# tests file src/a/b_tests.rs under src/a/b.rs).
named=()
while IFS= read -r -d '' f; do named+=("$f"); done < <(rs_files "${outside[@]}" \
    | xargs -0 -r perl -0ne 'print "$ARGV\0" if /use moss_search::\{\s*self\b|^use moss_search;/m' || true)
if ((${#named[@]})); then
    NAMED=$(printf '%s\n' "${named[@]}")
    export NAMED
    children=()
    while IFS= read -r -d '' f; do children+=("$f"); done < <(rs_files "${outside[@]}" \
        | xargs -0 -r perl -0ne '
            BEGIN { %named = map { $_ => 1 } split /\n/, $ENV{NAMED} }
            next unless /^\s*use super::\*;/m;
            (my $dir = $ARGV) =~ s{/[^/]+$}{};
            $dir =~ s{/[^/]+$}{} if $ARGV =~ m{/mod\.rs$};
            my @parents = ("$dir/mod.rs", "$dir.rs");
            (my $stem = $ARGV) =~ s{_tests\.rs$}{.rs};
            push @parents, $stem if $stem ne $ARGV;
            print "$ARGV\0" if grep { $named{$_} } @parents;
        ' || true)
    perl -0pi -e '
        s/use moss_search::\{\s*self,\s*([^}]*)\}/use moss_search::{$1}/g;
        s/^use moss_search;\n//mg;
        s/use moss_search::\{([\w]+)\};/use moss_search::$1;/g;
    ' "${named[@]}"
    # Not after one `.` (`x.playback::<T>()`); after `..` it is a path.
    perl -pi -e 's/(?:(?<![\$\w:".])|(?<=\.\.))search::/moss_search::/g' \
        "${named[@]}" ${children[@]+"${children[@]}"}
fi

status=0
while IFS= read -r hit; do
    echo "step-12-search-files: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w"])crate::search\b|use moss_search(::\{\s*self\b|;)/mg) { print "$ARGV: $&\n" }
' || true)
while IFS= read -r hit; do
    echo "step-12-search-files: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files crates/search | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w])crate::search\b/mg) { print "$ARGV: $&\n" }
' || true)
# The rewrite outside the crate leaves strings alone (log targets name
# modules), but a path in a string attribute (`deserialize_with = "crate::..`)
# must follow the move.
while IFS= read -r hit; do
    echo "step-12-search-files: string path not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -ne '
    print "$ARGV:$.: $&\n" while /"crate::search\b/g; close ARGV if eof;
' || true)
while IFS= read -r hit; do
    echo "step-12-search-files: warning: check this path by hand: $hit" >&2
done < <(rs_files "${outside[@]}" | xargs -0 -r perl -0ne '
    while (/use crate::\{([^;]*?)\};/sg) {
        print "$ARGV: use crate::{..} names search\n"
            if $1 =~ /(^|[\s,{])search(::|[\s,}]|$)/;
    }
    # A `super::` chain that climbs to the crate root (src/a/b.rs needs two).
    (my $m = $ARGV) =~ s{^src/}{};
    $m =~ s{(/mod)?\.rs$}{};
    my $depth = ($m =~ tr{/}{}) + 1;
    while (/\b((?:super::)+)(search)\b/g) {
        my $n = () = $1 =~ /super::/g;
        print "$ARGV: $1$2\n" if $ARGV =~ m{^src/} && $n >= $depth;
    }
' || true)

# ---- Part 2: moss-files ----

old=src/export
dst=crates/files/src
if [[ ! -f crates/files/Cargo.toml ]]; then
    echo "step-12-search-files: crates/files/Cargo.toml is missing (it comes with the step-12 commit)" >&2
    exit 1
fi

# Tracked and new .rs files that exist in the work tree.
rs_files() {
    git ls-files -z --cached --others --exclude-standard -- "$@" \
        | while IFS= read -r -d '' f; do
            if [[ $f == *.rs && -f $f ]]; then printf '%s\0' "$f"; fi
        done
}

# `super::` paths that leave their top-level module, while it is in src/export.
if [[ -d $old ]]; then
    tops='keys|tree|bytes|fstree|dav|mount|nfs|localmount|strm|http|download|url_for|URL_PREFIX|Exports'
    for f in "$old"/*.rs "$old"/*/mod.rs; do
        [[ -f $f && $f != "$old/mod.rs" ]] || continue
        TOPS=$tops perl -pi -e 's/(?<![\$\w:])super::($ENV{TOPS})\b/crate::export::$1/g' "$f"
    done
    for f in "$old"/localmount/*.rs; do
        [[ -f $f ]] || continue
        if [[ $f == "$old/localmount/fuseops.rs" ]]; then
            # fuseops leaves localmount: its `super::` (not `super::*` in its
            # tests module) names localmount.
            perl -pi -e 's/(?<![\$\w:])super::(?!\*)(\w)/crate::export::localmount::$1/g' "$f"
        else
            perl -pi -e 's/(?<![\$\w:])super::fuseops\b/crate::export::localmount::fuseops/g' "$f"
        fi
    done
fi

# The moves.
move() {
    if [[ -e $1 ]]; then
        mkdir -p "$(dirname "$2")"
        git mv "$1" "$2"
    fi
}
move "$old/mod.rs" "$dst/lib.rs"
move "$old/keys.rs" "$dst/core/keys.rs"
move "$old/tree.rs" "$dst/core/tree.rs"
move "$old/tree" "$dst/core/tree"
move "$old/fstree" "$dst/core/tree/fs"
move "$old/bytes.rs" "$dst/core/bytes.rs"
move "$old/bytes" "$dst/core/bytes"
move "$old/dav" "$dst/serve/dav"
move "$old/mount.rs" "$dst/serve/mount.rs"
move "$old/nfs" "$dst/serve/nfs"
move "$old/localmount/fuseops.rs" "$dst/serve/fuse.rs"
move "$old/strm.rs" "$dst/jobs/strm.rs"
move "$old/strm" "$dst/jobs/strm"
move "$old/localmount" "$dst/jobs/mount"
move "$old/http.rs" "$dst/http.rs"
move "$old/download" "$dst/download"
move "$old/tests.rs" "$dst/tests.rs"
if [[ -d $old ]]; then
    rmdir "$old" 2>/dev/null || {
        echo "step-12-search-files: $old still holds files this script does not place:" >&2
        find "$old" -type f >&2
        exit 1
    }
fi

perl -0pi -e 's/^pub mod export;\n//mg' src/lib.rs

# The new module files.
if [[ ! -f $dst/core/mod.rs ]]; then
    cat >"$dst/core/mod.rs" <<'EOF'
//! What every way in shares: the access keys ([`keys`]), the one tree of the
//! catalog that other apps see ([`tree`], with its file-system view
//! [`tree::fs`]), and the byte server ([`bytes`]).

pub mod bytes;
pub mod keys;
pub mod tree;
EOF
fi
if [[ ! -f $dst/serve/mod.rs ]]; then
    cat >"$dst/serve/mod.rs" <<'EOF'
//! The ways other apps read the library: the WebDAV share ([`dav`]), the
//! signed per-file links under `/x/` ([`mount`]), the NFS export ([`nfs`]),
//! and the FUSE file system's answers (`fuse`, built on Linux with the
//! `fuse` feature, and for tests).

pub mod dav;
#[cfg(any(test, all(target_os = "linux", feature = "fuse")))]
pub mod fuse;
pub mod mount;
pub mod nfs;
EOF
fi
if [[ ! -f $dst/jobs/mod.rs ]]; then
    cat >"$dst/jobs/mod.rs" <<'EOF'
//! The work that keeps the library's files in place for other apps: the
//! `.strm` export ([`strm`]) and the local library mount ([`mount`]).

pub mod mount;
pub mod strm;
EOF
fi
# fuse is a module of serve now, fs a module of core::tree.
perl -0pi -e 's/^#\[cfg\(any\(test, all\(target_os = "linux", feature = "fuse"\)\)\)\]\npub mod fuseops;\n//m' \
    "$dst/jobs/mount/mod.rs"
if ! grep -q '^pub mod fs;' "$dst/core/tree.rs"; then
    perl -0pi -e 's/\A((?:\/\/![^\n]*\n)*\n?)/$1pub mod fs;\n\n/' "$dst/core/tree.rs"
fi
# lib.rs: the header and module list of the new layout.
if grep -q '^pub mod keys;' "$dst/lib.rs"; then
    perl -0pi -e '
        s{\A(?://![^\n]*\n)+}{//! moss-files: the library served as files to other apps. A media server
//! that plays `.strm` files, a WebDAV client, an NFS client or the local
//! mount read the library through it, and so does the holder of a signed
//! per-file link. The catalog\x27s media file records stay in moss-catalog;
//! this crate serves them.
//!
//! - [`core`]: what every way in shares: access keys ([`core::keys`]), the
//!   one tree of the catalog ([`core::tree`], as a file system in
//!   [`core::tree::fs`]) and the byte server ([`core::bytes`]).
//! - [`serve`]: the ways in. WebDAV at `/dav/library/` ([`serve::dav`]),
//!   signed per-file links `/x/<key id>/<mac>/<file id>/<export name>`
//!   ([`serve::mount`], made by [`url_for`]), the read-only NFSv3 export on
//!   `127.0.0.1` ([`serve::nfs`]) and the FUSE file system (`serve::fuse`,
//!   built on Linux with the `fuse` feature, and for tests).
//! - [`jobs`]: the work that keeps them up. The `.strm` export writes one
//!   URL file per catalog file to a folder another media server reads
//!   ([`jobs::strm`]); the library mount mounts the tree at a folder of this
//!   computer and keeps it healthy, over NFS on macOS and FUSE on Linux
//!   ([`jobs::mount`]).
//! - [`http`]: the admin routes. `GET/POST /api/v1/admin/access-keys` and
//!   `DELETE .../{id}` make, list and revoke keys; `POST
//!   /api/v1/admin/exports/strm/rebuild` runs the `.strm` export now.
//! - [`download`]: the signed download links of the `/video/` mount.
};
        s{^pub mod bytes;\npub mod dav;\npub mod download;\npub mod fstree;\npub mod http;\npub mod keys;\npub mod localmount;\npub mod mount;\npub mod nfs;\npub mod strm;\npub mod tree;\n}{pub mod core;\npub mod download;\npub mod http;\npub mod jobs;\npub mod serve;\n}m;
        s{^pub use mount::Exports;\n}{pub use serve::mount::Exports;\n\nuse crate::core::{bytes, keys, tree};\n}m;
    ' "$dst/lib.rs"
fi
# Every crate root denies unsafe code (scripts/check-usenet-boundary.sh).
if ! grep -q '^#!\[deny(unsafe_code)\]' "$dst/lib.rs"; then
    perl -0pi -e 's/\A((?:\/\/![^\n]*\n)*)/$1#![deny(unsafe_code)]\n/' "$dst/lib.rs"
fi

# The path map: `export::<m>` -> its new place.
MAP='
    sub newpath {
        my $p = shift;
        $p =~ s/^localmount::fuseops\b/serve::fuse/
            or $p =~ s/^localmount\b/jobs::mount/
            or $p =~ s/^fstree\b/core::tree::fs/
            or $p =~ s/^(keys|tree|bytes)\b/core::$1/
            or $p =~ s/^(dav|mount|nfs)\b/serve::$1/
            or $p =~ s/^strm\b/jobs::strm/;
        return $p;
    }
    sub group {
        my ($root, $items) = @_;
        my @names = map { s/^\s+|\s+$//gr } split /,/, $items;
        return "${root}::{" . join(", ", map { newpath($_) } grep { length } @names) . "}";
    }
    # A file path under src/export: its place under crates/files/src.
    sub newfile {
        my $p = shift;
        $p =~ s{^mod\.rs$}{lib.rs}
            or $p =~ s{^localmount/fuseops\.rs}{serve/fuse.rs}
            or $p =~ s{^localmount\b}{jobs/mount}
            or $p =~ s{^fstree\b}{core/tree/fs}
            or $p =~ s{^(keys|tree|bytes)\b}{core/$1}
            or $p =~ s{^(dav|mount|nfs)\b}{serve/$1}
            or $p =~ s{^strm\b}{jobs/strm};
        return $p;
    }
    sub in_str { my $n = () = $_[0] =~ /(?<!\\)"/g; $n % 2 }
'
export MAP

# Inside the crate.
rs_files crates/files | xargs -0 -r perl -pi -e '
    BEGIN { eval $ENV{MAP}; die $@ if $@ }
    s/(?<![\$\w"])(?:crate|moss)::export::\{([^{}]*)\}/group("crate", $1)/ge;
    s/(?<![\$\w"])(?:crate|moss)::export::(localmount::fuseops\b|\w+)/"crate::" . newpath($1)/ge;
    s{`src/export/([\w./]*)}{"`crates/files/src/" . newfile($1)}ge;
'
# The test names in the mount tests (CHILD_TEST and the doc commands).
rs_files crates/files | xargs -0 -r perl -pi -e '
    s/\bcargo test (--release )?(--features fuse )?--lib export::/cargo test $1-p moss-files $2--lib export::/g;
    s/\bexport::localmount::/jobs::mount::/g;
    s/\bexport::nfs::/serve::nfs::/g;
'

# Everywhere else.
outside=(src tests benches examples crates ':!crates/files')
rs_files "${outside[@]}" | xargs -0 -r perl -pi -e '
    BEGIN { eval $ENV{MAP}; die $@ if $@ }
    s/(?<![\$\w"])(?:crate|moss)::export::\{([^{}]*)\}/in_str($`) ? $& : group("moss_files", $1)/ge;
    s/(?<![\$\w"])(?:crate|moss)::export::(localmount::fuseops\b|\w+)/in_str($`) ? $& : "moss_files::" . newpath($1)/ge;
    s{`src/export/([\w./]*)}{"`crates/files/src/" . newfile($1)}ge;
'

# A module imported by name (`use crate::export::fstree::{self, ..}`) now
# binds its new name: `fs`, `mount`, `fuse`. Its bare paths follow, in that
# file and in its child files that take its names through `use super::*`.
rename_bare() {
    local import=$1 from=$2 to=$3 files=() children=()
    while IFS= read -r -d '' f; do files+=("$f"); done < <(rs_files src tests benches examples crates \
        | xargs -0 -r perl -0ne "print \"\$ARGV\\0\" if /\\b$import(?:::\\{\\s*self\\b|;)/" || true)
    ((${#files[@]})) || return 0
    NAMED=$(printf '%s\n' "${files[@]}")
    export NAMED
    while IFS= read -r -d '' f; do children+=("$f"); done < <(rs_files src tests benches examples crates \
        | xargs -0 -r perl -0ne '
            BEGIN { %named = map { $_ => 1 } split /\n/, $ENV{NAMED} }
            next unless /^\s*use super::\*;/m;
            (my $dir = $ARGV) =~ s{/[^/]+$}{};
            $dir =~ s{/[^/]+$}{} if $ARGV =~ m{/mod\.rs$};
            my @parents = ("$dir/mod.rs", "$dir.rs");
            (my $stem = $ARGV) =~ s{_tests\.rs$}{.rs};
            push @parents, $stem if $stem ne $ARGV;
            print "$ARGV\0" if grep { $named{$_} } @parents;
        ' || true)
    FROM=$from TO=$to perl -pi -e 's/(?<![\$\w:"])$ENV{FROM}::/$ENV{TO}::/g' \
        "${files[@]}" ${children[@]+"${children[@]}"}
}
rename_bare 'core::tree::fs' fstree fs
rename_bare 'jobs::mount' localmount mount
rename_bare 'serve::fuse' fuseops fuse

while IFS= read -r hit; do
    echo "step-12-search-files: not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files src tests benches examples crates | xargs -0 -r perl -0ne '
    while (/(^|[^\$\w"])(?:crate|moss)::export\b|use moss_files(::\{\s*self\b|;)|\bfuseops\b|\blocalmount\b|\bfstree\b/mg) { print "$ARGV: $&\n" }
' || true)
while IFS= read -r hit; do
    echo "step-12-search-files: string path not rewritten, fix by hand: $hit" >&2
    status=1
done < <(rs_files src tests benches examples crates | xargs -0 -r perl -ne '
    print "$ARGV:$.: $&\n" while /"(?:crate|moss)::export\b/g; close ARGV if eof;
' || true)
while IFS= read -r hit; do
    echo "step-12-search-files: warning: check this path by hand: $hit" >&2
done < <(rs_files src tests benches examples | xargs -0 -r perl -0ne '
    while (/use crate::\{([^;]*?)\};/sg) {
        print "$ARGV: use crate::{..} names export\n"
            if $1 =~ /(^|[\s,{])export(::|[\s,}]|$)/;
    }
    (my $m = $ARGV) =~ s{^src/}{};
    $m =~ s{(/mod)?\.rs$}{};
    my $depth = ($m =~ tr{/}{}) + 1;
    while (/\b((?:super::)+)export\b/g) {
        my $n = () = $1 =~ /super::/g;
        print "$ARGV: $1export\n" if $ARGV =~ m{^src/} && $n >= $depth;
    }
' || true)

# Imports move: `moss_search` and `moss_files` sort apart from `crate::`.
cargo fmt --all
exit $status
