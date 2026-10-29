# moss

**M**edia **O**perations **S**erver **S**uite: a Plex/Jellyfin-style media server, designed to
run single-box first and as a distributed cloud system later.

moss owns the library (scan, catalog, metadata), users and auth, watch state, client profiles and
the API/UI. Probing, remuxing and HLS/DASH packaging belong to
[`vod`](../vod) (`github.com/kownip/vod`).

The contract between the two is in [docs/vod-contract.md](docs/vod-contract.md).

## Running it

```sh
export MOSS_SIGNING_KEY=$(openssl rand -hex 32)   # required
export MOSS_TMDB_API_KEY=...                      # optional; without it, no metadata lookups
go run ./cmd/moss
```

moss listens on `127.0.0.1:8080` by default and logs a warning if you point `MOSS_HTTP_ADDR`
at a non-loopback address: it does not terminate TLS, so see "Signing in" below.

## Signing in

Accounts are local usernames and passwords. Every `/api/v1/*` and `/images/*` route needs a
session (401 `unauthenticated` otherwise); admin routes also need an administrator (403
`forbidden`). Public: `/healthz`, `/metrics`, `/video/*` (the signed link is its authority), login,
logout and setup.

- **First run.** While no user exists, moss logs a one-time setup code at startup (a new one on
  every restart until a user exists). Set `MOSS_SETUP_CODE` (or `MOSS_SETUP_CODE_FILE`) to choose
  it yourself, for example in Docker config. `GET /api/v1/auth/setup` says whether setup is
  needed; `POST /api/v1/auth/setup` with `{setup_code, username, display_name, password}` creates
  the first admin and signs them in. It works from any address: the code is the guard. moss serves
  JSON only, so the setup page belongs to KOW.
- **Tokens.** `POST /api/v1/auth/login` returns a token and sets the `moss_session` cookie.
  Native clients send `Authorization: Bearer <token>`; the web UI uses the cookie. A session lasts
  `MOSS_SESSION_TTL` (default 720h) from the last activity and never longer than
  `MOSS_SESSION_MAX_AGE` (default 2160h) from sign-in.
- **TLS.** moss does not terminate TLS. For any non-loopback use put it behind a TLS reverse proxy
  and set `MOSS_COOKIE_SECURE=true` so the cookie is marked `Secure`.

Settings come from `MOSS_*` environment variables (`internal/platform/config`). Secrets
(`MOSS_SIGNING_KEY`, `MOSS_TMDB_API_KEY`) can also be read from a file with the `_FILE`
suffix, for example `MOSS_TMDB_API_KEY_FILE=/run/secrets/tmdb`. Data (the SQLite database,
downloaded images) lives in `MOSS_DATA_DIR` (default `./data`).

`moss --ephemeral` runs a throwaway instance: the data directory is a new temporary directory
that is deleted when moss exits on SIGINT or SIGTERM (a SIGKILL or crash leaves it behind).
It generates a random `MOSS_SIGNING_KEY` unless one is set. It needs the SQLite database, so it refuses `MOSS_DB_DRIVER=postgres` and `MOSS_DB_DSN`.

`MOSS_JOB_CONCURRENCY`, `MOSS_JOB_LOG_ENTRIES`, `MOSS_LOG_LEVEL`,
`MOSS_TRANSCODE_MAX_STREAMS`, `MOSS_TRANSCODE_MAX_CONCURRENT` and `MOSS_PLAYBACK_LINK_TTL`
are changeable at runtime via `PATCH /api/v1/admin/config` from a loopback address.

`MOSS_SESSION_IDLE` (default `30s`) and `MOSS_SESSION_DROP` (default `5m`) set when a playback
session counts as idle and when the streams stop listing it. A session also ends when its signed
link expires. Both are read at start only. A session is kept in memory, so a restart forgets them.

`MOSS_JOB_CONCURRENCY` (default 2, minimum 1) bounds how many jobs of one kind run at
once. Scan and metadata jobs are counted separately; extra jobs are accepted in state
`queued` and start in FIFO order as slots free. A job can be paused, resumed or canceled
through `/api/v1/jobs/{id}/pause`, `/resume` and `/cancel`.

`MOSS_JOB_LOG_ENTRIES` (default 500, minimum 1) caps how many log entries each job
keeps; the oldest are dropped once the cap is reached.

A first session, with a media directory of movies named like `Dune (2021).mkv`:

```sh
curl -s -X POST localhost:8080/api/v1/libraries \
  -d '{"name":"Films","kind":"movies","root_path":"/media/films"}'     # -> {"id": "<lib>", ...}
curl -s -X POST localhost:8080/api/v1/libraries/<lib>/scan              # -> a job (running, or queued)
curl -s localhost:8080/api/v1/libraries/<lib>/scan                      # poll until "completed"
curl -s -X POST localhost:8080/api/v1/libraries/<lib>/metadata/refresh  # manual, needs a TMDB key
curl -s -X PATCH localhost:8080/api/v1/libraries/<lib> -d '{"scan_interval_s":3600}'  # rescan hourly; 0 = manual
curl -s -X DELETE localhost:8080/api/v1/libraries/<lib>                   # 204; 409 while a scan runs
curl -s localhost:8080/api/v1/jobs                                      # every job, newest first
curl -s -X POST localhost:8080/api/v1/jobs/<job>/pause                  # -> paused; keeps result, progress and log
curl -s -X POST localhost:8080/api/v1/jobs/<job>/resume                 # re-queued at the end of its kind
curl -s "localhost:8080/api/v1/libraries/<lib>/titles?limit=50"         # browse; follow next_cursor
curl -s localhost:8080/api/v1/movies/<movie>                            # detail, files and tracks
curl -s localhost:8080/images/movies/<movie>/poster -o poster.jpg       # artwork
curl -s -X PUT localhost:8080/api/v1/items/<movie>/progress \
  -d '{"position_ms":60000,"duration_ms":600000}'                       # heartbeat; >= 90% marks watched
curl -s localhost:8080/api/v1/continue-watching                         # unwatched, newest first
curl -s localhost:8080/api/v1/activity                                  # recent vod requests and loads, newest first
curl -s localhost:8080/metrics                                          # Prometheus text: requests, jobs, scan outcomes, media bytes sent, CPU seconds
curl -s "localhost:8080/api/v1/admin/metrics?window=1h&step=1m"         # CPU and media bytes sent over time; a sample every 10 s, 24 h kept in memory
curl -s localhost:8080/api/v1/admin/streams                             # open playback sessions: who, what, direct play or transcode, bitrate; idle after 30 s
curl -s "localhost:8080/api/v1/admin/fs?path=/srv/media"                # subdirectories of a host directory, for the library picker; loopback only
curl -s -X POST localhost:8080/api/v1/items/<movie>/playback \
  -d '{"profile":{"protocols":["hls"],"packagers":["fmp4","mpegts"]}}'   # -> {"url": "/video/<token>/hls/..."}
```

`/metrics` is unauthenticated.

The same walkthrough works for shows. Create the library with `"kind":"shows"` and a
root laid out as `Show Name (Year)/Season 01/Show - S01E02 - Title.ext` (the scanner also
understands `1x02`, scene style, and multi-episode files).

```sh
curl -s -X POST localhost:8080/api/v1/libraries \
  -d '{"name":"Series","kind":"shows","root_path":"/media/series"}'     # -> {"id": "<lib>", ...}
curl -s -X POST localhost:8080/api/v1/libraries/<lib>/metadata/refresh  # series/seasons/episodes from TMDB; needs a TMDB key
curl -s "localhost:8080/api/v1/libraries/<lib>/titles?limit=50"         # browse; follow next_cursor
curl -s localhost:8080/api/v1/series/<series>                           # detail with seasons
curl -s localhost:8080/api/v1/seasons/<season>/episodes                 # episodes of one season
curl -s localhost:8080/api/v1/episodes/<episode>                        # detail, files and tracks
curl -s localhost:8080/images/series/<series>/poster -o poster.jpg       # artwork (also seasons/<s>/poster, episodes/<e>/thumb)
curl -s -X POST localhost:8080/api/v1/items/<episode>/playback \
  -d '{"profile":{"protocols":["hls"],"packagers":["fmp4","mpegts"]}}'   # -> {"url": ..., "next_episode": {...}}
```
Progress, continue-watching, and resume work for episodes with the same calls as for
movies; `GET /api/v1/continue-watching` items carry `next_episode` for episodes.

## API conventions

`/api/v1/` is JSON only. Errors always look like
`{"error": {"code": "...", "message": "...", "details": {...}}}`; clients should branch on
`code`. Long operations return `202` with a job and are followed at the job's status
endpoint. `/video/` is the vod media handler and only answers to the signed links the playback endpoint
returns (valid for `MOSS_PLAYBACK_LINK_TTL`, default 6h; a signed link is not authentication), `/healthz` the health check; nothing else is
served yet.

## Mock server

`cmd/moss-mock` serves the whole `/api/v1` contract from fake in-memory data, for debugging
UI screens that real moss only reaches slowly (hours-long scans, queued or failing jobs, a
40 000 item library). It runs the real job runner with scripted scan and metadata jobs, never
touches a database or library root, and is not linked into `cmd/moss`.

```
go run ./cmd/moss-mock --scenario slow-scan --speed 20
```

Flags (env `MOSS_MOCK_ADDR`, `_SEED`, `_SPEED`, `_SCENARIO` give the defaults): `--addr`
(`127.0.0.1:8081`), `--seed` (same seed, same ids and titles), `--speed` (multiplier for fake
durations), `--scenario`, `--libraries` (25, alternating movies and shows), `--items-per-library`
(300, so a list takes several pages).

The mock serves `GET` and `PATCH /api/v1/admin/config` from fake settings state, and the seven
runtime-writable settings (`MOSS_JOB_CONCURRENCY`, `MOSS_JOB_LOG_ENTRIES`, `MOSS_LOG_LEVEL`,
`MOSS_TRANSCODE_MAX_STREAMS`, `MOSS_TRANSCODE_MAX_CONCURRENT`, `MOSS_PLAYBACK_LINK_TTL`, and
`MOSS_TRANSCODE_WORK_DIR`, which applies at the next restart) can
be changed with `PATCH /api/v1/admin/config` from a loopback address; `POST /__mock/reset`
restores them.

Scenarios: `healthy`, `slow-scan`, `scan-fails`, `metadata-provider-down`, `disk-nearly-full`,
`many-streams`, `empty-server`, `first-run`. Switch at runtime with `POST /__mock/scenario`, change speed
with `POST /__mock/speed`, `POST /__mock/reset`, start a scripted job with `POST /__mock/jobs`;
`GET /__mock/` lists them with curl examples. The mock answers `GET /api/v1/admin/metrics` with a
synthetic series that follows the same `window` and `step` rules, whatever the scenario. It answers
`GET /api/v1/admin/streams` with as many fixture sessions as the scenario counts, cycling through a
direct play, a transcode and an idle episode; the direct play and the episode name a client. It answers
`GET /api/v1/admin/fs` from a fixed fake tree (`/srv/media` and friends), with the error cases
(`/srv/notes.txt`, `/srv/private`, a missing path). Point KOW at it with
`MOSS_URL=http://127.0.0.1:8081`. A contract test (`internal/mock/server`) fails when the mock
does not serve a spec route or a response does not validate against the spec.

## Development and testing

`go test ./...` runs the suite against in-memory SQLite and needs nothing else. The store
tests can also run against Postgres, which is how a Postgres-only portability bug gets caught.
Start a throwaway server and point the suite at it:

```sh
docker run -d --rm --name moss-test-pg -e POSTGRES_PASSWORD=moss -e POSTGRES_DB=moss \
  -p 127.0.0.1:55432:5432 postgres:17
export MOSS_TEST_POSTGRES_DSN='postgres://postgres:moss@127.0.0.1:55432/moss?sslmode=disable'
go test -count=1 -p 1 ./...
docker rm -f moss-test-pg
```

Each test gets its own schema (`moss_t_*`), migrated on open and dropped when the test ends,
so `-p 1` is only there to keep packages from contending for the server. The helper is
`internal/platform/db/dbtest`.
