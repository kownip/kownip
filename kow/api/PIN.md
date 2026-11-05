# Pinned moss API spec

`moss-openapi.yaml` is a copy of `api/openapi.yaml` from the moss repo
(`../moss`, local checkout). Never edit it here; change it in moss and run
`api/sync.sh`.

- `info.version`: 0.33.0
- moss commit: `31ac625` plus uncommitted changes (folder detection, and `delete_files` plus `can_delete_files` for deleting a library's files). Re-run `api/sync.sh` once moss commits.
- Copied: 2026-11-04, by hand from moss's working tree (sync.sh refuses a dirty tree)
- Method: `api/sync.sh` copies the file and rewrites this record, as leaned in C2 of `DISCUSSION.md`.

To refresh: run `api/sync.sh`, then `npm run gen:api` in `web/`, check the
build and tests, and commit the three changed files together.
