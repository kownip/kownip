# Work spec for moss: dashboard and libraries

Status 2026-10-29: moss spec 0.23.0 is pinned (moss is at 0.25.0). Checked against the
pinned spec: items 1, 2, 3, 5, 8, 9 and 11 are in it; 10 (directory browser, moss task
10.9) is not; 4, 6 and 7 were not rechecked. The sections below keep the original
request text; the summary table shows the current state.

Status: draft, for the moss side. Checked against moss spec 0.6.0 (pinned in
`api/moss-openapi.yaml`, see `api/PIN.md`) on 2026-10-28. Each item says what is
done and what is still open. KOW shows "Not available yet" placeholders on the
dashboard for the open dashboard items, and a dash on the Libraries page for
the open Libraries items (step 8 in `PLAN.md`). Reasons and the longer list are
in `API.md`, "Requests to moss".

Rules for all of it: additive changes only, so the current KOW dashboard and
Libraries page keep working. New fields are optional until moss can always fill
them. Update `info.version`, keep the spec test (spec against registered routes)
green, and tell KOW to refresh the pin.

## Summary

| # | Request | State in 0.23.0 | Dashboard placeholder |
|---|---|---|---|
| 1 | Per-library counts | Done, in the dashboard as `library_counts` | none |
| 1 | Per-library size (`size_bytes`) | In 0.23.0 | none (Libraries Size column wired) |
| 2 | `queued` job state | In 0.23.0 | none |
| 3 | Progress totals for every phase | In 0.23.0 (`phase_done`, `phase_total`) | none |
| 4 | Library write scope | Open (questions) | none |
| 5 | Dashboard: `server` | Done | none |
| 5 | Dashboard: `resources` (disk, memory) | In 0.23.0 | Disk free (KOW not yet wired) |
| 5 | Dashboard: `metadata_providers` | In 0.23.0 | Metadata providers (KOW not yet wired) |
| 5 | Dashboard: `jobs.queued`, cap on `failed` | In 0.23.0 (`failed_total`) | none |
| 6 | Spec fixes | `ActivityEvent.time` done; the rest not rechecked | none |
| 7 | Library settings | Not requested | none |
| 8 | Active streams (who, what, how) | In 0.23.0 (`/admin/streams`) | Playing now (KOW not yet wired) |
| 9 | Metrics history (CPU, bandwidth) | In 0.23.0 (`/admin/metrics`) | CPU and bandwidth graph (KOW not yet wired) |
| 10 | Directory browser for library roots | Not in spec | none (upgrade for Add library) |
| 11 | Transcode work folder setting | Writable in 0.23.0 | none |
| 12 | Server-side defaults (subtitles, audio, resume, autoplay) | Open | none (Settings → Playback) |
| 13 | `advanced` flag on each setting | Open | none (Settings advanced switch) |
| 14 | Metadata and library defaults, server name, hardware acceleration | Open | none (Settings tabs) |
| 15 | User admin and roles (moss 12.6, 12.7) | In the spec (pin ed1fff7); KOW wired. Still open: `last_seen_at`, and `role_ids` and `library_ids` on `AdminUser` | none (Users page wired; "last seen" shows a dash) |
| 16 | Search: an index plus a ranked search endpoint | Wanted eventually; `q` today is a `LIKE` filter inside one library | none (header search filters libraries client-side) |
| 17 | Serve the one bundle at `/app/`; redirect `/admin` to `/app/#/admin/` | Open | none (the app runs on its own dev server) |
| 19 | Per-user subtitle style, and server-side burn-in as a user choice | Style store done in moss 0.26.0 (`/api/v1/me/preferences/{key}`, key `subtitle-style`); override, burn-in, capability report and device override parked in moss `docs/BACKLOG.md` | none (Preferences → Playback → Subtitles) |
| 20 | Per-user colour scheme (`appearance` preference key) | Open | Settings → Appearance → Color scheme (saved in this browser until moss stores it) |
| 23 | Serve the OpenAPI document (`/openapi.yaml`, `/openapi.json`) | Open | Admin → Developer → API (download buttons disabled) |

## 1. Per-library counts and size

What KOW needs: the Libraries table shows, per library, how much is in it.

**Counts are done** in a different shape than first asked: the dashboard has a
`library_counts` section with `movies`, `series`, `episodes`, `files`,
`unprobed` and `unmatched` per library. The dashboard uses it today. The
Libraries page calls `listLibraries`, which has no counts, so it still needs
them. Either add the same object to `Library` (preferred, so `listLibraries`,
`getLibrary` and the dashboard share it) or tell KOW to read the dashboard.
`seasons` is not in `library_counts`; say whether it is wanted.

**Size is open.** Add `size_bytes` (total bytes of the library's live files),
to `Library` or to `library_counts`.

- The store may cache counts and size and refresh them at the end of a scan; say
  so in the description.
- Why: "is my library there" is the first thing an admin checks. Size is on the
  backlog in `BACKLOG.md` ("Library size from moss").

## 2. A queued job state

Add `queued` to `Job.state` (today: running, succeeded, failed, canceled).

- A scan or refresh that has been accepted but is waiting for a free runner is
  `queued`. `started_at` is required today; for a queued job make it optional, or
  add `created_at` and keep `started_at` for when it began running.
- `scanLibrary` and the metadata refresh return the queued job, so the caller can
  show it at once.
- Why: with several libraries, "Scan all" must not look like nothing happened.

## 3. Progress as x of y for every phase

Today `ScanProgress` is `{phase, found, to_probe, probed}` with phases walking,
indexing, probing and cleaning. There is no total while files are being walked.

- Say for each phase what the total is, or add `phase_done` and `phase_total`
  (both optional) to `ScanProgress` and `MetadataProgress`.
- While walking, the total is unknown; omit `phase_total`. KOW then shows
  "Walking files · N found" with no bar. Say that in the description.
- Why: the Progress column shows "x of y" and a bar. Without a total KOW would be
  guessing.

## 4. Library writes KOW will call

The spec already has `LibraryCreate` and `LibraryPatch`. Confirm the intended
scope:

- `LibraryPatch` takes only `name` and `scan_interval_s`. Moss answered that
  `kind` and `root_path` stay immutable, so KOW makes both read-only on an
  existing library.
- Create: `POST /api/v1/libraries` is in the spec and KOW calls it from the Add
  library drawer. The root path is typed for now; item 10 replaces it with a
  browser.
- Remove: say what deleting a library does to its items and jobs. The KOW
  confirmation says "files on disk stay where they are"; confirm that is true.
- Scan and refresh: return the created job (see 2) and reject a second request
  for a library that already has an active job of the same kind, with an
  `error.code` KOW can branch on.

## 5. Dashboard (`GET /api/v1/admin/dashboard`)

It exists. Done in 0.6.0: `server` (`version`, `spec_version`, `uptime_s`,
`started_at`) and `library_counts`, both in `unavailable` when they fail. Still
open:

- Add `jobs.queued` (integer) beside `jobs.running`, with 2.
- Add optional sections, each listed in `unavailable` when it cannot be built:
  - `resources`: process memory, data directory free and total bytes, and
    whether each library root is readable. This is the **Disk free** tile. Disk
    full is the failure an admin most needs to see, and KOW cannot measure it
    from the browser. Say if CPU is not available (CPU history is 9).
  - `metadata_providers[]`: `name`, `configured`, `last_success_at`,
    `last_error`. This is the **Metadata providers** tile. Without it, "metadata
    refresh failed" has no explanation.
  - `streams`: see 8.
- Widen `unavailable` from `enum: [libraries, library_counts]` to the new section
  names.
- Cap `ScanResult.failed` (say 100) and add `failed_total`, so a bad scan of a
  big library cannot make the response large.
- Say the minimum poll interval moss expects; KOW polls every 5 seconds.

## 6. Spec fixes

- Done: `ActivityEvent.time` is `format: date-time`.
- `/healthz` is tagged `admin` and `ops`: say whether `ops` is a surface and
  whether KOW may rely on `/healthz` staying unauthenticated.
- Add `license` and a non-localhost `servers` entry, or document why not.
- Persist jobs across restarts, or say that the history is cleared. KOW can now
  read `server.started_at`, but there is no field saying the job list was
  emptied by a restart.
- A scan that finishes with every file failed reports `succeeded`. Say whether
  that is intended; KOW currently shows failed files from the result.

## 7. Library settings (not requested yet)

The settings drawer in the mock lists ten invented settings, all marked "Not
supported by moss yet": default scan interval, scan on startup, periodic
metadata refresh, metadata language, probe concurrency, image cache size, delete
missing files after, unmatched items, notify on failed files, specials under
seasons. They are placeholders to discuss, not a request. Which of them moss
should own, and the endpoint shape (for example `GET` and `PATCH
/api/v1/admin/settings`), is open.

## 8. Active streams: who is watching, what, and how

What KOW needs: a "Playing now" list on the dashboard. One row per open playback
session, showing who is watching, what they are watching, and snippets about
the stream, above all whether it is direct play or a transcode.

What moss has today, and why it is not enough:

- `startPlayback` already decides `mode` (`remux` or `transcode`),
  `transcode_reason` (`codec_unsupported`, `quality`, `burn_subtitle`),
  `protocol`, `packager` and the chosen `tracks`. That answer goes to the client
  and is not kept.
- `GET /api/v1/activity` is a ring of 256 request, load and transcode events
  keyed by `file_id`. It is history, it has no item or user, and there is no
  "session ended" event, so KOW cannot tell what is open now.
- `/metrics` has `moss_transcodes_active`, a count with no detail.
- **Auth is not implemented**: every request is the user `local`. "Who" cannot be
  answered until users exist. Until then the `user` field is `local` for
  everyone, and KOW will show that.

Proposal: add a `streams` section to the dashboard (and a
`GET /api/v1/admin/streams` with the same body for a screen of its own):

```yaml
streams:
  active: integer              # count of open sessions
  transcodes: integer          # how many of them are transcoding
  items:                       # newest first, capped like the other lists
    - id: string               # session id (the playback token's id; never the token)
      user: { id: string, name: string }   # `local` until auth lands
      item:                    # what is being watched
        id: string
        kind: movie | episode
        title: string
        series_title: string   # episodes only
        season: integer        # episodes only
        episode: integer       # episodes only
        year: integer
      started_at: date-time
      last_seen_at: date-time  # last request for a segment; the session is idle after a gap
      position_ms: integer     # from the progress endpoint or the last segment, say which
      duration_ms: integer
      mode: remux | transcode  # shown as "Direct play" or "Transcode"
      transcode_reason: codec_unsupported | quality | burn_subtitle   # transcodes only
      protocol: hls | dash
      packager: mpegts | fmp4 | webm
      video: { codec: string, width: integer, height: integer }       # of the source
      audio: { codec: string, channels: integer, language: string }   # the chosen track
      output:                  # transcodes only: what is being produced
        video_codec: string
        max_height: integer
        bitrate_bps: integer
      client: { name: string, address: string }   # profile name and remote address
      bitrate_bps: integer     # recent delivered rate, from bytes served
```

Questions for moss:

- What ends a session? A signed link expiring (`expires_at`), no segment
  request for N seconds, or an explicit stop call. KOW needs the rule stated so
  it can label a stalled session. An `idle` flag on the item would be enough.
- Is `position_ms` knowable without the client posting progress? If not, omit it
  and KOW shows `started_at`.
- Which fields are secret? `address` and the user name are admin data. This
  section must be `admin`-only once auth exists.
- Add the section to `unavailable` when it cannot be built.

The minimum useful version is `active`, `transcodes` and per item: `user`,
`item` (id, title), `started_at`, `mode` and `transcode_reason`. KOW can add the
rest as moss gets to it.

## 9. Metrics history: CPU and bandwidth

What KOW needs: a line graph on the dashboard of CPU usage and bandwidth over
time. A graph needs history. A single reading is not enough, and KOW polling
every 5 seconds would lose everything on each page load.

What moss has today: `/metrics` (Prometheus text) with HTTP request counts,
in-flight requests, request duration, job counters, `moss_scan_files_total`,
`moss_transcodes_active`, `moss_transcode_failures_total` and
`moss_transcode_rejections_total`. There is **no CPU figure and no byte counter**
(`ActivityEvent.bytes` exists per request, but only for the last 256 events).
Parsing Prometheus text in the browser is the wrong tool; prefer JSON.

Proposal: moss keeps a ring of samples in memory, the same way it keeps the
activity ring, and serves it as JSON:

```
GET /api/v1/admin/metrics?window=1h&step=10s
```

```yaml
window_s: integer              # what was asked for, after clamping
step_s: integer
samples:                       # oldest first, evenly spaced; a missed sample is null
  - time: date-time
    cpu:
      process_pct: number      # moss process, 0 to 100 per core count; say which
      host_pct: number | null  # whole machine, if moss can read it
    net:
      out_bytes_per_s: number  # media bytes served by moss (segments and files)
    streams: integer           # open sessions at that moment (see 8)
    transcodes: integer        # active transcode runs
```

- Say what CPU means: percent of one core or of the whole machine, process or
  host, and the sampling method. If moss cannot read host CPU, return only
  `process_pct`. The transcode engine may run as a child process; say whether its
  CPU is counted in the process figure, since that is where most of the load
  comes from.
- Bandwidth is bytes moss sent for media, not the network card's total. Say so.
  Inbound is not requested.
- Limits: a maximum `window` (say 24h), allowed `step` values, and the memory the
  ring takes. History is lost on restart; `server.started_at` already tells the
  client.
- The latest sample could also sit in the dashboard `resources` section (5) so
  the tiles do not need a second call.
- Add `/metrics` counters for the same data (`moss_process_cpu_seconds_total`,
  `moss_media_bytes_sent_total`) if Prometheus users are meant to scrape them;
  that is moss's call.
- Alternative: KOW samples the dashboard itself and keeps the history in the
  browser. It works for a tab that stays open, loses history on reload and shows
  nothing for the time KOW was closed. It is a fallback, not the plan.

## 10. A directory browser for the library root

What KOW needs: "Add library" on the live Libraries page opens a drawer with
name, kind, root path and scan interval, then `POST /api/v1/libraries`. The
browser cannot see moss's filesystem, so a text field makes the admin guess an
absolute server-side path and learn it was wrong only from a 400. A directory
list is the better field. KOW ships the typed path first; this request upgrades
it, so it is not a blocker.

What moss has today: nothing. Create validates `root_path` (absolute, existing
directory, not already a library root) and answers `invalid_root_path`, or 409
`library_exists` with `details.library_id`; there is no way to read a directory.
`listLibraries` exposes `root_path` of existing libraries, which is enough to
offer shortcuts but not to browse.

Proposal:

```
GET /api/v1/admin/fs?path=/srv/media
```

```yaml
path: string          # cleaned absolute path, symlinks resolved
parent: string|null   # null at /
entries:              # directories only, sorted by name
  - name: string
    path: string      # absolute; what the client sends back as root_path
truncated: boolean    # true when the directory holds more than the cap
```

- `path` omitted means `/`.
- Directories only. No file names, sizes, contents or timestamps.
- One `os.ReadDir` per request, no recursion. Cap entries (say 1000) and say
  whether `truncated` is a lower bound; the admin narrows by descending into a
  child. `?q=` filtering is a later addition, not needed for the first version.
- Resolve symlinks and `..` and return the resolved path, so the value stored as
  `root_path` is the one moss scans and the one `library_exists` compares. Say if
  moss would rather keep the requested spelling.
- Errors in the existing `Error` shape: 400 `invalid_path` (relative, NUL),
  404 `path_not_found`, 400 `not_a_directory`, 403 `permission_denied`.
- `admin`-tagged and local-only until auth exists: it exposes the host's
  directory names. Read-only; never file contents, never writes.
- Open decision for moss: the whole filesystem, or only configured roots (say
  `MOSS_MEDIA_ROOTS`). On localhost-only moss it is equivalent to shell access;
  an allowlist is the safer default once the portal can be reached off-host.
  See `moss/docs/BACKLOG.md`.
- Starting point for the picker: `/`, plus the parent of each existing library
  root as a shortcut. KOW derives that from `listLibraries`; no extra field.
- Tests: `/`, nested, a regular file, a missing path, a relative path,
  permission denied, symlink resolution, and the entry cap/`truncated`.

Why not a native picker: the browser's file picker yields a local file, and moss
needs a path on the server's filesystem. A text field plus validation is the
fallback if moss prefers not to expose browsing; KOW has not built that because
a wrong path is only discovered on submit.

## 11. Transcode work folder

What KOW needs: an editable “Transcode work folder” row on Settings → Playback, so an
admin can move vod's scratch files to a larger, faster or separate volume without
editing the environment and restarting moss. The Settings page already reads moss's
own list (`GET /api/v1/admin/config`) and saves one key at a time (`PATCH`), so this
is a moss setting, not a new endpoint; a key KOW does not know still appears under
“Other”.

What moss has today: the settings API exists (0.16) and its registry already lists
`MOSS_TRANSCODE_WORK_DIR` as `type: path`, defaulting to `<data dir>/transcode` (computed,
not in the table's `default`). It is **read-only**: the runtime settings decision keeps every
path non-writable over the API, alongside `MOSS_FFMPEG_PATH` and the database/listen keys. vod
owns the directory completely, and `MOSS_TRANSCODE_CACHE_BYTES`' default is derived from its
filesystem (a quarter of it, capped at 4 GiB). So this request is not a new key: it is to make
this one settings item writable, with the guardrails below.

Proposal:

```yaml
key: MOSS_TRANSCODE_WORK_DIR
type: path
writable: true                 # the change: it is false today
source: stored | env | default # as the settings API already reports
default: <data dir>/transcode  # computed; expose it in the row
restart_required: ?            # prefer false; see below
```

- Validation on `PATCH`: absolute path, an existing directory (or say moss creates
  it), writable by the moss process. Refuse a library root or anything inside one
  unless moss already ignores temp segments while scanning; a stray `.ts` file in a
  scanned folder would be indexed as media. Prefer to create a hidden
  moss-owned subdirectory under the chosen folder rather than writing loose files.
- Running jobs: do not move segments that are already being written. Say whether a
  change applies to new transcodes only (preferred, `restart_required: false`) or is
  refused with 409 `transcode_busy`.
- Cleanup: changing the folder must not delete files in the old one. Say who removes
  orphaned segments (a job that was interrupted, a crash) and whether a change
  happens on restart.
- Errors in the existing settings shape (`invalid_setting` for an unknown or
  non-writable key, `invalid_value` with the key named for a bad path), not new
  path-specific codes: relative or NUL paths, a missing directory, a file instead
  of a directory, a directory the moss process cannot write, and a library root or
  a directory inside one are all `invalid_value` unless moss adds a distinct code.
  A 409 `transcode_busy` only if you choose to refuse while transcodes run.
- `admin`-tagged and local-only until auth exists: the path is not a secret, but it
  exposes the host's layout.
- Report the volume's free space once request 5 (`resources`) exists, so KOW can show
  it beside this row; until then the row is just the path.
- KOW UI: a typed path first (a `type: path` row reuses the Settings page); when
  request 10 lands, the same row gets a directory picker. No new KOW page.
- Tests: `GET` lists the key; `PATCH` round-trips and validates relative, missing,
  non-directory, unwritable and library-root paths; env vs stored vs default
  `source`; active-transcode behaviour; restart persistence and whether the value
  survives a restart.
- Open: whether moss creates the directory or requires an existing one; hot-apply
  semantics for vod (new transcode runs vs restart); per-job/per-stream override;
  cleanup of the old folder; whether changing the folder also re-derives the
  `MOSS_TRANSCODE_CACHE_BYTES` default.

## 12. Server-side playback defaults

What KOW needs: basic settings an admin picks once and clients inherit, shown on Settings →
Playback with the advanced switch off. Modelled on Jellyfin's user playback preferences, but
set per server because moss has no users yet.

- `subtitle_default_language` (string, ISO 639-1 or `none`) and `subtitle_default_mode`
  (enum: `off`, `forced_only`, `smart`, `always`). moss today takes `burn_subtitle`,
  `subtitle_formats`, `subtitle_languages` and `subtitle_mode` only per playback request.
- `audio_default_language` (string) and `audio_use_default_track` (boolean).
- `resume_min_percent` and `resume_max_percent` (integers): below the minimum a title does not
  resume, above the maximum it counts as watched.
- `autoplay_next_episode` (boolean).

Each is a settings-registry item (`GET`/`PATCH /api/v1/admin/config`), writable, so KOW needs no
new endpoint. Say which ones the player contract (`docs/vod-contract.md`) already honours, and
whether a client request overrides the default.

## 13. An `advanced` flag on each setting

What KOW needs: to show a short list of settings by default and the rest behind an Advanced
switch on Settings. Today KOW would keep its own allow-list of basic keys (`settingsModel.ts`).
Add `advanced: boolean` to every item in `GET /api/v1/admin/config` (default `false`) so moss
decides, and a key KOW does not know is placed correctly without a release. Suggested first
values, matching the registry today: advanced `MOSS_JOB_*`, `MOSS_LOG_*`, `MOSS_SEGMENT_*`,
`MOSS_SESSION_*`, `MOSS_PLAYBACK_LINK_TTL`, `MOSS_TRANSCODE_CACHE_BYTES`,
`MOSS_TRANSCODE_MAX_CONCURRENT`, `MOSS_FFMPEG_PATH`, `MOSS_HTTP_ADDR`, `MOSS_DATA_DIR`,
`MOSS_DB_*`, the signing key; basic `MOSS_TMDB_API_KEY`, `MOSS_TRANSCODE_WORK_DIR`,
`MOSS_TRANSCODE_MAX_STREAMS`. Additive and optional, so an older KOW ignores it.

## 14. Metadata, library and server basics

Settings KOW wants as basic rows. All are registry items; none needs a new endpoint.

- **Metadata:** preferred language and country for TMDB matches (`metadata_language`,
  `metadata_country`), download images in advance (boolean).
- **Libraries:** the default scan interval for new libraries, watch folders for changes
  (boolean), scan on startup (boolean).
- **Server:** a server name (string) clients show and KOW can put in the header; hardware
  acceleration (enum: `none`, `vaapi`, `videotoolbox`, `nvenc`, ...: moss decides the list and
  should report which are usable on this host); allow remote connections (boolean), if moss
  can know it.
- **Maintenance (advanced):** purge removed files after N days, log retention, a database
  backup schedule and retention.

Questions for moss: which of these exist as env keys already, and which need a runtime
switch rather than a restart (`restart_required` already says).

## 15. User admin and roles

What KOW needs: the Users page (`PAGES.md`, "Users") lists who can sign in, creates and edits
them, and shows what each can see. moss `docs/PLAN.md` 12.6 and 12.7 plan most of it; this
lists what the page reads and writes, so the spec for those tasks covers it. All routes are
admin-only (403 `forbidden` otherwise).

- **Users:** `GET /api/v1/admin/users` (a list, no paging needed at home scale),
  `POST /api/v1/admin/users`, `PATCH /api/v1/admin/users/{id}`. A `User` has `id`, `username`,
  `display_name`, `is_admin`, `disabled`, `created_at`, and `role_ids`. Please add
  **`last_seen_at`** (the newest `auth_sessions.last_seen_at`, null if never signed in) and
  **`library_ids`** (direct grants), so the table can show "last seen" and "no access" without
  a request per row.
- **Password:** `PUT /api/v1/admin/users/{id}/password` `{password}` for a reset. It revokes
  that user's sessions. Create takes `password` too.
- **Disable and enable:** `disabled` on the PATCH. Disabling revokes sessions at once.
- **Roles:** `GET`, `POST`, `PATCH`, `DELETE /api/v1/admin/roles`. A `Role` has `id`, `name`,
  `member_count`, `library_ids`. Deleting a role removes it from its users and libraries.
- **Library access:** `GET`/`PUT /api/v1/admin/libraries/{id}/access` `{role_ids, user_ids}`.
- **Error codes** KOW branches on: `username_taken` (409), `invalid_user` (400, with `field`
  if moss can say which: `username`, `display_name`, `password`), `last_admin` (409, when the
  change would leave no enabled admin, including disabling or demoting yourself),
  `role_name_taken` (409), `forbidden` (403).
- **Default deny:** a user with no role and no grant sees nothing. KOW says so on the page, so
  moss should state it in the spec text.

**Status 2026-10-29:** the routes are in the pin (`ed1fff7`) and the Users page uses them
(`web/src/api/users.ts`). Differences from the ask above, none blocking: `AdminUser` has no `last_seen_at`
(the column shows a dash), no `role_ids` and no `library_ids`, and `Role` has no `member_count` or
`library_ids`, so KOW makes one request per user (`/users/{id}/roles`) and one per library
(`/libraries/{id}/access`) on each refresh. Still wanted: `last_seen_at`, `role_ids` and `library_ids` on
`AdminUser`, so the table loads in two requests. Passwords are reset through `PATCH` `password`.

## 16. Search: an index and a search endpoint

Status: wanted **eventually**. Nothing in KOW is blocked on it; the header search field
exists and filters the Libraries table in the browser (`web/src/hooks/useGlobalSearch.ts`),
and `BACKLOG.md` ("Search in moss") holds the ask. This section is the request and the list
of things to decide, not a spec to build now.

What exists today (checked against the pinned 0.25.0 spec and `internal/catalog`):

- `GET /api/v1/libraries/{id}/titles?q=` is `LOWER(title) LIKE '%q%' ESCAPE`, over movies
  or series of **one** library, ordered by sort title. One field, no ranking, no episodes,
  no people, no file paths, nothing global.
- There is no cross-library search, so "where is this title?" costs a request per library.
- Nothing is indexed for search: the `q` filter runs at request time over `movies` /
  `series`, unfiltered by any index (see `internal/catalog/movies.go`, `shows.go`).

What KOW wants eventually, in one sentence: **moss keeps what is worth finding in an index,
so answering a query is a lookup, not a scan, and one request can search everything.**
Concretely, in rough priority order:

1. **Index at write time.** Fill and update the index during the scan (the walking,
   indexing and metadata phases) and on metadata refresh, in the same place the rows are
   written. Say whether reindexing is a scan phase, a job of its own, or inline; and what
   command or migration rebuilds everything when the index shape changes.
2. **One endpoint, many kinds.** `GET /api/v1/search?q=&kind=&limit=&cursor=`. Each hit
   carries `kind` (`movie`, `series`, `episode`, and later maybe `library` or `file`), `id`,
   `title`, a display sub-line (`year`, `S01E04`, library name), `poster_url` where one
   exists, `library_id` so KOW can build the link, and `score`. `kind` repeatable to filter.
   One request must serve both the header dropdown and a results page.
3. **Ranked, not alphabetical.** Exact title, then title prefix, then word prefix, then
   substring, then overview/cast/keywords. `bm25` from FTS5 is fine as long as the order is
   stable and documented. Say whether you return a total count or `next_cursor` like the
   other lists.
4. **Fields to index.** `title`, `original_title`, `sort_title`, overview, tagline, genres,
   keywords, cast and crew names, production companies, `external_ids` values, episode
   titles and overviews, and video file paths and filenames (an admin's "which library has
   this file"). Say which of these are cheap and which you will not do.
5. **Matching behaviour to settle.** Prefix per token (does `bat` find Batman?), accents
   folded (`amelie` finds Amélie), case folding, and whether typos are in scope at all. If
   something is out of scope, say so — `LIKE '%q%'` today matches substrings, and losing that
   silently would be a regression for KOW.
6. **As-you-type cost.** A latency target for a 2–3 character query against ~10k titles, a
   minimum query length, and whether `q=a` is even accepted. KOW can debounce; it needs the
   lower bound.
7. **Access, decided now.** Once users and library grants exist (item 15, moss 12.8), results
   must be filtered by what the caller may see. Please decide whether the endpoint does that
   filtering or the caller must — KOW cannot do it per library without a leak.
8. **Freshness.** What a file that has been scanned but not yet matched looks like: searchable
   by filename, or invisible until metadata lands? And how far behind a metadata refresh an
   index update may lag.

Why an index rather than more `LIKE`: the dataset is small at home scale, but the header
search fires on every keystroke over fields `LIKE` cannot index, and it will grow to episodes
and file paths. FTS5 is already compiled into the SQLite build moss uses
(`modernc.org/sqlite`, `ENABLE_FTS5`, with the `unicode61` and `trigram` tokenizers), so this
is a migration and a table, not a new dependency. `trigram` also gives substring matching, so
keeping today's behaviour is possible if it is wanted.

Questions for moss, before KOW builds anything on this:

- **Scope:** titles only, or episodes and files too? Are settings in the index (KOW can also
  read `/admin/config` and filter locally, so this may not be moss's job)?
- **Shape:** one `search` endpoint with a `kind` on each hit, or one per kind? One index table
  per kind, or one with a `kind` column?
- **`q` on `listTitles`:** keep its substring semantics, or align it with the new ranking? Two
  behaviours for the same field will confuse the page.
- **Snippets:** does a hit need the matched fragment (`… matched in overview`)?
- **Recent searches:** moss's or KOW's? KOW assumes its own, forgotten per device.
- **Non-goals:** confirm that subtitle text and file-content search are out of scope, so they
  are not assumed later.

### moss reply (2026-11-03): built in moss spec 0.27.0

moss decided every question in its `docs/search.md` (Q1-Q27) and built search. Pinned in
`api/` (moss commit `d96c0a1`, branch `feat/search`).

- **Endpoints.** `GET /api/v1/search?q=&kind=&library_id=&limit=&cursor=` is the in-app
  search (header dropdown and results page). `GET /api/v1/search/online?q=&kind=&year=` asks
  the metadata providers, on an explicit "Search online" only. `GET /api/v1/metadata/{id}`
  opens a discovery title. `GET /api/v1/admin/search?q=&kind=&limit=` is the admin site's own
  search, admin-only. `GET /api/v1/me/settings` lists the user settings registry.
  `POST /api/v1/admin/search/reindex` starts a `reindex` job.
- **Scope.** In-app: movies, series and episodes that are matched and have a file;
  libraries; user settings (`kind: setting`); stored metadata of titles no library holds
  (`discovery: true`, after the owned hits of each tier). No people yet: moss stores no
  credits. Admin search: pages and settings (registry names `admin.pages.*` and
  `admin.settings.*`), files by raw path, users, roles, jobs. Filenames and paths are never
  in the in-app search.
- **Shape.** One flat ranked list, `kind` on each hit, `next_cursor` and no totals.
  Unknown `kind` values give no hits rather than 400. Hits carry `subtitle`, `poster_url`,
  `library_id` and `library_name` (always visible ones), `parent` for episodes, `tier`
  (not a raw score), `matched` and, outside the title, `snippet` segments `{text, match}`.
  moss returns no URLs: build links from `kind` and `id`.
- **Matching.** Word prefix per token, every token required, folded for case and accents
  on both drivers (`bat` finds Batman, `amelie` finds Amélie). Hyphenated words also match
  joined (`spiderman`). `S01E02` narrows to that episode. Substring matching inside a word is
  **dropped** (`atma` no longer finds Batman), in `/search` and in `listTitles ?q=` too, which
  now uses the same index and keeps its alphabetical order. No typo tolerance for titles;
  settings and pages tolerate typos. `q=a` is accepted.
- **Ranking.** Titles before libraries, then exact title, title prefix, word prefix, other
  fields; owned before discovery; movies and series before episodes; a 4-digit year in the
  query; then relevance and sort title.
- **Cost.** Measured p95 1.4 ms (SQLite) and 1.3-2.7 ms (Postgres) for 2-3 character
  queries over 12k titles plus 100k episodes. Debounce as you like; there is no rate limit
  on `/search`. `/search/online` has a per-user limit (429 `rate_limited`, `Retry-After`).
- **Access.** moss filters in SQL before the limit, from the signed-in user's grants.
  Discovery hits never claim anything about hidden libraries.
- **Freshness.** The index updates in the same transaction as each catalog write, so it
  never lags. Unmatched files are invisible in `/search` until metadata lands, and visible to
  `listTitles ?q=` and to the admin search by path.
- **Recent searches** are KOW's, per browser. Subtitle text and file contents are out of
  scope.

KOW side, done 2026-11-03: `searchCatalog`, `searchOnline`, `getTitleMetadata`,
`adminSearch` and recent searches in `@kow/shared`. The client search pane uses moss for
titles, libraries and settings, with "Search online" always last in Titles. Every hit opens a
page: `#/title/:id` (with the Continue / Play from Beginning button), `#/library/:id`,
`#/search/online` and `#/discover/:id`. The admin header shows moss admin search results
under the field.

## 17. Serve the web app at `/app/`, and send `/admin` to its admin route

Status: wanted before KOW ships. KOW is one web app: `npm run build` makes one static bundle,
`dist/app/`, with the admin portal as a lazy-loaded chunk inside it. It is a hash-router app built with
`base: './'`, so its asset URLs are relative and the URL fragment carries the route (`/app/#/title/123`,
`/app/#/admin/jobs/7`). moss never sees a route. (This replaces the earlier plan of two bundles at `/app/`
and `/admin/`.)

What moss does:

- **Mount** `dist/app/` at `/app/`, serving its `index.html`, `assets/` and `config.json`.
- **Redirect `/` to `/app/`.** The app is the landing screen; an admin follows the Admin link.
- **Redirect `/app` to `/app/`** (301 or 308). Without the slash a relative `./assets/...` resolves
  against `/`, not the app, and the page breaks.
- **Redirect `/admin` and `/admin/` to `/app/#/admin/`**, so an old bookmark or a typed `/admin/` still lands
  in the portal. (The `Location` header carries the fragment.)
- **Keep the API where it is**, `/api/v1/...`, so the page and the API share an origin and the single
  `moss_session` cookie (Path `/`, HttpOnly, SameSite=Lax) covers the whole app.
- No SPA fallback is needed: the router is hash-based, so every URL under the mount is `index.html`.
- Cache `index.html` as `no-cache` and `assets/*` as immutable (the file names carry a hash, the admin
  chunk's included).

Until moss does this, the app runs on its own Vite dev server with the API proxied (`npm run dev`, port
5174; the portal is at `/#/admin`).

## 18. Collections

Status: wanted for the viewing app (`apps/app/DESIGN.md`). Not needed by the admin yet.

Today a movie carries `collection_name` (a bare string from the metadata provider) and
nothing else: no id, no members, no artwork, no way to list them. The viewing app wants
collections as first-class things, shown as horizontally scrolling rows on Home and in a library, and as a row
of the other members on a movie's detail page. Rows like "Top rated shows" mean a
collection may hold series as well as movies, and may be rule-based (a saved filter)
as well as a hand-picked list.

Asks, in priority order:

1. **A `collections` resource.** `id`, `name`, `overview`, `poster_url`, `backdrop_url`,
   `library_id`, `source` (`provider` or `manual`), `item_count`.
2. **Members.** `GET /api/v1/collections/{id}` returns the collection with its members
   (movies, later series) in order (release date by default). A movie links back through
   `collection_id` alongside `collection_name`.
3. **List.** `GET /api/v1/libraries/{id}/collections` (and a cross-library list the user can
   see), filtered by the same access rules as titles. Cursor paging like titles.
4. **Derive from the provider** during the metadata phase (the provider already says which
   collection a movie is in), so existing libraries fill in on refresh.
5. **Manual collections** (create, rename, add and remove members, per library) are a later
   step and need a write permission decision; read-only provider collections come first.
6. **Hide one-member collections** from lists by default (`min_items`, default 2).

Decide on the moss side: how series and movies mix in one collection (the viewing app wants both), and whether a collection can
span libraries (leaning: no, one library each, so access stays simple).

## 19. Per-user subtitle style, and burn-in as a user choice

What KOW needs: subtitles that look the same on every client (web, Apple TV, later others).
Today the web app keeps preferences in `localStorage`, which no other device can read. The
look is stored in moss, per user, as data that each client draws with its own renderer.

1. **Subtitle style, per user.** `GET` and `PUT /api/v1/me/preferences/subtitle-style`, one
   JSON document, `version` first so it can grow. KOW owns the schema; moss stores and
   returns it without reading inside it (validate `version` and a size limit only). Fields,
   all optional, a missing one means the client's default:
   - `preset` (string id, e.g. `cinema`) and `overrides` (the fields below, applied on top
     of the preset). Presets are data shipped with the clients, not stored in moss.
   - `size` (percent of video height), `font` (id from the curated set that ships with every
     client), `color` and `background.color` (sRGB hex plus alpha), `background.padding`,
     `edge` (`none`, `outline`, `shadow`, `raised`), `position` (percent of the safe area).
   - `override_embedded` (boolean, default true): true draws a track that carries its own
     styling (ASS and SSA) in the user's style; false keeps the file's look. Other text
     formats have almost no styling and always use the user's. Image subtitles (PGS,
     VobSub) cannot be restyled; only their scale and position apply.
   What exists today (spec checked 2026-11-02): the playback response's `subtitle` object
   hands the client the original `.ass` document (`format: ass`, ASS and SSA in Matroska or
   WebM) or the raw `.sup` (`format: pgs`) to render itself, which is what "native" needs.
   Every other text track reaches the client as WebVTT from vod, which keeps only italic,
   bold, underline and top or bottom alignment. The playback request already takes
   `preferences` (`subtitle_languages`, `subtitle_mode`) and `burn_subtitle`.
2. **Per-device override, optional.** The same document under
   `.../subtitle-style/devices/{device_id}`, so a TV can differ from the account default.
   The default is "same everywhere". Needs a stable client-supplied `device_id`; say how
   it is created and whether a user can list and delete their devices.
3. **Burn-in as a user setting.** `subtitle_burn_in` (enum: `never`, `when_needed`,
   `always`) in the same preferences area, default `when_needed`. moss then burns the
   subtitles into the video with FFmpeg and libass, so the look is identical on every
   client. **New work:** burn-in today covers only image tracks (PGS, VobSub); burning in a
   text track in a style taken from the spec is not built. The cost is a transcode for that
   stream (CPU or hardware encode, and no direct play). A client that can render the style exactly does so and is preferred: moss
   burns in only when the client reports it cannot, or the user chose `always`. KOW shows
   this trade-off in the setting's description.
4. **Capability report.** The playback request already takes `burn_subtitle`,
   `subtitle_formats` and `subtitle_languages`. Add a way for a client to say which style
   fields it can draw (by field name), so moss and KOW can show "not supported on this
   device" and moss can decide when to burn in. Say whether the existing `burn_subtitle`
   is replaced by item 3 or kept as the per-request override.
5. **Burn-in styling.** For a burned-in stream the style must be applied through libass
   (convert the spec to ASS style fields); say which spec fields libass cannot match, so
   KOW can mark them.

Decided 2026-11-03: the style store is the generic `/me/preferences/{key}` (done, moss 0.26.0). A person's several
saved styles live inside the one `subtitle-style` document; a separate collection is parked.

Original question, now answered: whether this is a general per-user preferences store (KOW would put
poster size and other appearance settings there too, and would rather have one generic
`/me/preferences/{key}` than one endpoint per feature), how it relates to the server-side
defaults in item 12, and whether burn-in counts toward `MOSS_TRANSCODE_MAX_STREAMS`.
Depends on user accounts (item 15, in the spec).

## Order

1 (size) and 3 unblock the real Libraries table. 2 and 4 unblock the write
actions. 10 unblocks the Add library drawer and nothing else, so it can go any
time after 4. 5 (`resources`, `metadata_providers`) and 8 fill the dashboard
placeholders; 8 and 9 are the largest and need design on the moss side, and 8
needs auth for the "who". 9 can ship before 8 if `streams` is left out of the
samples. 6 and 7 can follow in any order. 11 is small and independent of the
rest; 13 is tiny and unblocks KOW's advanced switch, so it goes first of the new three; it should follow 10 (directory picker) and 5 (`resources`) so the row can
show a picker and free space, but the typed path can ship before either.

15 follows moss 12.3 and 12.4 (setup and protection), and KOW's sign-in page is built alongside it.

16 blocks nothing and is not scheduled. It follows a decision on scope, and its access filtering
(item 16.7) should be settled together with 15, because doing search before access means
deciding the filter twice.

19 follows 15 (accounts) and is independent of the rest. Prefer settling the generic per-user
preferences store in item 19 before adding any other per-user key.

## 20. Per-user colour scheme

What KOW needs: the colour scheme (`moss`, `ocean`, `canyon`, `nebula` or `blossom`) saved per user, so it
follows them to any device. KOW lets a person pick from that fixed list only.

Ask: accept a new key `appearance` on `GET`, `PUT` and `DELETE /api/v1/me/preferences/{key}`, stored like
the others (a JSON object with a whole-number `version`, moss does not read inside it). KOW will save
`{"version": 1, "scheme": "ocean"}`. Until then it keeps the choice in `localStorage` (`kow-scheme`),
behind `saveScheme` and `readScheme` in `packages/shared/src/scheme.ts`, which is the only place to change.

Two notes: the key is deliberately broad (`appearance`, not `color-scheme`) so the other planned Appearance
settings (poster size, density, and so on) can share one document instead of each needing a key; and the
preferences store itself is not in the moss `main` checkout at spec 0.25.0, so this follows item 19.

## 21. Richer stream details: HDR, bit depth, audio profile

What KOW needs: the title page shows one playback line per episode, and wants it to say the notable
things, for example `4K · HEVC · Dolby Vision · TrueHD Atmos 7.1`. `Track` today has only `codec`,
`language`, `title`, `default`, `forced`, `channels`, `width` and `height`, so KOW cannot tell HDR10
from SDR, or Atmos from plain TrueHD.

Ask: add optional fields to `Track` in the media-file response:

- Video: `hdr_format` (`hdr10`, `hdr10plus`, `dolby_vision`, `hlg`; absent for SDR), `bit_depth`
  (whole number) and, for Dolby Vision, `dv_profile`.
- Audio: `profile` (for example `dts-hd-ma`, `truehd`, `eac3-joc`) and `atmos` (boolean, or
  `object_audio` if DTS:X should count too).

Nice to have: on the playback decision, say whether the video will be tone-mapped to SDR, so KOW can
say so quietly beside the line. Until these exist KOW shows resolution, codec and channels only.

## 22. Progress for a whole season, and the next episode of a series

What KOW needs: the title page of a series shows a progress bar and a watched tick on every episode of a season,
and opens on the episode to watch next. Today that takes one `GET /items/{id}/progress` per episode (a season of
24 is 24 requests), and the "next episode" is only known through `/continue-watching`, which lists a series only
once it has been started.

Ask: either a `progress` field on `EpisodeListItem` (the same `position_ms`, `duration_ms` and `watched`, absent
when there is none), or `GET /api/v1/series/{id}/progress` returning every episode's progress plus the id of the
episode to watch next. Until then KOW makes the per-episode calls and works the next episode out itself.

## 23. Serve the OpenAPI document

What KOW needs: the admin Developer page (API tab) offers the spec for download, so someone running the server
can generate a client or import it into another tool. KOW does not bundle a copy, because a bundled copy goes
stale the moment moss changes.

Ask: serve the spec moss already ships as `GET /openapi.yaml` and `GET /openapi.json` (same content, two
formats), readable by any signed-in admin, with `info.version` matching the running build. Say whether the path
sits under `/api/v1/` or at the root. Until then the YAML, JSON and Copy link buttons stay disabled with a
"Needs moss" note.
