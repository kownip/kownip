# KOW and the moss API

Status: draft. Nothing here is agreed. It maps the first slice (a read-only
dashboard, see E4 in `DISCUSSION.md`) to the moss API contract.

## Contract

> Update 2026-11-04: the library write scope (request 4 in `MOSS-REQUESTS.md`) is answered
> in the pinned spec: `kind` and `root_path` are immutable (delete and recreate), deleting a
> library removes its catalog rows and downloaded images but never files in the root, a
> second scan or refresh answers 409 `already_running` with the active job in `details`, and
> deleting while a job is active answers 409 `library_busy`. Finished jobs of a deleted
> library may stay in the in-memory history.
>
> `ConfigSetting.advanced` (the basic/advanced split for Settings) is built
> in moss and not yet in the pin (0.31.0); KOW can now drop its own list of basic keys.
> Moss has built everything in requests 1 to 5 and 7 below
> (spec 0.23.0, with `/admin/streams` and `/admin/metrics`) and search (0.27.0). KOW has
> not yet wired disk free, metadata providers, Playing now or the CPU and bandwidth graph. The moss branch
> `feat/kow-requests-batch` (0.28.0) adds user summary fields, playback and server defaults, per-user `playback` preferences (`foreign_only` subtitles, an autoplay field), the public `GET /api/v1/server`, collections, and (branch `feat/rows-24`, 0.29.0) cross-library titles, rows, ETag caching and
> per-user shortcuts. All of it is merged to moss `main` (now 0.31.0), which also adds `/openapi.yaml`, `/openapi.json`,
> `GET /api/v1/series/{id}/progress`, HDR and TrueHD details on tracks, `KOWNIP_SERVER_WEB_DIR` (serves the app at `/app/`),
> `GET /api/v1/admin/fs` and `GET /api/v1/collections`. KOW's pin was refreshed to 0.31.0 on 2026-11-04; typecheck, lint, tests and build pass.
>
> Update 2026-10-28: the pinned spec (`api/moss-openapi.yaml`, see `api/PIN.md`) is
> `info.version` 0.6.0. `GET /api/v1/admin/dashboard` is implemented in moss,
> including the `server` section (version, spec version, uptime, start time) and
> `library_counts` (movies, series, episodes, files, unprobed, unmatched per
> library). `unavailable` can name `libraries` or `library_counts`. KOW renders it
> in one call. The rest of this file was written against 0.1.0 and is not fully
> re-checked.

- Source: `api/openapi.yaml` at the repo root, OpenAPI 3.1, hand-written.
- Version read for this document: `info.version` 0.1.0. Uncommitted in moss at
  the time of writing, and moss has no tags yet, so also record the moss commit
  once it is committed.
- How KOW pins it: see C2 in `DISCUSSION.md` (leaning: a copied file plus a
  recorded version and commit). Not implemented.
- Moss checks the spec against its registered routes in a test, so the spec
  and the handlers cannot drift silently. KOW still reads the spec, never the
  moss code.

## Rules for the first slice

- Write actions are in scope and wired: add a library (`POST /api/v1/libraries`),
  scan and refresh metadata (`POST /api/v1/libraries/{id}/scan`,
  `…/metadata/refresh`), edit (`PATCH /api/v1/libraries/{id}`) and remove
  (`DELETE /api/v1/libraries/{id}`), plus cancelling a job. Add library takes a
  typed absolute path until a moss directory browser (request 8 below) replaces
  the field. Pages still read with `GET` only.
- No auth. Moss has none (every request is the user `local`). Run it on
  localhost or a trusted network only. The `adminToken` and `userToken` schemes
  in the spec are placeholders and nothing enforces them.
- Admin tag. KOW uses operations tagged `admin` (including `admin` plus `user`).
  It does not call operations tagged only `user`.
- Errors: branch on `error.code`, never on `message`. Lists are
  `{"items": [...]}`, never null.
- Jobs and activity are held in memory in moss, so they are empty after a moss
  restart. The screen must not read that as "nothing ever ran".

## Dashboard items

Mark: **spec** (an operation exists today), **proposed** (only in the
`getDashboard` shape, not built), **missing** (neither).

| Item | Source | Mark |
|---|---|---|
| Server health (database reachable) | `GET /healthz` (`status: ok`, or 503 `unhealthy`) | spec |
| Libraries: name, kind, path, scan interval | `GET /api/v1/libraries` | spec |
| Last scan time per library | `Library.last_scan_at` (omitted until a scan finished) | spec |
| Last scan result (added, removed, failed) | `GET /api/v1/libraries/{id}/scan`, one call per library | spec |
| Jobs: running and recent | `GET /api/v1/jobs` | spec |
| Job progress | `Job.progress` (scan phase and counts, metadata done of total) | spec |
| Current activity (vod requests and loads) | `GET /api/v1/activity?limit=` | spec |
| Everything above in one call | `GET /api/v1/admin/dashboard` | spec (implemented, 0.6.0) |
| Library item counts (movies, series, files) | `library_counts` in the dashboard | spec (0.6.0) |
| Resource figures (memory, disk free) | `resources` in the dashboard | spec (0.23.0); KOW not wired |
| Server version, uptime | `server` in the dashboard | spec (0.6.0) |
| Metadata provider state (key set, last error) | `metadata_providers` in the dashboard | spec (0.23.0); KOW not wired |
| Items not yet matched or probed | `library_counts[].unmatched`, `unprobed` | spec (0.6.0) |
| Playing now (who, what, direct play or transcode) | `GET /api/v1/admin/streams` | spec (0.23.0); KOW not wired |
| CPU and bandwidth over time | `GET /api/v1/admin/metrics` | spec (0.23.0); KOW not wired |

`/metrics` is Prometheus text. The names found in moss are
`moss_http_requests_total`, `moss_http_requests_in_flight`,
`moss_http_request_duration_seconds`, `moss_jobs_total`,
`moss_job_duration_seconds` and `moss_scan_files_total`. Parsing text in the
browser is possible but is the wrong tool for a dashboard; prefer a JSON field.

## Requests to moss

1. **Item counts, size, `queued`, phase totals. Done.** `library_counts` in the dashboard
   (0.6.0), then `size_bytes`, `Job.state` `queued` and `phase_done` and `phase_total` on
   progress (0.23.0). `listLibraries` still has no counts.
2. **Version and uptime. Done in 0.6.0** (`server` section of the dashboard).
3. **Resource figures. Done in 0.23.0** (`resources`, listed in `unavailable` when it fails).
4. **Metadata provider state. Done in 0.23.0** (`metadata_providers`).
5. **Active streams. Done in 0.23.0** (`/admin/streams`). "Who" is `local` until auth exists.
6. **Spec fixes.**
   - `ActivityEvent.time` now declares `date-time` (done in 0.6.0).
   - `/healthz` is tagged `admin` and `ops`; say whether `ops` is a surface
     or just a label, and whether KOW may rely on it staying unauthenticated.
   - Add a `license` and a non-localhost `servers` entry, or document why not
     (the linter warns on both).
   - Persisting jobs across restarts, or a field telling the client the
     history was cleared (`started_at` of moss), so the screen can say so.

7. **Metrics history. Done in 0.23.0** (`/admin/metrics`).

8. **Directory browser for the library root.** KOW's Add library drawer needs a
   directory on the server's filesystem, and the browser cannot see it.
   Proposed `GET /api/v1/admin/fs?path=`, directories only and read-only.
   Why: `POST /api/v1/libraries` requires an absolute path to an existing
   directory, so a typed path fails only after submit. Shape, errors and the
   confinement decision are in `MOSS-REQUESTS.md`, section 10. Still open.

## Proposed dashboard endpoint: checks

`GET /api/v1/admin/dashboard`, read from the spec and the moss handlers for
health, libraries, jobs and activity.

- **Partial failure: handled.** A section that cannot be built is named in
  `unavailable` and left out. One wrinkle: `health.status` can be `unhealthy`
  and `health` can also appear in `unavailable`. Ask moss which case means
  which. KOW's reading: `unhealthy` means the database ping failed;
  `unavailable: [health]` means the check itself could not run.
- **No auth: acceptable only locally.** The response includes `root_path` of
  every library and `error` strings of failed scans, which may hold file paths.
  Open to anyone who can reach the port. State that in the first slice.
- **Size: bounded, except one field.** `jobs` and `activity` are capped at 50
  each by query parameter. `libraries` is unbounded but small. `Job.result.failed`
  in a scan result is a list of path and message with no cap, so a bad scan of a
  big library could make the response large. Moss now caps it
  and reports `failed_total` (0.23.0).
- **Cost on the server.** It does a database ping, a library query and two
  in-memory reads. Cheap enough to poll every few seconds. Moss should say the
  minimum poll interval it expects. Still unanswered.

## Open

- Whether KOW builds the first slice from the four existing endpoints now, or
  waits for the dashboard endpoint. Recommendation: build from the existing
  endpoints behind one small function, and switch to the dashboard endpoint when
  moss ships it. The screens do not change.
- Which write operations to wire up first, now that write actions are in scope.
  Add library is ready once moss ships the directory browser (request 8).
