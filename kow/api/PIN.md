# Pinned moss API spec

`moss-openapi.yaml` is a copy of `api/openapi.yaml` from the moss repo
(`../moss`, local checkout). Never edit it here; change it in moss and run
`api/sync.sh`.

- `info.version`: 0.27.0
- moss commit: `d96c0a1da16843ed9120658cf18c3983c302d291` (`feat(search): in-app, online and admin search over a title metadata store`)
- Copied: 2026-11-03, from a clean working tree (no uncommitted changes under `api/`)
- Method: `api/sync.sh` copies the file and rewrites this record, as leaned in C2 of `DISCUSSION.md`.

To refresh: run `api/sync.sh`, then `npm run gen:api` in `web/`, check the
build and tests, and commit the three changed files together.
