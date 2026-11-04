# moss API contract

The contract is `api/openapi.yaml` (OpenAPI 3.1, written by hand). It covers
every registered route, plus any operation marked `x-status: proposed` that is
specified but not built yet (none at the moment). KOW and the `nip-*` clients read this file; it is
the source of truth for request and response shapes.

## Surfaces

Every operation is tagged `admin` (KOW), `user` (`nip-*` clients), or both for
reads that both need, such as browse. Each also lists the security scheme it
would accept: `bearerAuth` or `cookieAuth` (a signed-in user; admin-only
operations also need an administrator), or none. A test checks that the tags,
the schemes and the server's admin and public route lists agree.

## Job logs

A job writes to a bounded in-memory ring of `{seq, time, level, message, fields}`
entries, discarded with the job (`MaxHistory`). `GET /api/v1/jobs/{id}/logs`
polls it with `after` (the last `seq` seen) and `limit` (1-500, default 100);
the response carries `items`, `next` for the following poll and `dropped`, the
number of entries the ring has overwritten.

Sending `Accept: text/event-stream` streams the same entries instead. Each
entry is one `event: log` with the entry JSON as `data` and its `seq` as `id`;
reconnecting with `Last-Event-ID` (or `after`) resumes where the client
stopped, and one `event: dropped` with `{"dropped": n}` comes first when the
ring overwrote unseen entries. Quiet streams get a `: keepalive` comment every
15 seconds and the stream ends with `event: end` carrying the final job state,
`{"state": "completed"}` for example. A `queued` or `paused` job keeps the
stream open.

The log is readable in every state: a `queued` job has an empty one until it
starts, and a job canceled before it started has a single cancellation line.
A pause appends a `paused` line and a later resume appends a `resumed` line to
the same log.

## Jobs

Jobs live in memory. moss does not persist them, so `GET /api/v1/jobs` is
empty after a restart and the jobs from before are gone. A client that caches
jobs detects a restart by a new `server.started_at` on
`GET /api/v1/admin/dashboard`. A job that finished stays in the history until
the history limit prunes it, oldest first.

A scan in which every file failed still ends `completed`. Only a fatal error
(for example a missing root) ends a job `failed`. Read `result.outcome`
(`ok`, `partial` or `all_failed`) and `result.failed_total` to see how the
per-file work went. Scan `failed` and metadata `errors` each keep at most 100
entries; the `_total` fields count every one.

KOW polls the dashboard no more often than every 2 seconds. The server does not
enforce the interval.

## Settings

`GET /api/v1/admin/config` lists every setting as `{key, type, value, source,
writable, restart_required, description}` (plus `minimum`, `options`, `default`,
`set` where they apply), so KOW builds its settings screen from the response
instead of a hard-coded list. `PATCH /api/v1/admin/config` takes a partial
object of the writable keys (`MOSS_JOB_CONCURRENCY`, `MOSS_JOB_LOG_ENTRIES`,
`MOSS_LOG_LEVEL`, `MOSS_TRANSCODE_MAX_STREAMS`, `MOSS_TRANSCODE_MAX_CONCURRENT`,
`MOSS_PLAYBACK_LINK_TTL`, `MOSS_TRANSCODE_WORK_DIR`); `null` resets a key. A
stored value beats the environment, which beats the default; `source` says
which won. Secrets are never returned.

`MOSS_TRANSCODE_WORK_DIR` is validated against the filesystem: an absolute path,
created with mode 0700 if missing, empty unless it is the directory in use,
writable by moss, and outside every library root. The stored path has symlinks
and `..` resolved. It takes effect at the next restart (`restart_required`
stays true until then). At startup, a stored value that fails these checks is
ignored for that run (the environment or default applies, the stored row is
kept), and a non-empty directory carrying vod's `.vod-transcode` marker is
accepted. Moss never deletes files in the old directory; vod owns its contents,
and cached finished segments stay where they are. Writes are accepted only from a loopback address (`403
loopback_only`) until accounts exist.

## User playback settings

Each person's playback choices live in one preference document, `playback`, under
`/api/v1/me/preferences/playback`. Moss reads three fields when it picks tracks:
`audio.language`, `subtitles.mode` (`off`, `foreign_only`, `always`) and
`subtitles.language`. The rest (`audio.remember_volume`, `autoplay_next_episode`) is for
clients. Order of precedence: the playback request's own `preferences`, then this document
field by field, then the legacy `audio-language` and `subtitle-language` keys, then the
server defaults (`MOSS_SUBTITLE_DEFAULT_*`, `MOSS_AUDIO_DEFAULT_*`). A malformed document is
ignored. `foreign_only` shows subtitles only when the chosen audio is not in the subtitle
language.

## Server info

`GET /api/v1/server` needs no sign-in and returns `{name, version, spec_version}`, so a client
can show the server name before anyone signs in. The name is `MOSS_SERVER_NAME`.

## Metrics history

`GET /api/v1/admin/metrics?window=&step=` serves the last day of process samples. The
sampler writes one sample every 10 seconds into an in-memory ring of 8,640 slots, so
history is lost on restart; `server.started_at` on the dashboard says when the server
started. `window` is a Go duration, 24 hours at most, and `step` is one of `10s`, `30s`,
`1m`, `5m`. A coarser step averages the samples in each bucket on the server. An
invalid step is `400 invalid_step`.

`cpu.process_pct` covers the moss process and its live children, which is where ffmpeg
runs through vod, in percent of one core. `cpu.host_pct` is the whole machine and is
omitted when the host reading fails. `net.out_bytes_per_s` counts only media bytes moss
sent on `/video/`, not the network card. A bucket with no sample is `null`. The same
process CPU total is exposed on `/metrics` as `moss_process_cpu_seconds_total`.

## Playback streams

`GET /api/v1/admin/streams` lists the open playback sessions: who is watching what, and
whether each one is a direct play (`remux`) or a transcode, with its `transcode_reason`. The
dashboard's `streams` section carries the same body, built by the same code.

A session opens when `POST /api/v1/items/{id}/playback` answers, and its id is claimed inside
the signed link. There is no stop call, so the rule is by time:

- `idle` is true once no request for the session's media has arrived for `MOSS_SESSION_IDLE`
  (default 30 s).
- The session is no longer listed once no request has arrived for `MOSS_SESSION_DROP`
  (default 5 min). A later request on a still-valid link lists it again.
- The session is removed when its signed link expires (`MOSS_PLAYBACK_LINK_TTL`), whichever
  of these comes first.

Both gaps are read from the environment at start. `active` counts every listed session, idle
ones included; `transcodes` counts those that transcode. `items` holds at most 50 sessions,
newest first. The session `id` is not the link token and opens nothing. A client address is
never sent, and each session shows the user who started it: `user.id` and the `display_name` as `user.name` (the id if that user was deleted).

Each session also reports what the playback chose: `protocol` (`hls` or `dash`), `packager`
(`mpegts`, `fmp4` or `webm`), the item's `duration_ms`, the source `video` (codec, width,
height), the chosen `audio` track (codec, channels, language) and, for a transcode, `output`
(video codec, the height cap in effect, the requested bitrate cap). A field that is not known is
omitted, never sent as zero.

- `bitrate_bps` is the bits per second delivered over the last 10 seconds, from the bytes served
  on the session's link. It is omitted while the session is idle.
- `position_ms` is the item's saved watch position, and only when that position was saved after
  the session started. Otherwise it is omitted and `started_at` is the fallback.
- `client` is `{name}`: the `client_name` the playback request sent. The start trims it, a blank
  name counts as none, and a name longer than 64 characters is refused with `invalid_client_name`
  rather than cut short. `client` is omitted when the request named no client.

The client address is not reported: it waits for accounts and auth. The sessions are in memory,
so a restart forgets them.

## Directory browser

`GET /api/v1/admin/fs?path=` lists one directory of the host's filesystem, so KOW's Add library
drawer can pick a `root_path` from a list. `path` is omitted to mean `/`. The answer is `path`
(cleaned, with symlinks and `..` resolved), `parent` (null at `/`), `entries` (the subdirectories
sorted by name, each `{name, path}`) and `truncated`.

- Directories only. No file names, sizes, contents or timestamps, and nothing is written.
- One directory is read per request, with no recursion. At most 1000 entries are returned.
  `truncated` is true when a subdirectory beyond the cap exists; it is not a count. To narrow
  the listing, request a child's `path`. There is no name filter yet.
- A symlink to a directory is listed under its link name with its resolved `path`, the value to
  send back as `root_path`. A broken link or a link to a file is skipped.
- Errors: `400 invalid_path` (relative, empty or containing a NUL byte), `404 path_not_found`,
  `400 not_a_directory`, `403 permission_denied` (the directory cannot be read).
- The whole filesystem can be browsed. The Docker mounts are the effective allowlist, since moss
  only sees what the container has mounted. The endpoint is admin-tagged and loopback-only
  (`403 loopback_only`) until accounts exist, like `PATCH /api/v1/admin/config`, and unlike the
  settings GET it is gated on read too: it exposes the host's directory names.

## Search

`GET /api/v1/search?q=&kind=&library_id=&limit=&cursor=` (spec 0.27.0) is the in-app search:
movies, series and episodes that have been scanned, matched to metadata and still have a file,
plus libraries. Decisions are in `docs/search.md`.

- Hits come only from libraries the caller can see (the same visibility as browse), filtered in
  SQL before `LIMIT`. No totals; page with `next_cursor`. `kind` may repeat or be comma
  separated; unknown kinds return no hits rather than 400.
- Word-prefix matching, folded for case and accents in Go on both drivers (`amelie` finds
  Amélie; `atma` does not find Batman). Hyphenated and dotted title words also match written
  together (`spiderman`). `S01E02` restricts to that episode number. Plain text only.
- Order: titles before libraries, then `tier` (`exact`, `title_prefix`, `word_prefix`,
  `other`), then movies and series before episodes, then a matching 4-digit year, then score,
  sort title and id. `matched` names the field; `snippet` marks the matched words when it is
  not the title. Clients build links from `kind`, `id` and `parent.id`.
- The index (`search_docs` plus FTS5 on SQLite, tsvector columns on Postgres) is owned by
  `internal/catalog/search`, updated in the same transaction as every catalog write, and rebuilt
  at start when its schema version changes. `POST /api/v1/admin/search/reindex` starts a
  `reindex` job that rebuilds it.
- The per-library `GET /api/v1/libraries/{id}/titles?q=` matches on the same index (title
  words by prefix, unmatched titles included), keeping its alphabetical order.
- Discovery: stored metadata of titles no library holds (`titles_metadata`, migration 0008)
  comes back as `discovery: true` hits after the owned hits of each tier. `GET
  /api/v1/metadata/{id}` opens one; it lists only library items the caller can see.
- User settings (`GET /api/v1/me/settings`, names `user.settings.*`) come last as
  `kind: setting`.
- `GET /api/v1/search/online` asks the metadata providers on an explicit request, stores what
  they return, caches each query for 10 minutes, and is gated by the
  `admin.settings.search.*` settings (403 `online_search_disabled`, 429 `rate_limited`, 503
  `no_providers`, 502 `provider_error`). Tests and local runs use `cmd/tmdb-stub` through
  `MOSS_TMDB_BASE_URL`.
- Stored provider data expires after `admin.settings.search.metadata_max_age` (default 150 days,
  at most 180, TMDB's cache limit): a daily sweep fetches it again or deletes it.
- `GET /api/v1/admin/search` (admin-only) finds admin pages and settings by registry name,
  label or description (typos tolerated, values never), files by path, users, roles and jobs.

## Validate

```sh
go test ./internal/server -run Spec
npx @redocly/cli lint api/openapi.yaml
```

The test fails when a registered route is missing from the spec, when the spec
lists a route that is not registered (unless it is `x-status: proposed`), when
an operation lacks a tag or an explicit `security`, or when a `$ref` does not
resolve. The linter checks the file against the OpenAPI schema. Both tools are
dev-only: `npx` fetches the linter on demand, and nothing is added to the
moss binary. The test uses `gopkg.in/yaml.v3`.

## Run a mock

```sh
npx @stoplight/prism-cli mock api/openapi.yaml
```

Prism serves example data from the schemas on port 4010. Point KOW at it
before the endpoint exists in moss. Prism enforces the placeholder security
schemes, so send any bearer token (`-H "Authorization: Bearer x"`) or it
answers 401. Moss itself checks nothing yet.

The linter reports six warnings: the placeholder `license` has no identifier or
URL, and five operations have no documented 4xx response. They are known and
left as they are. The server URL is a template (`{scheme}://{host}`), so it no
longer warns.

## Change an endpoint

Spec first:

1. Edit `api/openapi.yaml`. A new endpoint goes in as `x-status: proposed`.
2. Validate, then mock it and build the client against the mock.
3. Implement the handler and register it in the package's `Routes`, and add the
   route to the snapshot in `internal/server/server_test.go`.
4. Remove `x-status: proposed`. The route test now requires the route to exist.
5. Bump `info.version`.

Handler and spec change in the same commit when you change an existing shape.

## Versioning

`info.version` is the spec version KOW pins. Bump the minor version for an
additive change (new endpoint, new optional field), the patch version for a
fix to wording or examples. Inside `/api/v1` only additive changes are made. A
breaking change (removed or renamed field, new required request field, changed
meaning) means a new `/api/v2`, and a major bump. To check a change against
the last release:

```sh
git show <tag>:api/openapi.yaml > /tmp/old.yaml
oasdiff breaking /tmp/old.yaml api/openapi.yaml
```

`oasdiff` is an optional dev tool (`go install github.com/oasdiff/oasdiff@latest`).
Nothing runs it automatically yet: the repo has no CI.

## Not covered

- `/api/` is the JSON 404 for unknown paths under it; it has no operation.
- Under `/video/`, only the token segment is part of the contract. The paths
  below it belong to vod (`docs/vod-contract.md`).
