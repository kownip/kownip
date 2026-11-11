# Pinned moss API spec

`moss-openapi.yaml` is a copy of `api/openapi.yaml` from the moss repo
(`../moss`, local checkout). Never edit it here; change it in moss and run
`api/sync.sh`.

- `info.version`: 0.34.0
- Copied from the local moss working tree, including its uncommitted API changes; no commit identifies this copy yet.
- Method: copied by hand because `api/sync.sh` refuses an uncommitted moss API. Run the sync script once those changes are committed.

To refresh: run `api/sync.sh`, then `npm run gen:api` at the repository root, check the
build and tests, and commit the three changed files together.
