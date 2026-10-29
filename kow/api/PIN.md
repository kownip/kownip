# Pinned moss API spec

`moss-openapi.yaml` is a copy of `api/openapi.yaml` from the moss repo
(`../moss`, local checkout). Never edit it here; change it in moss and run
`api/sync.sh`.

- `info.version`: 0.25.0
- moss commit: `42a0d0262b79aa8fa6a4b07f2b18aa1de2e26de3` (`Merge branch 'main' into feat/auth-login-logout-me-identity`)
- Copied: 2026-10-29, from a clean working tree (no uncommitted changes under `api/`)
- Method: `api/sync.sh` copies the file and rewrites this record, as leaned in C2 of `DISCUSSION.md`.

To refresh: run `api/sync.sh`, then `npm run gen:api` in `web/`, check the
build and tests, and commit the three changed files together.
