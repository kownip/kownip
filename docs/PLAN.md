# moss work plan

Written 2026-10-22. Each task is a brief a subagent can pick up on its own. Read "Ground rules" first.
Priority (firm): core logic (libraries, items, metadata, scan, storage, playback) before anything
account-shaped. Users, auth, sessions, OIDC and access grants are backlog; leave seams only.

## Tasks

Tick a box when the task is merged. Each id links to its brief below.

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
- [ ] 5.1 Web UI (decided: React SPA; start only on go-ahead)
- [ ] 6.1 Hooks consumer
- [ ] 6.2 `Invalidate` on change
- [ ] 6.3 Postgres contract tests
- [ ] 6.4 Metrics (only if wanted)
- [ ] V.1 Verify TMDB fixtures against the live API

## Where things stand

Done and committed: config, SQLite/Postgres layer + migration `0001_init.sql`, `storage/local` Source,
scanner (movies) with rescan/soft-delete/purge, generic job runner (`platform/jobs`), TMDB metadata
service with manual refresh, `app` composition root, real vod engine wired in, HTTP server with
libraries, scan, metadata refresh, jobs, movie browse (`GET /api/v1/libraries/{id}/movies`), movie
detail (`GET /api/v1/movies/{id}`, files and tracks), artwork (`GET /images/movies/{id}/{poster|backdrop}`),
and `/video/` mounted to vod with no Authorizer.

Uncommitted: a malformed-query-string fix in `internal/catalog/browse/http.go` + test (done, review and commit: task 0.1).

Not built: playback start and signed links, watch progress, DELETE library, periodic rescans,
shows (series/seasons/episodes), web UI, activity hooks, accounts.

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

## Phase 0: housekeeping

**0.1 Commit the browse fix.** Review `git diff` (`parseQuery` instead of `URL.Query()` so a malformed query
string is a 400 `invalid_query_string`), run tests, commit "Reject malformed query strings in movie browse".

**0.2 README/API doc.** After each phase, update README's curl walkthrough. (Integrator, not a subagent.)

## Phase 1: playback (the central endpoint)

Order: 1.1 and 1.2 in parallel, then 1.3, then 1.4 (integrator).

### 1.1 Signed media links: `internal/playback/signedlink`

Goal: issue and verify short-lived HMAC path tokens for `/video/`. Pure package, no HTTP or DB.

- `Signer` built from `config.Config.SigningKey` (`secrets.Secret`; check its API, never log it).
- `Issue(fileID string, ttl time.Duration, now time.Time) string` returns one URL-safe path segment:
  base64url(payload) + MAC, where payload = file id + expiry (unix s) and the MAC is HMAC-SHA256 over the
  payload. No dots or slashes in the segment.
- `Verify(token string, now time.Time) (Claims{FileID string, Expires time.Time}, error)` with distinct
  sentinel errors: `ErrMalformed`, `ErrBadSignature`, `ErrExpired`. Constant-time compare.
- `Middleware(next http.Handler, signer) http.Handler`: for a request path `/<token>/<rest>` (it sits
  behind `http.StripPrefix("/video")`... see 1.4 for the final shape): verify the token, require that the
  file id in `<rest>` (vod paths are `/<hls|hlsfmp4|dash>/<id>/<artifact>`) equals `Claims.FileID`, rewrite
  `r.URL.Path` (and `RawPath`) to `/<rest>`, call next. Failures: 401 for bad/expired token, 403 for id
  mismatch, 404 for a path with no token. Plain-text or empty bodies are fine (vod's media plane is not
  JSON), but do not leak which check failed beyond the status.
- Tests: round trip; tampered payload; tampered MAC; wrong key; expired; not-yet-valid clock edge; id
  mismatch; path rewrite keeps relative manifest URLs working (httptest with a fake next that records the
  rewritten path); fuzz `Verify` for no-panic.
- Done when: package has no imports from other moss feature packages and all tests pass.

### 1.2 Track selection: `internal/playback/selection`

Goal: pure functions turning (MediaInfo, ClientProfile, preferences) into a vod `Target` plus a report.
No HTTP, no DB.

Read first: `../vod/api_types.go` (Target, Verdict, Capabilities, CapabilityEntry, Reason) and
`../vod/docs/api.md`. Do not guess field names.

- `ClientProfile` (JSON-tagged, this is the request shape of 1.3): protocols the client plays
  (`hls`, `dash`), packagers it accepts (`mpegts`, `fmp4`, `webm`), video codecs, audio codecs, optional
  max width/height, optional `subtitle_formats`. Unknown fields are rejected by `api.DecodeJSON`, so keep the
  struct small; additions later are additive.
- `Preferences`: audio language list, subtitle language list, subtitle mode (`off`|`forced`|`on`). Source for
  now: request body; no user store exists.
- `Select(info MediaInfo, caps Capabilities, profile ClientProfile, prefs Preferences, canServe func(MediaInfo, Target) (Verdict, error)) (Selection, error)`
  where `Selection` has the chosen `Target`, chosen track numbers, the `Verdict`, and
  `Unavailable []UnavailableTrack{Type, Number, Reason}` (image-based subtitles are
  `ReasonSubtitleImageBased` and must be listed here, not chosen).
- Rules: audio = first track matching a preferred language, else default flag, else first; subtitle follows
  mode (`forced` picks forced track in audio language); video = first playable video track. Try the client's
  protocol/packager combinations in a stable order and take the first whose `CanServe` verdict is playable;
  if none, return a typed error carrying the per-track reasons (`ErrCannotPlay`). Must not mutate inputs.
- Tests: table over the canned MediaInfo in `../vod/testdata/probe/*.json` (read via a relative path; skip if
  absent) and hand-built MediaInfo: language preference hit/miss, default flag, forced subtitles, image
  subtitle unavailable, HEVC over mpegts rejected, nothing playable.
- Done when: all tests pass; `canServe` is injected so tests use a fake.

### 1.3 Playback endpoint: `internal/playback/start`

Depends on 1.1 and 1.2. Route: `POST /api/v1/items/{id}/playback`.

- `{id}` is a movie id now (episodes in task 4.6). Unknown id: 404 `not_found`.
- Body: `{"profile": ClientProfile, "preferences": Preferences, "file_id": "optional"}`. `file_id` picks an
  edition; default is the first non-removed file with a successful probe (decide deterministically: prefer
  the file whose `edition` is empty, then lowest `rel_path`; document in a comment).
- Flow: load movie, load files via `Store.ListMovieFiles` (verify it excludes `removed_at != NULL`; if it
  does not, filter), parse the stored `media_info` JSON, call `selection.Select` with `engine.Capabilities()`
  and `engine.CanServe`, call `engine.Location(fileID, target)`, sign with `signedlink.Issue`, build
  `/video/<token>/<location>`.
- Response: `{"url", "expires_at", "file_id", "protocol", "packager", "tracks": {"video":[…],"audio":[…],"subtitle":[…]} (chosen), "unavailable": [...], "resume_position_ms": null until Phase 2}`.
- Errors: no playable file 409 `no_playable_file`; `ErrCannotPlay` 422 `cannot_play` with `details` per-track
  reasons; unprobed file 409 `not_probed`; engine ErrNotFound -> 404. Never retry-loop hints: cannot_play is final.
- Dependencies via small consumer-defined interfaces (movie+files lookup, engine subset, signer). Package
  must not import `catalog/browse` or `catalog/scan`.
- Tests: handler tests with a fake engine and fake store (happy path, edition via `file_id`, removed file
  skipped, unprobed, cannot play, malformed body, unknown field, oversize body).

### 1.4 Wire-up and end-to-end (integrator)

- `app`: build the `signedlink.Signer` from `cfg.SigningKey`; add a `PlaybackLinkTTL` config
  (`MOSS_PLAYBACK_LINK_TTL`, default 6h; a link must outlive a whole viewing session because segments are
  fetched with the same path token).
- `server`: `mux.Handle("/video/", http.StripPrefix("/video", signedlink.Middleware(a.Engine.Handler(), signer)))`
  (check ordering: the middleware sees `/<token>/<hls…>/<id>/…`). Register 1.3's routes. Update the route
  snapshot test. `/video/` without a valid token must now fail.
- Extend `internal/app/contract_test.go`: scan corpus -> `POST playback` -> fetch master manifest through the
  signed URL -> fetch first segment -> 200; tampered token -> 401; expired -> 401; token for file A on file B -> 403.
- Update `docs/` and README (the "no authentication" warning stays: signed links are not auth).

## Phase 2: watch progress (migration 0002)

**2.1 Store + endpoints: `internal/playback/progress`.**

- Migration `0002_watch_progress.sql`: `watch_progress(user_id TEXT NOT NULL DEFAULT 'local', owner_kind, owner_id,
  video_file_id, position_ms, duration_ms, watched BOOLEAN, updated_at, PRIMARY KEY (user_id, owner_kind, owner_id))`
  plus an index on `(user_id, updated_at DESC)`. `user_id` is the seam for accounts; every query takes it from a
  `UserID(ctx)` helper that returns `"local"` until accounts exist (put the helper in `internal/playback`, not
  accounts).
- Routes: `PUT /api/v1/items/{id}/progress` (body `{"position_ms","duration_ms","file_id"}`, idempotent heartbeat;
  marks `watched` at >= 90% or when explicitly sent), `DELETE /api/v1/items/{id}/progress` (mark unwatched),
  `GET /api/v1/continue-watching?limit=` (in-progress, newest first, not watched, with the movie summary).
- Validate: position within `[0, duration]`, ids exist, body size limit.
- Wire 1.3's `resume_position_ms`: a consumer-defined interface in `start`, implemented by `progress`.
- Tests: store tests, handler tests, 90% rule, upsert, ordering, deleted file does not break listing.

## Phase 3: library operations (parallel with phases 1-2)

**3.1 DELETE library** (`internal/catalog/libraries`, `internal/catalog`): `DELETE /api/v1/libraries/{id}` ->
204. Refuse (409 `scan_running`) while a scan or refresh job for it runs; call `engine.Invalidate` for every
file id first; delete in one transaction (movies, external_ids, images rows with `owner_id` in the library's
movies, video_files, tracks via cascade, provider data via cascade, library); remove downloaded image files
after commit. Requires `libraries` to take a small interface for "is a job running" and "invalidate", wired
in `app`. Tests: cascade completeness (no orphan `external_ids`/`images`/`video_files`), running-job refusal, 404.

**3.2 Periodic rescans** (`internal/catalog/scan`, `app`): honor `libraries.scan_interval_s`. A scheduler
goroutine owned by `app` (start in `New`, stop in `Close`) ticks, finds libraries due (`last_scan_at +
interval <= now`), starts a scan through `scan.Manager` (which already enforces one per library). Lift the
`scan_interval_s must be 0` validation to `>= 0 and (== 0 or >= 60)`. Allow `PATCH /api/v1/libraries/{id}`
for `name` and `scan_interval_s` only. Must not auto-chain metadata refresh. Tests with an injected clock.

## Phase 4: shows (migration 0003)

Large; do 4.1 first and serially, then 4.2-4.4 in parallel, then 4.5, 4.6.

**4.1 Schema + catalog store.** Migration `0003_shows.sql`: `series`, `seasons` (series_id, number),
`episodes` (season_id, series_id, number, absolute_number nullable, title, overview, air_date, runtime_s,
`added_at`, `updated_at`), mirroring the movie columns that apply (match_status, locked_fields,
metadata_updated_at), plus `series_provider_data`. `video_files.owner_kind` already allows `episode`;
`external_ids` and `images` already allow all four kinds. Store methods in `internal/catalog` mirroring the movie
ones (create/upsert, get, list with cursor, files for episode). Tests via the store contract pattern.

**4.2 Filename parser** (`internal/catalog/scan/parse*.go`, behind the existing parse function seam): `Show Name
(Year)/Season 01/Show Name - S01E02 - Title.ext`, `1x02`, scene `Show.Name.S01E02.`, multi-episode
`S01E01E02` / `S01E01-E02` (one file, several episodes: decide how the schema represents this and write it
down before coding; ask the integrator if `video_files.owner_id` single-owner is a blocker). Table tests.

**4.3 Scanner for shows** (`internal/catalog/scan`): library kind `shows`; same rescan/soft-delete semantics
as movies; lift the `kind` validation in `libraries` to allow `shows`.

**4.4 TMDB TV provider** (`internal/catalog/metadata`, `.../tmdb`): `SeriesInfo`/`SeasonInfo`/`EpisodeInfo`
beside `MovieInfo`, TMDB `search/tv`, `tv/{id}`, `tv/{id}/season/{n}`; conservative matching and locked
fields as for movies; images (poster/backdrop for series and season, thumb for episode). Fixtures are
hand-written, so mark them as unverified (see "Verification debt").

**4.5 Browse** (`internal/catalog/browse`): `GET /api/v1/libraries/{id}/series`, `GET /api/v1/series/{id}`
(seasons), `GET /api/v1/series/{id}/seasons/{n}/episodes` or `GET /api/v1/seasons/{id}/episodes`,
`GET /api/v1/episodes/{id}`; images routes for series/season/episode.

**4.6 Playback + progress for episodes.** `items/{id}` resolves movie or episode (consumer interface
returns `owner_kind`); progress and continue-watching include episodes; "next episode" in the playback
response.

## Phase 5: web UI (decided 2026-10-22; not started — build only on explicit go-ahead)

Decision: React SPA, embedded build (Node toolchain in `web/`) served under `/assets` with an index.html
fallback for GETs outside the reserved prefixes; single-binary deployment unchanged. Rationale: client-side
state again — persistent player across navigation, playback preload (gated on intent/connection signals),
pagination prefetch (data layer), bandwidth inference from playback telemetry instead of active probing.
Reserved-prefix collision test is mandatory when Phase 5 starts.

## Phase 6: hardening and operations

- **6.1 Hooks consumer:** vod `Hooks.OnRequest/OnLoad` push to a buffered channel; a goroutine in `app`
  logs a rate-limited activity line and keeps an in-memory recent-activity ring exposed at
  `GET /api/v1/activity` (never block the hook; drop on a full channel and count drops).
- **6.2 `Invalidate` on change:** verify that a changed/replaced/removed file calls `engine.Invalidate`
  (scanner does for removal; check the version-change path and add a test).
- **6.3 Postgres:** run the store contract tests against Postgres (docker, skipped without
  `MOSS_TEST_POSTGRES_DSN`); fix portability bugs found.
- **6.4 Metrics:** `/metrics` (Prometheus) for job durations, scan counts, request counts. Only if wanted.

## Verification debt

- TMDB fixtures in `internal/catalog/metadata/tmdb/testdata` were written from memory. Run the skipped live
  test with `MOSS_TEST_TMDB_KEY` and diff real responses against the fixtures.
- vod has no tags; `go.mod` uses `replace ... => ../vod`.
- Shows metadata refresh over HTTP: `Manager.StartSeries` exists (4.4) but the refresh route still returns
  `400 unsupported_library` for shows libraries. Wire it and update that server test.

## Backlog (decided, do not build)

- Accounts: `users`, `credentials`, `identities`, opaque revocable sessions (bearer for native, HttpOnly cookie
  for web, one middleware), first-run admin setup, multiple admins, OIDC, TV pairing code. Access grants
  `(user, scope_type, scope_id)` with `scope_type=library` only; owned by `accounts/access`; enforced in
  browse/search filters, detail, playback start (404 not 403), progress, and the vod Authorizer.
- Tag-based permissions (`scope_type='tag'`).
- Radarr-style configurable naming formats (parser stays behind its function seam).
- Automatic metadata refresh after a scan (leave the seam in `app`, keep it disabled).
- Shared typed job-manager wrapper once a third job kind exists (3.2 does not add one; 6.x might).
- vod-dependent: transcode, thumbnails (B5), subtitle extraction (B4), chapters/tags/attachments (B1).

## Open questions for the user

1. Playback link TTL default (6h proposed) and whether links should be refreshable.
2. `user_id = 'local'` seam in `watch_progress` (proposed) vs adding the column with accounts.
3. Multi-episode files: one file, several episodes (representation).
4. ~~Web UI approach (SPA vs server-rendered).~~ Answered 2026-10-22: React SPA, embedded under `/assets` + fallback (see Phase 5 header).
5. Is `/metrics` wanted?
