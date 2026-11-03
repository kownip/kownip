# moss work plan

Written 2026-10-22. Each task is a brief a subagent can pick up on its own. Read "Ground rules" first.
Priority (firm): core logic (libraries, items, metadata, scan, storage, playback) before anything
account-shaped. Accounts (users, local-password sign-in, access grants) are Phase 12, decided 2026-10-29;
OIDC and the TV pairing code stay in the backlog.

## Tasks

Tick a box when the task is merged. Briefs of merged tasks are pruned (git history has them); open tasks keep theirs below.

- [x] 0.1 Commit the browse fix
- [x] 1.1 Signed media links
- [x] 1.2 Track selection
- [x] 1.3 Playback endpoint (after 1.1, 1.2)
- [x] 1.4 Wire-up and end-to-end test (after 1.3)
- [x] 2.1 Watch progress (after 1.3)
- [x] 3.1 DELETE library
- [x] 3.2 Periodic rescans, PATCH library
- [x] 4.1 Shows schema and store
- [x] 4.2 Show filename parser (after 4.1)
- [x] 4.3 Show scanner (after 4.1)
- [x] 4.4 TMDB TV provider (after 4.1)
- [x] 4.5 Show browse (after 4.1)
- [x] 4.6 Episode playback and progress (after 2.1, 4.3, 4.5)
- [ ] 5.1 Web UI (deferred, not scheduled; see Phase 5)
- [x] 6.1 Hooks consumer
- [x] 6.2 `Invalidate` on change
- [x] 6.3 Postgres contract tests
- [x] 6.4 Metrics (only if wanted)
- [x] 7.1 PGS subtitles for client-side rendering (vod serves the raw `.sup` route)
- [x] 8.0 Wire the vod transcode engine (vod B6 merged 2026-10-27; see Phase 8)
- [x] 8.1 Transcode in the playback request (after 8.0)
- [x] 8.2 Transcode admission limit and metrics (after 8.1)
- [x] 8.3 Subtitle burn-in (after 8.1; PGS)
- [x] 9.1 Per-job log ring and polling endpoint
- [x] 9.2 SSE stream on `GET /api/v1/jobs/{id}/logs` (`Accept: text/event-stream`)
- [x] 10.1 Library counts and size on `Library` (KOW item 1)
- [x] 10.2 Progress totals for every phase (KOW item 3)
- [x] 10.3 Result caps, scan outcome, and spec fixes (KOW items 4, 5 part, 6; spec 0.18.0)
- [x] 10.4 Job queue and the `queued` state (KOW item 2; pause and resume landed with it)
- [x] 10.5 Dashboard `resources` and `metadata_providers` (KOW item 5)
- [x] 10.6 Media bytes-served counter on `/video/` (shared by 10.7 and 10.8)
- [x] 10.7 Metrics history ring (KOW item 9; after 10.6)
- [x] 10.8 Playback sessions and active streams (KOW item 8; after 10.6; 8a then 8b)
- [x] 10.9 Directory browser `GET /api/v1/admin/fs` (KOW item 10; whole filesystem, loopback-only)
- [x] 10.10 Runtime settings API: `GET`/`PATCH /api/v1/admin/config` (decided 2026-10-28; auth seam, loopback-only writes)
- [x] 10.11 Make `MOSS_TRANSCODE_WORK_DIR` a writable setting (KOW item 11; after 10.10) (spec 0.19.0)
- [x] 11.1 Mock server skeleton: serves every spec route from fixtures (see Phase 11)
- [x] 11.2 Scripted jobs: fake scan and metadata progress, queue, pause, failure, SSE logs
- [x] 11.3 Scenario control and contract test against the spec
- [x] 12.1 Users, credentials and auth sessions: store, migration 0005 (see Phase 12)
- [x] 12.2 Login, logout, me and identity context (after 12.1)
- [x] 12.3 First-run setup (after 12.2)
- [x] 12.4 Protect the API; `requireAdmin` checks `is_admin` (after 12.3)
- [x] 12.5 Per-user progress, playback and streams (after 12.4)
- [x] 12.6 User admin endpoints and password change (after 12.5)
- [x] 12.7 Roles and access grants: store, migration 0006, admin endpoints (after 12.6)
- [x] 12.8 Enforce access on browse, search, detail, playback and progress (after 12.7)
- [x] 13 Search: in-app `GET /api/v1/search`, online search, admin search, with prerequisites 13.P1-13.P5 (built 2026-11-03, spec 0.27.0, migration 0008; `docs/search.md` "Built")
- [ ] 14.1 Research: what tag-like fields TMDB, TVDB and AniList return (planning; see Phase 14)
- [ ] 14.2 Hubs: per-user pinned filter pages for the client nav (planning; after 14.1)
- [ ] 14.3 Pinned libraries: per-user pins for the client Browse menu (planning; no dependency on 14.1)
- [ ] 14.4 Collections: admin-curated, named, ordered rows of titles on the client Home (planning)
- [x] 14.5 Online metadata search: built as task 13.7 in `docs/search.md` (TMDB; more providers after the 14.1 research)
- [x] 15.1 Per-user preferences store; the first key is `subtitle-style` (KOW request 19 part 1; migration 0007, spec 0.26.0; see `docs/subtitle-styling.md`)
- [x] V.1 Verify TMDB fixtures against the live API (verified 2026-10-29; no parser changes needed)

## Where things stand

Everything except the web UI is merged: Phases 0-4 and 6-9, the Phase 10 KOW requests, the mock server (Phase 11)
and Phase 12 (local accounts: first-run setup, sign-in, per-user progress, user admin, roles and library access).
The API and `/video/` require sign-in, admin routes require an administrator (migrations 0001-0006), and PGS is
delivered raw to client-side renderers.

Not built: web UI (Phase 5, deferred).

## Ground rules (copy into every subagent brief; worktrees lack AGENTS.md and CLAUDE.md)

- Layout: `cmd/` + `internal/<domain>/<feature>/`. A feature package owns its `http.go` (`Routes(api.Router)`),
  model, service and store code. Features do not import sibling features; cross-domain calls go through a
  small interface defined at the consumer. Shared plumbing lives in `internal/platform/`. Create a
  directory only when you work in it. `internal/app` is the only place that constructs dependencies;
  `internal/server` is the only place that mounts routes.
- HTTP: `/api/v1/` is JSON only. Errors use `api.Error` (`{"error":{"code","message","details"}}`); clients
  branch on `code`; new codes are stable once shipped. Cursor pagination, UUID ids, empty lists are `[]` never
  `null`. Only additive changes inside v1. Every new route is registered through `Routes(api.Router)` and added
  to the route-list snapshot in `internal/server/server_test.go`. `/video`, `/images`, `/assets`, `/healthz`,
  `/metrics` are reserved prefixes; UI routes must never collide with them.
- Never construct `/video` URLs in a client; the playback endpoint returns the full signed URL.
- Migrations: new numbered file in `internal/platform/db/migrations/`, portable SQLite/Postgres (UUIDs as TEXT,
  times as epoch ms BIGINT, JSON as TEXT). Do not edit `0001_init.sql`. Migration numbers are assigned in this
  plan; do not take another task's number.
- Tests: table-driven where it fits, `t.Parallel` is not required. Store code is tested against `:memory:`
  SQLite via the existing `store_contract_test.go` pattern. Run `go build ./... && go vet ./... && go test ./...`
  before reporting done. The vod contract test skips without `../vod/tests/corpus/files`
  (`make -C ../vod/tests corpus`).
- Style: match surrounding code (comment density, naming, error wrapping `fmt.Errorf("pkg: ...: %w", err)`).
  No new dependencies without saying so in the report.
- Worktree setup: do not edit `go.mod`. Create an untracked `go.work`:
  `go 1.26.2` / `use .` / `replace github.com/kownip/vod => /Users/littlerandom/development/kownip/vod`.
- Commits: plain messages, no `Co-Authored-By`, no "generated with" footer. Commit on your branch only.
- Stay inside the packages you are assigned. If you need a change elsewhere, stop and report it.
- Report: what changed (files), what you verified (commands + results), anything you were unsure of or skipped.
  A report is a claim; the integrator re-reads the diff.

## Phase 5: web UI (deferred: not planned, do not build)

Status: deferred (user, 2026-10-22). Do not start, brief, or scaffold `web/`. The decision and client contract
below are kept so they are not lost if the UI is picked up later.

**Decision.** React SPA: a Vite/React build in `web/`, embedded with `go:embed` and served under `/assets`, with
`index.html` as the fallback for GETs outside the reserved prefixes. Single-binary deployment unchanged. (Open
question 4, answered: the client-side optimizations below need an app, not served pages.)

**Client contract (agreed; do not re-litigate in subagent briefs).**

- One HTML document per session. After boot the client owns routing (History API); `/api/v1` is data, `/images`
  is artwork, `/video` is media. The server never renders a page.
- Routing: screens are paths (`/libraries`, `/libraries/{id}`, `/series/{id}`, `/play/{itemId}`); overlays are
  search params (`?item=`) so the base screen stays mounted and Back dismisses the layer instead of leaving the
  app; the player is a route, not an overlay. The URL is the only durable state — refresh restores whatever it
  encodes; transient view state that must survive a refresh (grid scroll, filters) goes to `sessionStorage`.
  In-memory-only screen state is a bug.
- Because every view is reachable by URL, the fallback is mandatory: a refresh on a deep link boots the app.
- API notes for the client: list responses are lean cards (`poster_url`/`thumb_url` present only when the image
  exists, `playable` flags, opaque cursors, `next_cursor: null` ends the list); detail endpoints carry the fat
  model (movie/series add `backdrop_url` beside the poster; series embed seasons). Use image URLs verbatim
  (server-relative, unsigned). `POST /api/v1/items/{id}/playback` returns `{url, expires_at}`; never build
  `/video` URLs in the client.
- Entry cost: route-level code splitting, player (and hls.js once transcode lands) lazily loaded, modulepreload
  for entry chunks, boot data fetched in parallel with the bundle, skeleton shell for first paint.
- Memory discipline (long-lived tab): virtualize grids, cap the query cache, one uniform player teardown
  (`src=""`, `load()`, revoke object URLs, destroy hls.js), every effect/subscription cleans up on unmount.
  Review checklist, not a later optimization.

**Static mount.** Live in `internal/server` (not `api.Router`): `/assets/*` from the embedded FS, plus the index
fallback for everything outside `/api/`, `/video/`, `/images/`, `/assets/`, `/healthz`, `/metrics`. Extend
`TestRoutesStayInsideReservedPrefixes` with `/assets` and add the mandatory collision test: API/video/image paths
are never answered by the fallback, and `/assets` misses stay 404.

**Suggested order when started** (scaffold first, embed wiring last):
1. `web/` Vite + React + router + data layer, dev proxy to a locally running moss; browse screens against the
   real API.
2. Library dashboard, virtualized grids, detail overlays via `?item=`.
3. Player route: playback POST, progress PUT on pause/close, continue-watching strip.
4. Embed `web/dist` under `/assets`, fallback + collision test, then `go build ./... && go vet ./... && go test ./...`.

## Phase 7: image-based subtitles (PGS), merged

Decided 2026-10-23: deliver PGS as the raw stream for a client-side renderer (native players such as mpv,
VLC and ExoPlayer; a browser needs a JS renderer). Merged as 7.1 once vod served the raw `.sup` route; the
brief is in git history. Other image formats (VobSub) stay unavailable. Burn-in is Phase 8.3.

## Phase 10: KOW requests (dashboard and libraries)

Added 2026-10-28. KOW (the web portal) wrote its remaining needs in `../kow/MOSS-REQUESTS.md`, checked against
spec 0.6.0; the item numbers below are that doc's. Item 10 (directory browser) was added the same day when KOW
designed its Add library drawer. Item 11 (transcode work folder) was added 2026-10-28 as a settings item when
KOW asked for it. Items 1 to 3 and 5 (10.1, 10.2, 10.4, 10.5) are merged; their briefs were
pruned from this plan (git history has them). Every change is additive within v1: new fields
optional, `info.version` minor bump per merged task, `server.SpecVersion`, `TestRoutes` and the spec tests kept
green. Not planned: item 7 (library settings) was not requested; revisit when KOW asks.

### Feasibility, size and answers per item

| KOW item | Feasible | Size | Task |
|---|---|---|---|
| 4 write scope | answers only, plus spec text | XS | 10.3 |
| 5 cap on `failed`, `failed_total`, poll interval | yes | S | 10.3 |
| 6 spec fixes | yes, one needs a user decision | S | 10.3 |
| 8 active streams | yes, needs a session model | L | 10.8 |
| 9 metrics history | yes, CPU needs a decision | M | 10.7 (+10.6) |
| 10 directory browser | yes, read-only | S | 10.9 |
| 11 transcode work folder | yes, one path writable with validation | S | 10.11 |

**Item 4 (10.3, answers).** `kind` and `root_path` stay immutable: items and files key to `library_id` and a
root-relative `rel_path`, so changing the root would orphan or mass-remove files on the next scan. KOW makes
both read-only on an existing library. Delete: confirmed. It removes the library's items, files, tracks,
images, external ids and watch progress in one transaction, deletes the downloaded images under the data
dir, and never touches files in the library root. It refuses with 409 `library_busy` while a scan or
metadata job runs, and finished jobs for the library stay in the in-memory history. The spec text will say
this. Scan/refresh already reject a duplicate with 409 `already_running`; the spec will list that
`error.code` explicitly.

**Item 5 (10.5, 10.3).** `resources`: Go heap and runtime memory from the stdlib (not RSS; the spec says
which), data-dir free and total bytes by `Statfs` (unix; other platforms report the section in
`unavailable`), and per library root a `readable` flag from a stat plus open with a short timeout, cached a
few seconds so a hung network mount cannot stall the dashboard. No CPU here (see 10.7); the latest metrics
sample can join `resources` later. `metadata_providers[]` (`name`, `configured`, `last_success_at`,
`last_error`): `configured` comes from `cfg.TMDBAPIKey.IsSet()`; the last success and error are kept in
memory by a small tracker around the TMDB client, so they reset on restart (the spec says so). `unavailable`
widens to `[libraries, library_counts, resources, metadata_providers, streams]`. Cap `ScanResult.failed` at
100 and add `failed_total`; do the same for the metadata result's `errors` (`errors_total`). Minimum poll
interval: 2 s, documented, not enforced (the dashboard is a few cheap queries); KOW's 5 s is fine.

**Item 6 (10.3).** `ops` is a surface: unauthenticated or token-only endpoints for monitors. `/healthz` stays
unauthenticated and KOW may rely on that; `/metrics` keeps `adminToken`. `servers`: replace the single
localhost entry with a templated `{scheme}://{host}` server whose default is localhost, because the real
address is a deployment choice. `license`: decided 2026-10-28 not to add one yet; the lint warning stays and `docs/api.md` keeps listing it. Restart: document that the job
list is in memory and empty after a restart, and tell clients to compare `server.started_at`; moss will not
persist jobs (experimental, no value yet). All files failed: today `succeeded`, because only fatal errors
fail a job. Keep that, and add `ScanResult.outcome` (`ok`, `partial`, `all_failed`) so KOW can label it
without counting; metrics keep `succeeded`.

**Item 8 (10.8).** The core problem: vod events carry a file id only and the signed link carries no session or
user, so moss cannot tell viewers apart and keeps nothing after `startPlayback`. Plan:
- New `internal/playback/sessions` registry. `startPlayback` creates a session (random 128-bit id) with user,
  item, file, mode, `transcode_reason`, protocol, packager, source video/audio, chosen tracks, output spec and
  client (profile name, remote address) and puts the session id in the signed link (new claim; the token
  format changes, fine while kownip has no prod).
- The `/video/` middleware (it already verifies the token before vod) updates `last_seen_at` and counts bytes
  per session, which also yields `bitrate_bps` over a short window. Remux and direct play are tracked too,
  which nothing does today. No vod change is needed.
- A session ends by rule, not by a stop call: `idle` after 30 s with no `/video/` request, dropped after 5
  minutes or at link expiry, whichever first (values configurable; user to confirm). KOW gets an `idle` flag.
  An optional explicit stop endpoint is later, only if wanted.
- `position_ms`: not knowable from segment requests without guessing. Fill it from `watch_progress` for that
  user and item when the row was updated after the session started; otherwise omit, and KOW shows
  `started_at`. The spec says which.
- "Who": the session stores the user id at creation, from `playback.UserID(ctx)`. It is `{id: "local",
  name: "local"}` for everyone until auth lands, and the shape does not change when it does.
- Admin-only: the dashboard has no admin gate today. Decided 2026-10-28: no `client.address` (and `client` as a
  whole waits) until users and auth exist. Accounts (see Backlog) are wanted soon and need their own phase
  before the "who" in streams is real; until then `user` is `local`.
- Shape: the KOW proposal, as is, with `GET /api/v1/admin/streams` and the dashboard `streams` section built by
  one function. Caps at 50 items, newest first. Section goes in `unavailable` when it fails.
- Split: 8a = registry, link claim, middleware, `active`, `transcodes`, and per item `id`, `user`, `item`
  (id, title, episode fields), `started_at`, `last_seen_at`, `idle`, `mode`, `transcode_reason`. 8b = the rest
  (`protocol`, `packager`, `video`, `audio`, `output`, `client.name`, `bitrate_bps`, `position_ms`).
- The admission limiter stays as is; rebasing it on sessions is a later cleanup, not part of this.

**Item 9 (10.6, 10.7).** A sampler goroutine (the `scan.Scheduler` ticker pattern) writes one fixed 10 s sample
into an in-memory ring sized for the 24 h maximum (8,640 samples, about half a megabyte). `GET
/api/v1/admin/metrics?window=&step=` serves it as JSON: `window` up to 24 h, `step` in 10s, 30s, 1m, 5m
(coarser steps average server-side), missed samples `null`, history lost on restart (`server.started_at`
says when). Bandwidth is media bytes moss sent on `/video/`, not the network card; it comes from the
bytes-served counter in 10.6 (a byte-counting wrapper in the `/video/` chain, the single source also used by
sessions), which also adds `moss_media_bytes_sent_total` to `/metrics`. CPU: the stdlib gives only this
process, and ffmpeg is a child process (via vod), where most load sits; `getrusage` counts a child only after
it exits. Honest options: (a) `process_pct` from `getrusage` on moss plus finished children, lagging and
undercounting live transcodes; (b) add `gopsutil` for the live process tree and host CPU. Decided 2026-10-28:
(b), a new dependency. `process_pct` is percent of one core
(can exceed 100); `host_pct` is whole-machine percent, or omitted if unreadable. `streams` and `transcodes`
in a sample come from 10.8 and are `null`/omitted until it lands. `moss_process_cpu_seconds_total` is added to
`/metrics` with the CPU source.

**Item 10 (10.9).** KOW's Add library drawer needs to choose a directory on the server's filesystem; the
browser cannot see it, and `POST /api/v1/libraries` rejects a bad path only at submit. KOW ships a typed
absolute path first, so this is an upgrade, not a blocker. Add
`GET /api/v1/admin/fs?path=` (the name is open) returning `path` (cleaned and symlink-resolved), `parent`
(null at `/`) and directories-only `entries[]` of `{name, path}`, plus `truncated`. `path` omitted means `/`.
One `os.ReadDir` per request, no recursion, no file names, sizes or contents; cap entries (say 1000) and say
whether `truncated` is a lower bound. Resolve `..` and symlinks so the stored `root_path` is what moss scans
and what `library_exists` compares. Errors in the existing `Error` shape: 400 `invalid_path` (relative,
NUL), 404 `path_not_found`, 400 `not_a_directory`, 403 `permission_denied`. `admin`-tagged and local-only
until auth: it exposes host directory names. Read-only throughout. Whether it browses the whole filesystem or
only configured roots is open (see Backlog and question 3); KOW needs the parent of each existing library
root as a shortcut, which it derives from `listLibraries`. Tests: `/`, nested, a regular file, missing,
relative, permission denied, symlink resolution, and the entry cap.

### 10.10 Runtime settings API

Decided 2026-10-28 (user): build it before auth exists, with guardrails, and wire real auth in later.

**Spec written first (2026-10-28, spec 0.16.0, `x-status: proposed`):** `getConfig`, `patchConfig`, schemas
`Config`, `ConfigSetting`, `ConfigPatch`, response `Forbidden`, and `docs/api.md` "Settings". The mock contract test
skips proposed operations until the mock serves them (`TODO(10.10)` in `internal/mock/server/contract_test.go`);
the implementation removes that skip and the `x-status` lines. The spec already carries the 0.16.0 bump.

- `GET /api/v1/admin/config`: every setting, effective value, `source` (`env` | `stored` | `default`),
  `writable` (bool) and `restart_required` (bool). Secrets (`MOSS_SIGNING_KEY*`, `MOSS_TMDB_API_KEY*`) are
  never returned, only `{"set": true|false}`.
- `PATCH /api/v1/admin/config`: body is a partial object of writable settings; unknown or non-writable keys
  are a 400 `invalid_setting` (details name the key); a bad value is a 400 `invalid_value`. Null resets a
  setting to its env or default value. Returns the same shape as GET.
- Writable set (only these): `MOSS_JOB_CONCURRENCY`, `MOSS_JOB_LOG_ENTRIES`, `MOSS_LOG_LEVEL`,
  `MOSS_TRANSCODE_MAX_STREAMS`, `MOSS_TRANSCODE_MAX_CONCURRENT`, `MOSS_PLAYBACK_LINK_TTL`. Never writable over
  the API: secrets, `MOSS_FFMPEG_PATH`, every path, the database, the listen address (read-only rows only).
  (10.11 adds one guarded exception: `MOSS_TRANSCODE_WORK_DIR`.)
  The same validation as `config.Validate` applies per key (for example concurrency >= 1).
- Storage: migration `settings(key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at BIGINT NOT NULL)`,
  portable SQLite/Postgres (take the next free migration number). Precedence: stored value wins over env,
  env over default; `source` says which. Stored values are loaded at startup after env.
- Live apply, no restart: job concurrency and log cap on the runner (new jobs use the new cap; running jobs
  are not cut), log level via a `slog.LevelVar`, transcode stream cap and concurrency on the admission
  limiter (running streams are not cut), link TTL for new links only. If a key cannot be applied live, mark it
  `restart_required` and say so in the spec rather than half-applying it.
- Guardrails: the routes are tagged `admin` with `adminToken` in the spec and mounted behind a no-op
  `requireAdmin` middleware in `internal/server` (the seam where auth plugs in). `PATCH` returns 403
  `loopback_only` unless the peer address is loopback (`GET` stays open like the dashboard). Both go away or
  tighten when accounts land.
- Also: the mock serves both routes (the mock contract test turns red otherwise); README lists the writable
  keys; spec minor bump and `SpecVersion`; route snapshot test; tests for precedence, reset with null,
  rejected keys and values, secrets never serialized, loopback gate (a non-loopback `RemoteAddr` gets 403),
  and live apply of each writable key.
- Touches `platform/config`, `platform/jobs`, `platform/db/migrations`, `app`, `server`, `api/openapi.yaml`
  and the mock: do not run in parallel with other jobs or config work.

### 10.11 Writable transcode work folder

Added 2026-10-28 (KOW item 11). `MOSS_TRANSCODE_WORK_DIR` is already in the settings registry (`type: path`, no
static default: `<data dir>/transcode` computed) but it is read-only, because 10.10 keeps every path out of the
writable set. An admin who fills the data volume or wants transcode scratch on a faster/separate disk currently
has to edit the environment and restart moss. This task makes this one path writable; all other paths, the
database, the listen address and secrets stay read-only.

- Registry: add `Writable: true` to `MOSS_TRANSCODE_WORK_DIR`. The Settings API and KOW's Settings page then
  expose the field automatically; `description` should say what vod stores there and that vod owns the contents.
- Validation on `PATCH` (same `config.Validate` rules, surfaced as `invalid_value` with the key in the message):
  absolute path; existing directory or create it with `0700` (state which); writable by the moss process;
  symlinks and `..` resolved and the resolved path stored. Refuse a library root or a directory inside one —
  a scan would index vod's segments as media — unless the scanner already ignores the work dir (it should
  compare resolved paths, not spellings). Reuse the existing settings error codes (`invalid_setting`,
  `invalid_value`); do not add path-specific codes for one key.
- Apply: the work dir is handed to vod when the engine is built (`internal/app`). Prefer applying to new
  transcode runs only and leaving running segments where they are; if vod cannot switch live, set
  `restart_required: true` and say so in the spec rather than half-applying. Never delete files in the old
  directory on a change; say who removes orphaned segments (crash/interrupted job) and when.
- `MOSS_TRANSCODE_CACHE_BYTES`: its default is derived from the work dir's filesystem (a quarter, capped at
  4 GiB). Say whether changing the dir re-derives it for new runs, and whether cached finished segments are
  discarded or left in the old folder.
- Precedence and reset: stored value over env over the computed default, `source` reports which; `PATCH null`
  resets to env or the computed default, as the settings API already does. Loopback-only `PATCH` remains the
  guardrail until auth.
- Spec: the settings schema already has `writable`/`restart_required`; update this key's description and bump
  `info.version` once merged. No new operation.
- Tests: settings list marks the key writable; PATCH round-trip and reset; relative, missing, file-not-dir,
  unwritable, symlink and inside-library-root paths rejected with `invalid_value`; stored vs env vs default
  source; running transcode keeps its old dir; new run uses the new one; restart persistence.
- KOW: the Settings page renders it as an editable path row with no client change; KOW item 10's directory
  browser can replace the typed field later.

Size S; independent of 10.6-10.9, after 10.10.

### Order

1. **10.3** next: spec text and small caps (written answers for items 4 and 6, `ScanResult.outcome`, the
   metadata `errors` cap); the license answer is settled (none yet).
2. **10.6** is small infrastructure and blocks both large items.
3. **10.7** before **10.8**: it ships alone (streams omitted from samples) and 10.8 is the largest, with the
   design questions above. 10.8a before 10.8b.
4. **10.9** is independent and small; it blocks only KOW's Add library drawer, so it can go any time.
5. **10.11** is small and independent once 10.10 is in; it is the first path allowed into the writable set.
   Keep the exception narrow (this key only) unless the user widens it.

Each task brief carries the Ground rules; each bumps `info.version` and `SpecVersion` once when merged.

## Phase 11: mock server for UI debugging

Added 2026-10-28. KOW and the `nip-*` clients need something to point at while debugging screens that real moss
only produces slowly or rarely: a scan that takes hours, a job stuck in `queued`, a failure half way, a library
with 40 000 items. Real moss cannot be made to do these on demand. The mock serves the same `/api/v1` contract
from fake data and scripted behaviour, so a UI developer can reproduce a state, fast-forward it, and replay it.

**Decisions to carry into every brief.**

- A separate binary, `cmd/moss-mock`, in this repo. It is never linked into `cmd/moss` and never reads a real
  database or library root. It lives here, not in KOW, so the spec and the mock change in one commit.
- The spec is the contract. Every operation in `api/openapi.yaml` is served; a test fails when a registered
  spec route is not answered by the mock, or when a fixture response does not validate against its schema.
  The mock must not drift from moss: when the spec gains a route, the contract test (11.3) goes red until the
  mock serves it.
- Reuse real code where behaviour is the point. The mock runs the real `platform/jobs` runner (queue, per-kind
  limit, pause, resume, cancel, log ring, SSE) with fake job functions, so jobs behave exactly as in moss.
  Everything else (libraries, browse, dashboard, playback, streams) is fixture data behind the same handlers'
  response shapes.
- Deterministic. A `--seed` makes generated titles, sizes and ids repeat, so a bug report can say "seed 7".
- No auth, listens on loopback by default, logs a banner saying it is a mock. Playback returns a URL for a tiny
  generated clip served by the mock itself; it does not transcode.

### 11.1 Skeleton and fixtures: `cmd/moss-mock`, `internal/mock/...`

- Flags and env: `--addr` (default `127.0.0.1:8081`), `--seed`, `--speed` (multiplier for all fake durations,
  default 1; 20 means a ten-minute scan takes thirty seconds), `--scenario` (see 11.3).
- Fixture generator: libraries of both kinds, movies, series with seasons and episodes, artwork as generated
  placeholder images served under `/images`, watch progress and continue-watching, dashboard (`counts`,
  `resources`, `metadata_providers`, `streams`, `server.started_at`), metrics history. Sizes are a flag
  (`--libraries`, `--items-per-library`) so a large library is one flag away.
- Writes (create, patch, delete library, progress heartbeats) mutate in-memory state and answer as moss does,
  including the error codes (`already_running`, `library_busy`, `invalid_path`). State resets on restart.
- Tests: boots, serves a handful of representative routes, same seed gives the same ids and titles.

### 11.2 Scripted jobs

- Fake job functions for `scan` and `metadata` registered with the real runner. A scan walks the phases
  (walking, indexing, probing, cleaning) with `phase_done` and `phase_total` moving, a closing `ScanResult`
  with `outcome` (`ok`, `partial`, `all_failed`) and a capped `failed` list with `failed_total`. Metadata
  reports `{done, total}` and per-item errors.
- Each job writes log entries through the job logger, sampled the way real scans are, so polling and the SSE
  stream show realistic lines, including `dropped` once the ring wraps on a long scan.
- Durations scale with `--speed` and with library size. The queue limit uses `MOSS_JOB_CONCURRENCY`'s default,
  so starting scans on several libraries shows `queued`.
- Tests: phases advance monotonically, cancel and pause take effect mid-run, a failing scenario produces the
  failure shape, SSE ends with `event: end`.

### 11.3 Scenario control and the spec contract test

- Scenarios are named presets chosen with `--scenario` or switched at runtime: `healthy`, `slow-scan`,
  `scan-fails`, `metadata-provider-down`, `disk-nearly-full`, `many-streams`, `empty-server`. A scenario sets
  fixture sizes, job outcomes and the dashboard `unavailable` list.
- Control endpoints live outside `/api/v1`, under `/__mock/` (never in the spec): `POST /__mock/scenario`,
  `POST /__mock/speed`, `POST /__mock/reset`, and `POST /__mock/jobs` to start a scripted job on demand with a
  chosen outcome. The mock's own landing page at `/__mock/` lists them with curl examples.
- Contract test: load `api/openapi.yaml`, assert every operation is routed, and validate each fixture response
  and each scenario's job and dashboard output against the schemas. Add the mock's routes check to the
  existing spec tests so a spec change that the mock cannot serve fails CI.
- Docs: a short README section: how KOW points at the mock (`MOSS_URL=http://127.0.0.1:8081`) and the scenario
  list.

## Phase 12: accounts and sign-in (local passwords)

Added 2026-10-29. The user chose real sign-in over an unauthenticated `X-Moss-User` stopgap: local passwords
first, OIDC later (backlog). Moss will be reached from other machines soon; later it may run in one container
with KOW, and as a microservice. So auth is a moss API checked against moss's database on every request (no
self-contained tokens), and nothing depends on which origin serves the web UI.

**Decisions to carry into every brief.** Items marked (proposed) were not answered by the user; confirm before
the first brief is launched.

- Profile == user: one `users` table. Separate profiles under one account come later. (proposed)
- Usernames: 3-32 characters, lowercase letters, digits, `.`, `_`, `-`. Passwords: at least 12 characters, at
  most 1024 bytes, no composition rules. (proposed)
- Hashing: argon2id via `golang.org/x/crypto/argon2`, a new dependency (12.1 says so in its report). Parameters
  at or above the OWASP minimum; the report states them.
- Sessions: opaque 256-bit random token; only its SHA-256 hash is stored. Sliding lifetime
  (decided 2026-10-29): `MOSS_SESSION_TTL` (default 720h) is renewed by activity, and `MOSS_SESSION_MAX_AGE`
  (default 2160h, measured from `created_at`) is the hard cap after which the user signs in again. Logout, password change and disabling a user revoke. The table is `auth_sessions`, not `sessions`:
  `internal/playback/sessions` and `internal/server/sessions.go` already mean playback sessions.
- Transports: `Authorization: Bearer <token>` for native clients; cookie `moss_session` (HttpOnly,
  SameSite=Lax, Path=/) for the web. `Secure` is set when `MOSS_COOKIE_SECURE=true` (default false). Moss does
  not trust forwarded headers in this phase; the TLS proxy operator sets the flag.
- TLS: moss does not terminate TLS in this phase. Any non-loopback use goes behind a TLS reverse proxy; the
  existing non-loopback startup warning stays and the README says so.
- The loopback gates on `PATCH /api/v1/admin/config` and `GET /api/v1/admin/fs` stay as a second lock on top of
  `requireAdmin`. Dropping them is a separate decision once sign-in has been used for a while. (proposed)
- Login rate limit (decided 2026-10-29): per username, in memory, so it works behind a reverse proxy (per-IP would
  see only the proxy). After 10 consecutive failures the username answers 429 `too_many_attempts` with
  `Retry-After`, starting at 1 minute and doubling to a cap of 15; a success resets it. It applies to unknown
  usernames too, so existence is not revealed. A failed login also takes the same time for an unknown user as for
  a wrong password (verify against a dummy hash). Someone hammering a username can briefly lock that user out;
  accepted for a home server.
- First-run setup is code-only (decided 2026-10-29): no first-visitor-wins and no setup link. KOW provides the
  setup page.
- Roles (decided 2026-10-29): a user has any number of roles. Libraries list the roles allowed to see them, and a
  user can also be granted a single library directly. Access is the union: admin, or any of the user's roles on
  the library, or a direct grant. Default deny: a new user, role or library sees nothing until assigned. There
  are no deny rules; to withhold a library, do not give that user the role that carries it (for example a
  `family` role on the home-videos library, kept off users who only have `normal`).
- Images (`/images/*`) require sign-in like the API. Session lookups are cached in memory for at most 30 seconds so
  a grid of posters does not hit the database for every image.
- Spec first in each task, `x-status: proposed` until served, as in 10.10. The integrator bumps `info.version` and
  `SpecVersion` at merge after re-reading the spec.
- Phase 11's mock serves every new route from fixtures (fixed token, no real check); the mock contract test turns
  red otherwise.
- New env settings (`MOSS_SESSION_TTL`, `MOSS_SESSION_MAX_AGE`, `MOSS_COOKIE_SECURE`) get read-only rows in the settings registry.
- Out of scope: vod's own authorizer (the signed link is only issued after the access check), OIDC, TV pairing,
  tag-based permissions, separate profiles.

Order is strictly sequential: tasks share the spec, the server wiring and the route snapshot.

### 12.1 Users, credentials and auth sessions: store

Packages: `internal/accounts/users` (model, store, service). Migration `0005_accounts.sql` (next free after
0004), portable SQLite/Postgres:

- `users(id TEXT PK, username TEXT NOT NULL UNIQUE, display_name TEXT NOT NULL, is_admin BOOLEAN NOT NULL DEFAULT
  FALSE, disabled BOOLEAN NOT NULL DEFAULT FALSE, created_at BIGINT NOT NULL, updated_at BIGINT NOT NULL)`
- `credentials(user_id TEXT PK, password_hash TEXT NOT NULL, updated_at BIGINT NOT NULL)`
- `auth_sessions(id TEXT PK, user_id TEXT NOT NULL, token_hash TEXT NOT NULL UNIQUE, created_at BIGINT NOT NULL,
  last_seen_at BIGINT NOT NULL, expires_at BIGINT NOT NULL, revoked_at BIGINT)` plus an index on `user_id`.

Service: create user (validates the rules above, hashes the password), get by id and by username, list, set
password, set admin, disable and enable, count users, create/lookup/revoke/revoke-all-for-user auth sessions.
`Verify` compares in constant time and runs a dummy hash when the user does not exist. No HTTP in this task.
Tests: store tests on `:memory:` SQLite via the `store_contract_test.go` pattern and, where the Postgres contract
tests apply, the same cases there; rule validation; wrong, right and unknown-user verification; token stored only
as a hash. Adds `golang.org/x/crypto`: say so in the report.

### 12.2 Login, logout, me and identity context (after 12.1)

Package `internal/accounts/auth` (`http.go` with `Routes(api.Router)`, service, middleware). Move the request
identity to `internal/platform/identity` (`WithUser`, `UserFrom`) so `playback.UserID` can read it; keep the
`playback.UserID` signature and its `local` fallback for now (12.5 removes it).

- Middleware `Authenticate`: resolves the bearer token or the cookie to an enabled user and puts it in the
  context. Unknown, expired, revoked or disabled gives no identity (the caller decides; 12.4 enforces). Updates
  `last_seen_at` at most once a minute per session. Sliding renewal: when less than half of `MOSS_SESSION_TTL`
  remains, set `expires_at` to now + TTL, never past `created_at + MOSS_SESSION_MAX_AGE`, and re-send the
  cookie with the new expiry (bearer clients need nothing).
- `POST /api/v1/auth/login` `{username, password}` returns 200 `{token, expires_at, user}` and sets the cookie.
  Any failure, including a disabled user, is 401 `invalid_credentials` with one message.
- `POST /api/v1/auth/logout` returns 204, revokes the presented session, clears the cookie.
- `GET /api/v1/auth/me` returns the current user (`id`, `username`, `display_name`, `is_admin`); 401
  `unauthenticated` without a session. New stable codes: `invalid_credentials`, `unauthenticated`.
- Spec: routes, `User` and `LoginResponse` schemas, security schemes `bearerAuth` and `cookieAuth`. The global
  `security` requirement is added in 12.4, not here.
- Rate limit (see the decision above): `internal/accounts/auth` keeps a small in-memory limiter per lowercased
  username; 429 `too_many_attempts` (new stable code) with `Retry-After` in seconds; the wait applies even to a
  correct password; state is lost on restart. Spec: the 429 response on login.
- Mock serves the three routes. Tests: login ok, wrong password, unknown user and disabled user answer
  identically; logout revokes; expired and revoked rejected; activity renews a session past half its TTL but never beyond the
  max age; cookie and bearer both work; the raw token is never
  in the database; 10 failures then 429 with a growing `Retry-After` (inject a fake clock), a success resets,
  unknown usernames are limited too; route snapshot updated.

### 12.3 First-run setup (after 12.2)

When `users` is empty at startup, moss logs a one-time setup code (random, held in memory only, new on every
restart while still empty). `MOSS_SETUP_CODE` presets it (for example in Docker config); it is a secret, so the
settings registry row never returns its value. When users exist, nothing is logged. There is no setup link:
moss serves JSON only and KOW builds the setup page (the integrator tells the user so it is added to KOW's
requests).

- `GET /api/v1/auth/setup` returns `{needs_setup: bool}`; open.
- `POST /api/v1/auth/setup` `{setup_code, username, display_name, password}` creates the first admin and returns
  the same body as login (token, cookie). Wrong code: 403 `invalid_setup_code`. Users already exist: 409
  `already_set_up`. Not loopback-only: the code is the guard, so a remote first run works.
- README: a "Signing in" section (first run, bearer vs cookie, reverse proxy with TLS for non-loopback use,
  `MOSS_SESSION_TTL`, `MOSS_COOKIE_SECURE`).
- Mock serves both routes. Tests: setup once; a second attempt is 409; wrong code is 403 and creates nothing; the
  code never appears in a response; no code logged when users exist; race of two concurrent setups creates one
  admin.

### 12.4 Protect the API (after 12.3)

In `internal/server` (features do not change): every `/api/v1/*` route and every `/images/*` route requires an
authenticated, enabled user (401 `unauthenticated`). Public: `/healthz`, `/metrics` (keeps its `adminToken`),
`/video/*` (the signed link stays its only authority), `POST /api/v1/auth/login` and both `/api/v1/auth/setup`
routes. `requireAdmin` now checks `is_admin` and answers 403 `forbidden` (new stable code) otherwise; admin
routes keep their loopback gates.

- Spec: global `security` (`bearerAuth` or `cookieAuth`), `security: []` on the public operations, `Unauthorized`
  and `Forbidden` responses. The spec test checks that the public list in the spec matches the server's list.
- Tests: a table test over the full route list (from the route snapshot) proving every non-public route answers
  401 without credentials, and every `admin` route answers 403 for a non-admin and works for an admin; `/video`
  with a valid link still plays without a session; unknown `/api/` paths still answer JSON 404 (401 first is
  acceptable, state which).
- Session lookups on the middleware path are cached in memory for at most 30 seconds (keyed by token hash); a
  logout, disable or password change evicts the entry at once, so revocation is immediate on this instance.
- Check the mock and the KOW-facing spec text: the mock stays unauthenticated by design.

### 12.5 Per-user progress, playback and streams (after 12.4)

Remove the `local` fallback and `playback.LocalUser`: `playback.UserID` returns the authenticated id (the
middleware guarantees one on every route that uses it). Progress, continue-watching, playback start and the
playback session registry then use the real user id; `GET /api/v1/admin/streams` and the dashboard `streams`
section take `user.name` from the user's `display_name` (the registry stores the id; a lookup fills the name, and
a deleted or unknown id shows the id). Existing `watch_progress` rows for `local` stay orphaned; that is fine
while kownip has no prod.

Tests: two users have independent progress and continue-watching; the playback session records the caller;
streams show display names; a non-admin cannot read streams. Update the spec text that says the user is `local`
for everyone (and remove the "until auth" note on `client`; `client.address` stays deferred and admin-only).

### 12.6 User admin endpoints and password change (after 12.5)

All admin routes below are tagged `admin` and need `is_admin`:

- `GET /api/v1/admin/users` (cursor pagination), `POST /api/v1/admin/users` `{username, display_name, password,
  is_admin}`, `GET /api/v1/admin/users/{id}`, `PATCH /api/v1/admin/users/{id}` (`display_name`, `is_admin`,
  `disabled`, `password` to reset). Disabling a user or resetting a password revokes all of that user's
  sessions.
- Refuses to leave zero enabled admins (demote, disable): 409 `last_admin`. Duplicate username: 409
  `username_taken`. Bad username or password: 400 `invalid_user` with details naming the field.
- Self-service `POST /api/v1/auth/password` `{current_password, new_password}`: 204, wrong current password is
  401 `invalid_credentials`, revokes the user's other sessions and keeps the current one.
- Mock serves all of them. Tests: last-admin guard (including self-demotion), sessions revoked on disable and on
  reset, duplicate username, rule validation, a non-admin gets 403 `forbidden`, password hash never serialized.

### 12.7 Roles and access grants: store and admin endpoints (after 12.6)

Migration `0006_access.sql`, portable SQLite/Postgres:

- `roles(id TEXT PK, name TEXT NOT NULL UNIQUE, created_at BIGINT NOT NULL)`
- `user_roles(user_id TEXT NOT NULL, role_id TEXT NOT NULL, PRIMARY KEY (user_id, role_id))`
- `access_grants(principal_type TEXT NOT NULL CHECK (principal_type IN ('role','user')), principal_id TEXT NOT
  NULL, scope_type TEXT NOT NULL CHECK (scope_type IN ('library')), scope_id TEXT NOT NULL, created_at BIGINT NOT
  NULL, PRIMARY KEY (principal_type, principal_id, scope_type, scope_id))`. A `role` row says "this role may see
  this library"; a `user` row is a direct grant to one user.

Package `internal/accounts/access` (store, service, `Allowed(ctx, userID, libraryID)`, `Libraries(ctx, userID)`).
A user may see a library if they are an admin, or any of their roles has a grant on it, or they have a direct
grant. Default deny. No enforcement in this task. Role names: 1-32 characters, same character set as usernames;
no role is built in (admins do not need one).

All admin routes (`admin` tag, need `is_admin`):

- `GET/POST /api/v1/admin/roles`, `PATCH/DELETE /api/v1/admin/roles/{id}` (rename; delete removes its
  memberships and grants). Duplicate name: 409 `role_name_taken`.
- `GET/PUT /api/v1/admin/users/{id}/roles` returns/replaces `{role_ids: []}`.
- `GET/PUT /api/v1/admin/libraries/{id}/access` returns/replaces `{role_ids: [], user_ids: []}`, the roles and
  users granted this library. Unknown role, user or library: 404 `not_found`, nothing changes.
- Deleting a library also removes its grants in the same transaction (add `access_grants` to the library delete,
  task 3.1's code in `internal/catalog`; stay within that one function and say so in the report). Deleting a role
  removes its `user_roles` and `access_grants` rows; there is no user delete yet (backlog).
- Mock serves all of them. Tests: replace semantics, unknown ids, admin implicit access, union of two roles, a
  user with no roles and no grants sees nothing, direct grant adds access beyond roles, library delete removes
  grants, role delete cleans up.

### 12.8 Enforce access (after 12.7)

A non-admin sees only libraries `access.Allowed` says yes to; everything else behaves as if it does not exist
(404 `not_found`, never 403). Each consumer defines a small interface for the check (features do not import
`accounts/access`; `internal/app` wires it). Cover:

- library list and `GET /api/v1/libraries/{id}`, and the write routes (scan, metadata refresh, PATCH, DELETE are
  `admin`-gated already; confirm)
- `GET /api/v1/libraries/{id}/titles` including the `q` search filter, movie, series, season and episode
  detail, and the `/images/*` routes of items in an ungranted library
- `POST /api/v1/items/{id}/playback` (check before any link is issued), progress GET/PUT/DELETE, and
  `GET /api/v1/continue-watching` (filter out entries from ungranted libraries)
- `/api/v1/activity` and jobs: admin-only already or library-scoped? State what each does and test it.

Tests: for a user with no roles or grants, every route above answers 404 (a table over the route list); a role
grant or a direct grant makes the library visible and playable; removing it hides it again; a user with two roles
sees the union; admin sees everything; continue-watching omits libraries the user lost; no existence leak (same 404 body for missing and ungranted ids). Mock serves the same filtering for its
fixture user.

## Phase 14: title tags and hubs (planning, requested 2026-11-02)

Why: the client Home design (kow `design/home` prototypes) wants a small fixed nav (Home, Search, Libraries,
Watch Party) plus user-pinned hubs such as Anime, Asian dramas, Children's cartoons or Vietnamese dramas. A pinned
hub is a saved filter over tags. Folders (one library per kind) were rejected as too constraining: a title can
belong to several groups at once. Libraries stay a storage concept; tags are the browse concept.

Idea to validate: the scanner/metadata refresh turns the provider's metadata into tags on the title itself, and a
title carries many tags. Home videos and other personal media must work with no provider (tags come from the
library or are set by hand).

### 14.1 Research (first; no code)

Find out what the metadata providers actually return, before choosing a tag model. moss already stores TMDB
`genres` and `keywords` (see `docs/search.md`); check what is already fetched and what is dropped.

- TMDB (movie and TV): genres, keywords, origin country, original language, content rating/certification,
  networks and production companies, anything else tag-like.
- TVDB: genres, content ratings, original language and country, series status, lists or tags if any; auth and
  licensing terms.
- AniList: genres, the tag list (with relevance rank and category such as theme, setting, demographic),
  format, source, country of origin, adult flag; rate limits and terms.
- For each: which fields are stable enough to key on, how fields map across providers (the same title from two
  providers), cost of the extra calls, and whether TVDB and AniList are worth adding at all (moss is TMDB-only today).
- Verify against the live APIs or recorded fixtures, as V.1 did for TMDB; do not rely on memory.

Deliverable: a short note in `docs/` with a field table per provider and a recommendation. Then decide: tag
namespace and storage (for example `genre:`, `lang:`, `country:`, `rating:`, `theme:`, plus a source per tag),
how users and admins add or merge tags, the browse/filter API (`tags` filter on browse and search, tag list
endpoint), and how tags relate to the backlog item "tag-based permissions" (`scope_type='tag'`), which stays
out of scope.

### 14.2 Hubs (planning; needs 14.1 for the tag filter)

The client nav is Home, Libraries, Search, Watch party plus the user's pinned hubs (kow `design/home`). A hub is a
pinned page filled by filters (a kind plus tags). Naming settled 2026-11-02 (see kow `GLOSSARY.md`): **hub** = the saved page, **filters** =
its rules, **collection** = a hand-picked ordered row of titles (a separate, later feature; do not reuse the hub
shape for it), tags stay out of the viewer's UI. A hub is per-user data that must follow the person across web, mobile and TV, so it lives in moss, not in browser storage.

Shape (to confirm): `id`, `name`, `kind` (movie, series or any), `tags` (all must match; later any-of and
exclude), `library_ids` (optional), `sort`, `icon`, `pinned`, `position`. Endpoints: list, create, update (rename,
re-tag, pin, reorder), delete, and `GET` a hub's titles (the same filter, paged, access-filtered like browse).
Seed new users with Movies and TV shows pinned (kind-only hubs, no tags needed) so the nav works before tags
exist. The client also needs title counts per hub and the tag list for the picker. Admin-suggested default hubs
are optional and out of scope for the first pass. Access rules apply: a hub never reveals titles from libraries
the user cannot see.

Library flag the nav also needs: `personal` on a library (home videos), so clients can keep it out of the
entertainment shelves and show it under a separate "Personal" heading, plus a per-library "new since last visit" count.

### 14.3 Pinned libraries (planning)

The client nav has a **Browse** menu that lists only the libraries the user pinned, with "Show all" for the rest and
a pin toggle on every row. Pins are per user (they follow the person across web, mobile and TV), so moss stores
them: a (user, library) pin with a `position`. Endpoints: list the caller's pins (or add `pinned` and `position` to
the caller's library list), pin, unpin, reorder. Rules: a pin on a library the user cannot see is not returned and
cannot be created (same 404 as everywhere, Phase 12.8); losing library access drops the pin from responses; new
users start with every non-personal library pinned, up to a small cap, personal libraries unpinned; deleting a
library deletes its pins. The glossary (kow `GLOSSARY.md`) fixes the words: Browse, pinned library, hub, filter.

### 14.4 Collections (planning)

A collection is a named, hand-picked, **ordered** group of titles (movies and series), for example "IMDb's top shows".
It shows on the client Home as a horizontally scrolling row. It is not rule-based; that is a hub (14.2), and the two
must not share a shape.

- Admin-specced: only admins create, rename, reorder, edit or delete collections (Phase 12 admin gate). Viewers only
  read. Names are free text.
- Personalised Home: not every user sees every collection, and the Home of one user need not match another's.
  Each collection has an audience (everyone, or chosen users/groups) and a position per audience; the Home
  endpoint returns, for the caller, the collections that audience covers, in order. Decide the audience model
  (per user, per group, or both) before building; per-user hiding by the viewer is a later option.
- Shape: id, name, optional description, audience, position, ordered item list (title ids with position),
  updated_at. Endpoints: admin CRUD, set items (replace whole list), reorder collections; viewer: the caller's
  collections with items already filtered by library access (Phase 12.8 rules, a title the user cannot see is
  omitted, not an error) and by existence.
- Items that disappear (title deleted, library offline) are dropped from the viewer response; the admin response
  still lists them marked missing so the curator can fix the row.
- Empty (after filtering) collections are not returned to viewers.
- The Home row shows at most a client-side `max_horizontal_display_count` titles, then ends in a "Browse all from X" card (no always-visible "See all"). So the Home endpoint may return only the first N items per collection plus the total count, and a separate call pages through the full collection. Decide N server-side or client-side when building.

### 14.5 Online metadata search (planning)

The client's "Search online" line item (end of the Titles section in search, when no exact match exists) opens a
proper search page with advanced options. That page is the only place the client asks moss to query the metadata
servers (TMDB, TVDB, AniList) live; all other search is local over what moss already holds. Needs one endpoint
taking a query plus filters (kind, year, language, provider) and returning candidates with enough data to show a poster,
year, kind and a request action; results that already exist locally are marked as such. Rate limits, caching and
which provider answers which kind come from the 14.1 research. Details to be written with that page's design.

Later tasks (14.6+) are written after the research note.

## Verification debt

- vod has no tags; `go.mod` uses `replace ... => ../vod`.

## Backlog (decided, do not build)

- Accounts beyond Phase 12: OIDC (`identities`), TV pairing code, deleting users (one transaction: user,
  credentials, sessions, roles, grants, watch progress), dropping the loopback gates, separate profiles under one
  account, cluster join and a first-run page that offers it. Local passwords, sessions, first-run setup, multiple
  admins, the login rate limit, roles and library access are Phase 12 (decided 2026-10-29). The vod Authorizer
  stays with vod.
- Tag-based permissions (`scope_type='tag'`).
- Radarr-style configurable naming formats (parser stays behind its function seam).
- Automatic metadata refresh after a scan (leave the seam in `app`, keep it disabled).
- Shared typed job-manager wrapper once a third job kind exists.
- Web UI polish (recorded 2026-10-22; keep out of the first UI pass): player preload on detail open, gated on
  intent and `navigator.connection` (Save-Data/effectiveType) — direct-play `preload` now, HLS head-buffer once
  transcode exists; hover/viewport prefetch of the next page through the data layer; passive bandwidth inference
  from playback telemetry (persisted estimates, no active probes) for quality/transcode defaults once vod transcode (B6) exists.
  Transcode pre-negotiation waits on B6.
- Automatic transcode quality (`quality: auto`): choose the preset from measured bandwidth (passive inference
  from playback telemetry, see the web UI polish item) and the client's display size..
- Hardware-accelerated transcode (VideoToolbox, VAAPI, NVENC): a vod capability; moss only sees it through
  the capability matrix. A priority once software transcode works.
- vod-dependent: transcode (B6), thumbnails (B5), subtitle extraction (B4), chapters/tags/attachments (B1).

## Decisions

Decided 2026-10-29, all matching what shipped:

- Transcode tries `hls+fmp4` first and falls back to `hls+mpegts` (`transcodeOrder` in `internal/playback/selection`).
- moss counts viewers for the admission cap (`MOSS_TRANSCODE_MAX_STREAMS`, `MOSS_TRANSCODE_MAX_CONCURRENT`), on top
  of vod's own ffmpeg cap.
- Playback links are not refreshable: the TTL stays 6h (`MOSS_PLAYBACK_LINK_TTL`) and a client that needs a new
  link starts playback again.
- Playback session idle 30 s and drop 5 min stay (`MOSS_SESSION_IDLE`, `MOSS_SESSION_DROP`). Job concurrency is
  per kind with no job timeout (`MOSS_JOB_CONCURRENCY`).
- Directory browsing (10.9): the whole filesystem, no allowlist (in Docker the mounts are the allowlist);
  loopback-only until auth.

No open questions remain.
