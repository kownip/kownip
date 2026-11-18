# Design rules that outlive the plans

Kept from the old `docs/PLAN.md` (archived at `../.dev/archive/moss-PLAN.md`, Go-era
layout and commands dropped). The code and `api/openapi.yaml` win over this file.

- `/api/v1/` is JSON only. Errors are `{"error":{"code","message","details"}}`;
  clients branch on `code`, and a shipped code stays stable. Cursor pagination,
  UUID ids, empty lists are `[]`, never `null`. Only additive changes inside v1.
- `/video`, `/images`, `/assets`, `/healthz`, `/metrics` are reserved prefixes; UI
  routes must never collide with them.
- Clients never build `/video` URLs: the playback endpoint returns the full signed URL.
- Migrations are portable between SQLite and Postgres (UUIDs as TEXT, times as epoch
  ms BIGINT, JSON as TEXT). Never edit an applied one; add at the end.
- A failed provider fetch must not clear stored data (credits are replaced in one
  transaction; an absent response differs from a successful empty one).
- Tags (decided in `14-1-provider-research.md`): start with TMDB, keep provider-scoped
  ids, custom tags are shared and admin-edited, keep the name filter and shortcuts,
  use a separate id filter for provider and custom tags.
- Admin-curated collections: only admins write; viewer responses filter by library
  access and existence and omit empty collections.
- Report format for any delegated work: what changed, what was verified (commands and
  results), what was skipped. A report is a claim; re-read the diff.
