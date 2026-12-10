# Pinned moss API spec

`moss-openapi.yaml` is a copy of `api/openapi.yaml` from the moss repo
(`../moss`, local checkout). Never edit it here; change it in moss and run
`api/sync.sh`.

- `info.version`: 0.46.0
- moss commit: `37f2000291397699a7c964d0632d9478e3b3d078` (`feat(accounts): link and unlink outside accounts`), on the moss
  branch `feat/oidc-signin`, not on moss `main` yet. Re-pin from moss `main` when
  that branch merges.
- Copied: 2026-12-10, from a clean working tree (no uncommitted changes under `api/`)
- Method: `api/sync.sh` copies the file and rewrites this record, as leaned in C2 of `DISCUSSION.md`.

To refresh: run `api/sync.sh`, then `npm run gen:api` in the repo root, check the
build and tests, and commit the three changed files together.
