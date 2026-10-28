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
- [ ] 5.1 Web UI (deferred, not scheduled; see Phase 5)
- [x] 6.1 Hooks consumer
- [x] 6.2 `Invalidate` on change
- [x] 6.3 Postgres contract tests
- [x] 6.4 Metrics (only if wanted)
- [ ] 7.1 PGS subtitles for client-side rendering (blocked on a vod route; see Phase 7)
- [x] 8.0 Wire the vod transcode engine (vod B6 merged 2026-10-27; see Phase 8)
- [x] 8.1 Transcode in the playback request (after 8.0)
- [x] 8.2 Transcode admission limit and metrics (after 8.1)
- [x] 8.3 Subtitle burn-in (after 8.1; PGS)
- [x] 9.1 Per-job log ring and polling endpoint (see Phase 9)
- [ ] V.1 Verify TMDB fixtures against the live API

## Where things stand

Phases 0-4 are merged on `main`: config, SQLite/Postgres layer (migrations 0001-0003), local storage,
scanner for movies and shows (rescan, soft-delete, purge, periodic scans), job runner, TMDB metadata for
movies and series, `app` composition root, real vod engine, and an HTTP server with libraries (create,
patch, delete), scan, jobs, movie and show browse, artwork, signed playback links, the playback endpoint
(movies and episodes, with next episode), watch progress, continue-watching, and `/video/` behind signed
links (no authentication).

Not built: web UI (deferred), accounts, transcode (vod's side, backlog B6, is merged for HLS with MPEG-TS or
fMP4; moss's side is Phase 8).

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
`S01E01E02` / `S01E01-E02` (one file, several episodes: decided, one `video_files` row with `owner_id` = the first
episode; the parser returns an ordered list of episode refs). Table tests.

**4.3 Scanner for shows** (`internal/catalog/scan`): library kind `shows`; same rescan/soft-delete semantics
as movies; lift the `kind` validation in `libraries` to allow `shows`.

**4.4 TMDB TV provider** (`internal/catalog/metadata`, `.../tmdb`): `SeriesInfo`/`SeasonInfo`/`EpisodeInfo`
beside `MovieInfo`, TMDB `search/tv`, `tv/{id}`, `tv/{id}/season/{n}`; conservative matching and locked
fields as for movies; images (poster/backdrop for series and season, thumb for episode). Fixtures are
hand-written, so mark them as unverified (see "Verification debt").

**4.5 Browse** (`internal/catalog/browse`): `GET /api/v1/libraries/{id}/series`, `GET /api/v1/series/{id}`
(seasons), `GET /api/v1/seasons/{id}/episodes`,
`GET /api/v1/episodes/{id}`; images routes for series/season/episode.

**4.6 Playback + progress for episodes.** `items/{id}` resolves movie or episode (consumer interface
returns `owner_kind`); progress and continue-watching include episodes; "next episode" in the playback
response.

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

## Phase 6: hardening and operations

- **6.1 Hooks consumer:** vod `Hooks.OnRequest/OnLoad` push to a buffered channel; a goroutine in `app`
  logs a rate-limited activity line and keeps an in-memory recent-activity ring exposed at
  `GET /api/v1/activity` (never block the hook; drop on a full channel and count drops).
- **6.2 `Invalidate` on change:** verify that a changed/replaced/removed file calls `engine.Invalidate`
  (scanner does for removal; check the version-change path and add a test).
- **6.3 Postgres:** run the store contract tests against Postgres (docker, skipped without
  `MOSS_TEST_POSTGRES_DSN`); fix portability bugs found.
- **6.4 Metrics:** `/metrics` (Prometheus) for job durations, scan counts, request counts. Only if wanted.

## Phase 7: image-based subtitles (PGS), blocked on vod

Decided 2026-10-23: deliver PGS as the raw stream for a client-side renderer (native players such as mpv,
VLC and ExoPlayer; a browser needs a JS renderer). Burn-in is the later path (see Backlog).

### 7.1 PGS in the playback response

Blocked until vod serves the raw PGS stream (a route like `sub-t<N>.sup`, the image-based counterpart of
the raw ASS route). Today vod lists PGS as `subtitle_image_based` and refuses it. Once it exists:

- `internal/playback/selection`: stop skipping PGS in `chooseSubtitle`; keep other image formats (VobSub)
  in `unavailable` until vod serves them.
- `internal/playback/start`: the `subtitle` object gains `format` (`ass`, `pgs`); the URL is built the same
  way as the ASS one (same token, `sub-t<N>.<ext>` beside the main location). Clients that cannot render
  a format must be able to ignore it, so `subtitle` stays `null` when the chosen track's format is not one
  moss serves.
- Tests: selection prefers a text track over PGS in the same language unless the preferences say otherwise;
  PGS chosen and URL shape; unavailable list unchanged for VobSub.
- Needs from vod: the route, its caps and 404 rules, and the `SubtitleFormat` value for PGS (`pgs`).

## Phase 8: transcode (vod B6 merged 2026-10-27)

Decided 2026-10-23: vod owns the encoder (it runs ffmpeg or equivalent itself); moss decides policy and
never touches an encoder. Software H.264 first; hardware acceleration is a priority but comes later. The user
chooses the quality. Automatic quality is backlog. vod tracks transcode as its backlog B6 (vod B5 is
thumbnails); `Mode "transcode"` is returned by `CanServe` for a `Target` that carries a transcode spec.

What vod provides now (merged to vod `main`, 2026-10-27; see `../vod/docs/library.md` "Transcoding"): an
optional `Transcode` spec on `Target` (output video codec, max height, max bitrate, subtitle track to burn
in), `CanServe` returning `Mode: "transcode"` with per-track reasons, capability entries and a
`Capabilities().Transcode` section (nil when ffmpeg is not configured), `Location` encoding the spec in the
URL tokens (so cache keys and signed links stay consistent), on-demand segments with the playlist listing every
segment up front (a seek starts the encoder at that segment), idle-session teardown, a `Hooks.OnTranscode`
event for each ffmpeg run (start and end), and a cache size cap with eviction. Output is H.264/AAC over HLS,
as MPEG-TS (`hls+mpegts`) or fMP4 (`hls+fmp4`). Not yet: DASH (vod B6d), hardware encoders, HDR sources
(refused), automatic quality. vod's `MaxConcurrent` counts ffmpeg processes, not viewers: viewers of one stream
share a run.

### 8.0 Wire the vod transcode engine

- Config: `MOSS_FFMPEG_PATH` (empty disables transcoding; every playback answer stays remux), a work
  directory, a segment cache size and a maximum number of ffmpeg processes. They map to vod's
  `TranscodeOptions`. vod's init cache reuses the `IndexDB` handle moss already passes, so there is no
  extra database setting.
- Bump the vod dependency to the merged `main`. Do not edit the `replace ... => ../vod` directive to make a
  worktree build.
- Extend `vodengine/stub` to return transcode capability rows and transcode verdicts, so the contract tests
  in `internal/app/contract_test.go` cover them.
- Log the effective settings at startup and fail `New` on a bad ffmpeg, as vod does.
- Tests: transcoding off by default; `Capabilities().Transcode` nil without ffmpeg; the stub and the real
  engine pass the same contract.

### 8.1 Transcode in the playback request

- Request gains `quality`: `original` (default; remux) or a preset (`1080p`, `720p`, `480p`; mapped to a
  height and bitrate cap in one table in `selection`). `auto` is rejected as `invalid_quality` until it
  exists (see Backlog).
- `selection.Select`: try remux first. Use transcode when `quality` is not `original`, or when remux gives no
  playable verdict (for example a video codec the client lacks). Take the mode and per-track reasons from
  vod's `CanServe`; moss knows no codecs. Transcode candidates are the targets in
  `Capabilities().Transcode.Targets` that the client profile allows; with that section nil, selection keeps
  today's behaviour. Build the `TranscodeSpec` from the preset's height and bitrate cap and the client
  profile's maximum width and height.
- Packager order for transcode: undecided (see Open questions). Proposal: `hls+fmp4` first, `hls+mpegts`
  as the fallback for clients that profile only MPEG-TS.
- Response gains `mode` (`remux` | `transcode`) and, for transcode, `transcode_reason` (`codec_unsupported`,
  `quality`, `burn_subtitle`) so a client can show it. `cannot_play` stays final.
- Tests with a fake engine: original stays remux; preset forces transcode; remux impossible falls back;
  unknown quality 400; per-track reasons passed through.

### 8.2 Admission limit and metrics

- Config: maximum concurrent transcodes. Over the cap the endpoint returns a typed error (`transcode_busy`,
  with a retry hint) instead of degrading running streams. The count comes from vod's `Hooks.OnTranscode`
  events (the `start` and `end` of each ffmpeg run). Proposal: moss counts its own playback viewers for the
  cap, because vod's `MaxConcurrent` counts ffmpeg processes and viewers of one stream share a run; vod's
  cap stays as the CPU backstop (a request over it gets a 503, which moss maps to `transcode_busy`).
- `activity` shows transcode sessions; `/metrics` gains active transcodes, rejections and failures.

### 8.3 Subtitle burn-in

Request gains `burn_subtitle: <track number>` (PGS and other image-based tracks; companion to 7.1 for
clients that cannot render PGS). The response points at a transcoded stream with the subtitle in the picture.
A burned-in track cannot be toggled; a client that wants another track sends a new playback request.

## Phase 9: job logs

Added 2026-10-27. Today a job exposes only `state`, timestamps, the latest `progress` snapshot, a final
`result` and an `error` string (`internal/platform/jobs/runner.go`). Nothing records what a job did along the
way, so a long scan or metadata refresh can only be watched through `progress`, and the one `slog` line a
failed job writes goes to the process log, not the API.

### 9.1 Per-job log ring and polling endpoint

- `internal/platform/jobs`: `Func` gains a way to log (for example a `log` callback beside `report`, or a
  logger carried on `ctx`; pick one and keep existing job functions compiling). Each job keeps a bounded
  ring of entries `{seq, time, level, message, fields}`; `seq` is monotonic per job. The cap is a config
  value with a small default (for example 500 entries, oldest dropped, with a dropped count on the job).
  The ring lives and dies with the job's in-memory history (`MaxHistory`).
- `GET /api/v1/jobs/{id}/logs?after=<seq>&limit=<n>`: entries after `seq`, oldest first, plus `next` (the
  last `seq` returned) and `dropped`. Unknown id is the usual 404 `api.Error`. Empty is `[]`, never `null`.
  Added to `api/openapi.yaml` (minor version bump), `docs/api.md`, and the route snapshot test.
- Scan and metadata jobs log meaningful events: file added, changed or removed, probe failure, metadata
  match or miss, and a closing summary. Rate-limit or sample per-file lines on large libraries.
- Tests: ring bound and `dropped`, `after` paging, concurrent writers (race detector), 404, and one scan job
  producing the expected entries.
- Not in 9.1: a stream. SSE (`GET /api/v1/jobs/{id}/logs` with `Accept: text/event-stream`, using the same
  `seq` as `Last-Event-ID`) is 9.2, and only if polling proves too slow for a client.

## Verification debt

- TMDB fixtures in `internal/catalog/metadata/tmdb/testdata` were written from memory. Run the skipped live
  test with `MOSS_TEST_TMDB_KEY` and diff real responses against the fixtures.
- vod has no tags; `go.mod` uses `replace ... => ../vod`.
- Purging a removed movie leaves its `watch_progress` rows behind (episodes are cleaned up). Harmless until
  continue-watching is checked against missing movie ids; decide whether movie purge should match episodes.

## Backlog (decided, do not build)

- Accounts: `users`, `credentials`, `identities`, opaque revocable sessions (bearer for native, HttpOnly cookie
  for web, one middleware), first-run admin setup, multiple admins, OIDC, TV pairing code. Access grants
  `(user, scope_type, scope_id)` with `scope_type=library` only; owned by `accounts/access`; enforced in
  browse/search filters, detail, playback start (404 not 403), progress, and the vod Authorizer.
- Tag-based permissions (`scope_type='tag'`).
- Radarr-style configurable naming formats (parser stays behind its function seam).
- Automatic metadata refresh after a scan (leave the seam in `app`, keep it disabled).
- Shared typed job-manager wrapper once a third job kind exists (3.2 does not add one; 6.x might).
- Web UI polish (recorded 2026-10-22; keep out of the first UI pass): player preload on detail open, gated on
  intent and `navigator.connection` (Save-Data/effectiveType) — direct-play `preload` now, HLS head-buffer once
  transcode exists; hover/viewport prefetch of the next page through the data layer; passive bandwidth inference
  from playback telemetry (persisted estimates, no active probes) for quality/transcode defaults once vod transcode (B6) exists.
  Transcode pre-negotiation waits on B6.
- Automatic transcode quality (`quality: auto`): choose the preset from measured bandwidth (passive inference
  from playback telemetry, see the web UI polish item) and the client's display size. Needs the manual
  presets in 8.1 first.
- Hardware-accelerated transcode (VideoToolbox, VAAPI, NVENC): a vod capability; moss only sees it through
  the capability matrix. A priority once software transcode works.
- Burn-in of image-based subtitles (PGS) via transcode, for clients that cannot render PGS (browsers, most
  TVs); blocked on vod transcode (vod B6). Playback request gains `burn_subtitle: <track number>`; the response points at a
  transcoded stream with the subtitle in the picture (no toggling, costs server CPU). Revisit when vod has transcode.
- vod-dependent: transcode (B6), thumbnails (B5), subtitle extraction (B4), chapters/tags/attachments (B1).

## Open questions for the user

0. Transcode (Phase 8): which packager does selection try first, `hls+fmp4` (proposed) or `hls+mpegts`? And
   does moss count viewers for the admission cap (proposed), or only vod's ffmpeg-process cap?

1. Playback link TTL: 6h default shipped (`MOSS_PLAYBACK_LINK_TTL`). Still open: should links be refreshable?
2. Settled: the `user_id = 'local'` seam in `watch_progress` shipped; accounts add the real column later.
3. Settled: a multi-episode file is one `video_files` row owned by its first episode.
4. Settled: React SPA, but deferred (see Phase 5).
5. Settled: `/metrics` shipped (6.4).
