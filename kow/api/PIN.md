# Pinned moss API spec

`moss-openapi.yaml` is a copy of `api/openapi.yaml` from the moss repo
(`../moss`, local checkout). Never edit it here; change it in moss and run
`api/sync.sh`.

- `info.version`: 0.46.0
- moss commit: `81c3a4390b265382e0a99fa5345d9ba242f4cc7e` (`feat(catalog): list requested titles in their library before a file exists`)
- Copied: 2026-12-03, from a clean working tree (no uncommitted changes under `api/`)
- Method: `api/sync.sh` copies the file and rewrites this record, as leaned in C2 of `DISCUSSION.md`.

To refresh: run `api/sync.sh`, then `npm run gen:api` in `web/`, check the
build and tests, and commit the three changed files together.
