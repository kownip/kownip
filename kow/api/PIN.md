# Pinned moss API spec

`moss-openapi.yaml` is a copy of `api/openapi.yaml` from the moss repo
(`../moss`, local checkout). Never edit it here; change it in moss and run
`api/sync.sh`.

- `info.version`: 0.46.0
- moss commit: `0ef9ae8537aea4bf15b9b408e54d76cd17237d53` (`feat(preferences): strict value shapes for every key, new keys for kow settings, per-user total, preference events (K-X6)`)
- Copied: 2026-12-09, from a clean working tree (no uncommitted changes under `api/`)
- Method: `api/sync.sh` copies the file and rewrites this record, as leaned in C2 of `DISCUSSION.md`.

To refresh: run `api/sync.sh`, then `npm run gen:api` in the repo root, check the
build and tests, and commit the three changed files together.
