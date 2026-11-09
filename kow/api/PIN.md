# Pinned moss API spec

`moss-openapi.yaml` is a copy of `api/openapi.yaml` from the moss repo
(`../moss`, local checkout). Never edit it here; change it in moss and run
`api/sync.sh`.

- `info.version`: 0.34.0
- moss commit: `2136649cec0dc37e7e9d4c26ba2be6943317d887` (`feat(tasks): add persistent task scheduler`)
- Copied: 2026-11-06, by hand from the scheduler worktree (sync.sh refuses a dirty tree); verified byte-identical to moss `main` at that commit on 2026-11-09
- Method: `api/sync.sh` copies the file and rewrites this record, as leaned in C2 of `DISCUSSION.md`.

To refresh: run `api/sync.sh`, then `npm run gen:api` at the repository root, check the
build and tests, and commit the three changed files together.
