#!/usr/bin/env bash
# M-L2 step 14a: edge cuts (download->catalog, catalog->accounts,
# files->acquisition, search->admin, part of files->admin). The scan edges
# are step 14b; files->admin's settings keys go with step 15.
#
# This script does the path rewrites and the manifest lines. The items that
# move are hand edits of the step (see its commit message): http_time into
# moss_platform::timestamp, VIDEO_EXTENSIONS into moss-catalog, workdir's
# path helpers into moss_platform::paths, the jobs API starter adapters into
# moss's app::starters, and the two search tests that need moss-admin into
# moss.
#
# Idempotent: a rerun finds nothing to rewrite.
#
# Usage: scripts/crate-split/step-14a-edge-cuts.sh

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$root"

[[ -d crates/files && -d crates/search ]] || { echo "step 14a: run after step 12" >&2; exit 1; }

rs_files() { find "$@" -name '*.rs' -print0; }

# download -> catalog: new_id is uuid_v4.
rs_files crates/download | xargs -0 perl -pi -e 's/\bmoss_catalog::new_id\(\)/moss_platform::random::uuid_v4()/g'

# catalog -> accounts: http_time is in platform's timestamp.
rs_files crates/catalog | xargs -0 perl -pi -e 's/\bmoss_accounts::auth::http_time\b/moss_platform::timestamp::http_time/g'

# files -> acquisition: VIDEO_EXTENSIONS is in moss-catalog.
rs_files crates src | xargs -0 perl -pi -e 's/\bmoss_acquisition::import::VIDEO_EXTENSIONS\b/moss_catalog::VIDEO_EXTENSIONS/g'

# workdir's path helpers are moss_platform::paths.
helpers='BoxFuture|LibraryRoots|canonical_dir|resolve_dir|same_path|contains|path_clean'
rs_files crates src | xargs -0 perl -pi -e '
    s/\b(?:moss_admin::|crate::)settings::workdir::('"$helpers"')\b/moss_platform::paths::$1/g;
    s/\bsettings::workdir::('"$helpers"')\b/moss_platform::paths::$1/g;
    s/\bmoss_admin::settings::workdir::\{([^}]*)\}/"moss_platform::paths::{$1}"/ge;
'
perl -pi -e 's/^use super::workdir::resolve_dir;$/use moss_platform::paths::resolve_dir;/' crates/admin/src/settings/mediadir.rs
perl -pi -e 's/^use super::workdir::\{canonical_dir, prepare_work_dir, same_path, LibraryRoots, WORK_DIR_KEY\};$/use super::workdir::{prepare_work_dir, WORK_DIR_KEY};\nuse moss_platform::paths::{canonical_dir, same_path, LibraryRoots};/' crates/admin/src/settings/service.rs
perl -pi -e 's/^use super::workdir::\{LibraryRoots, WORK_DIR_KEY\};$/use super::workdir::WORK_DIR_KEY;\nuse moss_platform::paths::LibraryRoots;/' crates/admin/src/settings/tests.rs
perl -pi -e 's/^impl LibraryRoots for /impl moss_platform::paths::LibraryRoots for /; s/(service::Service as Settings,) workdir::LibraryRoots,/$1/' src/app/mod.rs

# Manifests: the cut edges.
perl -0pi -e 's/^moss-catalog\.workspace = true\n//m' crates/download/Cargo.toml
perl -0pi -e 's/^moss-accounts\.workspace = true\n//m' crates/catalog/Cargo.toml
perl -0pi -e 's/^moss-admin\.workspace = true\n//m; s/^moss-accounts = \{ workspace = true, features = \["testing"\] \}\n//m' crates/search/Cargo.toml
perl -0pi -e 's/^moss-acquisition\.workspace = true\n//m' crates/files/Cargo.toml

cargo fmt --all

status=0
left=$( (grep -rn 'moss_catalog::new_id' crates/download
       grep -rn 'moss_accounts' crates/catalog
       grep -rnE 'moss_acquisition::import::VIDEO_EXTENSIONS|settings::workdir::('"$helpers"')\b' crates src) || true)
[[ -n "$left" ]] && { echo "step 14a: leftover paths:" >&2; echo "$left" >&2; status=1; }
exit $status
