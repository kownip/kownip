# moss parity harness

Black-box recorded-response check for the Go-to-Rust port (plan section 6). One
fixed, ordered request list runs against a fresh moss server; the answers are
recorded from the Go oracle and replayed against another binary, compared byte
for byte after a small set of value normalisations.

Nothing here is part of moss itself: it only speaks HTTP to a binary given on
the command line.

## What a run does

For every run (`record`, `replay`, `fixtures`):

1. Recreates a run directory under `$TMPDIR/moss-parity/<db>` and copies a
   fixture library out of `vod/tests/corpus/files` (the corpus is never
   written to):
   - a movies library with an MP4 with two audio tracks, an MKV with
     subtitles, an MKV without, an MP4 with a variable frame rate, a
     deliberately broken "video" (a `.vtt` copy, so the probe fails) and one
     title the TMDB stub does not know;
   - a shows library with two `Breaking Bad` episodes;
   - an `import/` folder for the library-import endpoints;
   - a tiny web app for `/app/`.
2. Starts `cmd/tmdb-stub` and the moss binary under test with fixed secrets and
   a deterministic configuration: `MOSS_SIGNING_KEY`, `MOSS_SETUP_CODE`,
   `MOSS_TMDB_BASE_URL`, `MOSS_WEB_DIR`, `MOSS_FFMPEG_PATH=""` (transcoding
   off: remux-only keeps segment bytes stable), `MOSS_TASK_WORKERS=1` (fixed
   task order), `MOSS_SESSION_IDLE=24h`/`MOSS_SESSION_DROP=72h` (playback
   sessions do not expire mid-run).
3. Runs `scenario.yaml` with a real HTTP client: no redirect following, no
   cookie jar, SSE read partially and then dropped.
4. Writes `recording.json`: per request the method, the normalised path, the
   status, an allowlisted set of headers and the body.

`wait` and `wait_jobs` steps poll until a background job finishes; they are not
recorded, so no timing ends up in the recording. Some steps exist only to
remove a race from the oracle itself: `wait for the startup metadata changes
task` (a text match on the public `/metrics` scrape, because the jobs API needs
a session and there is none before setup) and `wait for the metrics sampler`
(the sample must have been taken while the five playback sessions are live, or
the averaged `streams` count would depend on when the sampler's first tick
landed). Both are needed for the same recording to replay clean against Go.

## Commands

All from this folder, with `uv`. The Go oracle is built per
`docs/rust-port-handoff.md` section 4:

    cd ..                     # worktree root
    go build -o /tmp/moss-go ./cmd/moss
    go build -o /tmp/tmdb-stub-go ./cmd/tmdb-stub

    cd parity
    uv run moss-parity record  --moss-bin /tmp/moss-go --stub-bin /tmp/tmdb-stub-go \
        --out recordings/sqlite
    uv run moss-parity replay  --moss-bin <binary> --stub-bin /tmp/tmdb-stub-go \
        --recording recordings/sqlite --out /tmp/replay
    uv run moss-parity coverage --recording recordings/sqlite
    uv run moss-parity diff     recordings/sqlite /tmp/replay

`replay` exits 0 and prints `allowances applied: ...` and `clean: N requests
match`, or prints every differing request and exits 1. It removes its own
recording unless `--keep-replay` is given.

### Approved differences (`allowances.yaml`)

Recordings are the oracle and are never edited. The differences the port is
allowed to have are declared in `allowances.yaml` and applied by the replay;
an entry relaxes exactly what it names, and `tests/test_allowances.py` proves
that. Three relaxations exist:

- `substitute-sqlite` — on the named database the request is compared against
  the *SQLite* recording of the same step instead (status, headers and body).
  Used for handoff O12: Go's `catalog.libraryCounts` answers 500 on Postgres
  and Rust answers as SQLite does, so the seven requests involved (the five
  library answers and the two metrics scrapes whose counters hold them) are
  compared with the SQLite recording. `--sqlite-recording` overrides where it
  is read from (default: `sqlite/` beside `--recording`).
- `ignore-error-message` — for an `invalid_json` response, `error.message` is
  blanked in both bodies, and the `Content-Length` that is that message's
  length is not compared. Every other key and the code must match (handoff
  section 2).
- `header-may-be-added` — `Content-Length` may be present in Rust when Go's
  recording has none; when both have it, the values must match (handoff O25).

`--no-allowances` compares strictly; `uv run moss-parity diff a b` (and
`--no-allowances`) ignore the file.

Postgres:

    uv run moss-parity pg up
    uv run moss-parity record --moss-bin /tmp/moss-go --stub-bin /tmp/tmdb-stub-go \
        --db postgres --out recordings/postgres
    uv run moss-parity replay --moss-bin <binary> --stub-bin /tmp/tmdb-stub-go \
        --db postgres --recording recordings/postgres --out /tmp/replay
    uv run moss-parity pg down

`--pg-dsn` overrides `postgres://postgres:moss@127.0.0.1:55433/moss_parity`.
Each run drops and recreates the `moss_parity` database inside the container
with `docker exec psql`.

Data-check fixtures (plan section 6), rebuilt from the Go oracle:

    uv run moss-parity fixtures --moss-bin /tmp/moss-go --stub-bin /tmp/tmdb-stub-go

Unit tests, and the end-to-end Go replay twice when the oracle paths are set:

    uv run pytest
    MOSS_PARITY_GO_BIN=/tmp/moss-go MOSS_PARITY_STUB_BIN=/tmp/tmdb-stub-go uv run pytest

## The transcode check (plan 9.3.3)

`transcode_check.py` starts Go moss and Rust moss with `MOSS_FFMPEG_PATH` set,
scans the same fixture, and asks for one 12 s movie at a forced transcode preset
(`quality: 720p`, which never falls back to a remux). It compares the playback
answer, the master and media playlists (ids and durations normalised), the init
segment's status and size, the first two segments' status, content type and size,
and ffprobe's codec and geometry for each segment prefixed with the init segment
(an fMP4 fragment alone has no track headers). Encoder bytes are not compared.

    uv run python transcode_check.py --go-bin /tmp/moss-go --rust-bin ../target/release/moss

## The performance check (plan 9.5)

`perf_check.py` starts Go moss and Rust moss over copies of one database and
times six requests with `ab` (2000 requests each at concurrency 1, 16 and 64,
keep-alive, the session cookie), sampling the process's peak RSS throughout.
The catalog is written once by `gotools/seedcatalog` — the search benchmark's
corpus (10k movies, 2k series, 100k episodes = 110k titles) with every file
marked probed as a scan leaves it, and the search index built — and one real
12 s file is scanned in through the API so playback, the master playlist and a
segment exist. The default `GET /titles` sort is measured at concurrency 1 only:
its correlated `playable` EXISTS is planned from `video_files_owner(owner_kind)`
on both servers, so it scans all 100k episode rows per series and takes seconds
per request.

    go build -o /tmp/seedcatalog ./parity/gotools/seedcatalog
    rm -f /tmp/perf/seed/moss.db && /tmp/seedcatalog -db /tmp/perf/seed/moss.db
    cd parity
    uv run python perf_check.py --go-bin /tmp/moss-go --rust-bin ../target/release/moss

It writes `/tmp/perf/results.json` and prints one line per measurement. The
session cookie, the library and the movie ids are per server; nothing about a
server's answer is compared, only its throughput and latency.

At concurrency 1 one pass is noisy (a playback answer is under a millisecond
and `ab`'s percentiles are whole milliseconds), so the c1 halves are measured
with `perf_c1.py`: both servers up at once, five interleaved passes, median per
line. It prints Go, Rust and the ratio, and writes `/tmp/perf/results-c1.json`.
The default titles sort is in both scripts; it gets a request count Go can
answer (`5` per round here, `20` in `perf_check.py`) because one Go answer is
about 12 s.

    uv run python perf_c1.py --go-bin /tmp/moss-go --rust-bin ../target/release/moss

## Data checks (plan 9.2)

`tests/test_realdb.py` runs the developer's real database copy under both
servers and compares every answer (health, info, libraries, two title pages per
library, a movie, a series with its seasons, three searches, continue-watching,
the dashboard without its process resources). It never opens the original: it
copies `moss.db` and `images/` to a temporary directory, adds a parity
administrator and session with `gotools/seedadmin` (through Go's users store),
copies that directory twice, and starts Go moss on one copy and Rust moss on the
other.

    MOSS_PARITY_REAL_DB=/Users/littlerandom/development/kownip/.data/moss.db \
    MOSS_PARITY_GO_BIN=/tmp/moss-go MOSS_PARITY_MOSS_BIN=../target/release/moss \
    uv run pytest tests/test_realdb.py -q

`tests/test_handover.py` proves rollback safety: one server writes (setup, a
user, a library and its scan, a progress write), then the other reads it back
(libraries, titles, a movie, progress, continue-watching, the session cookie
and a fresh sign-in with the stored password), in both directions. The
`schema_migrations` rows must be identical before and after the second server
starts, so it applies no migration. On SQLite it always runs; on Postgres with
`MOSS_PARITY_HANDOVER_PG=1`, which creates a throwaway database in the parity
container per direction:

    MOSS_PARITY_GO_BIN=/tmp/moss-go MOSS_PARITY_MOSS_BIN=../target/release/moss \
    MOSS_PARITY_HANDOVER_PG=1 uv run pytest tests/test_handover.py -q

Both need a media corpus for the scan: `MOSS_TEST_CORPUS` (default: the vod
tree's `tests/corpus/files`). The Postgres half also needs the parity container
(`uv run moss-parity pg up`) and `docker exec` access to it.

The harness runs the binary with `MOSS_LOG_LEVEL=error`; set
`MOSS_PARITY_LOG_LEVEL=info` (or `debug`) to get its startup and request lines
in `logs/moss.log` while diagnosing a run. It changes no answer except the
`MOSS_LOG_LEVEL` value the admin config request reports.

## What is compared

Everything the server sends, except:

- **Ids, tokens, cursors.** Every distinct UUID, long lowercase hex run (32-hex
  user and role ids, 64-hex session tokens) and long base64url token (signed
  `/video` links, cursors, session tokens) becomes `id#N`, numbered left to
  right in order of first appearance across the whole run, consistently in
  bodies, headers and the recorded request path. Lookups that consume those ids
  later in the scenario (following a signed link, a cursor) prove the ids are
  consistent in a run.
- **Timestamps.** RFC 3339 timestamps and HTTP dates become `<timestamp>` after
  being parsed and checked against the run window. A future timestamp becomes
  `<timestamp:future+<hours>h>` (so a changed playback-link TTL or session
  lifetime shows up); a timestamp outside every allowed bound fails the run
  instead of being hidden.
- **`ETag`.** A strong ETag must equal `sha256(body)` (otherwise the run
  fails); it is recorded as `"sha256(body)"`. Weak ETags (`W/"…"`, from
  `RevalidateVersion`) become `weak#N` by first appearance. A 304 must carry the
  `If-None-Match` value the client sent.
- **`Content-Length`.** Must match the raw body, then recorded as the length of
  the normalised body (ids and timestamps differ in length between runs).
- **Bodies over 128 KiB.** Recorded as `sha256` and size (`openapi.yaml`,
  `openapi.json`).
- **Binary bodies.** Recorded as `sha256` and size (segments, posters, thumbs).
- **Metric values.** `/metrics` keeps every metric name, type, label key and
  label value; values become `<num>`. Process numbers, request durations and
  histogram buckets are state, not contract.
- **Chosen numbers.** Steps list JSON keys whose values are process-dependent:
  `uptime_s`, memory and disk bytes, `duration_ms`, CPU percentages.
- **Item order where Go leaves it unspecified.** `sort=rating_desc` and
  `sort=added_desc` break ties with a random id (and the default `/titles`
  order is `added_desc`), so list items are sorted by `title`/`name`/`username`
  before the body is compared. The items themselves are compared in full, and
  detail endpoints (one object, not a list) stay byte-exact. Pagination is only
  recorded on sorts whose key is unique (`sort=title`, the users list), since
  a page split on a random tiebreak would move items between pages.

Not compared at all: response header order, `Date`, `Last-Modified`, transfer
encoding, SSE heartbeats (the stream body is recorded as far as it was read).

## Files

- `scenario.yaml` — the request list (see the comment at the top; `wait`,
  `wait_jobs`, `save`, `check`, `stream`, `canonical_sort`, `numbers`).
- `scenario-fixtures.yaml` — the short list that fills the SQLite fixture.
- `recordings/sqlite/recording.json`, `recordings/postgres/recording.json` —
  the Go oracle's answers.
- `fixtures/` — data checks:
  - `sqlite/moss.db`, `sqlite/browse-search.json`: a database written by Go
    moss and the raw browse/search answers on it;
  - `passwords.json`: argon2id hashes from Go's password code with the
    passwords that must verify and the ones that must not;
  - `search-fold.txt` (one `<code point hex> <folded utf-8 hex>` line per
    scalar value whose folded form differs) and `search-fold.txt.sha256`
    (SHA-256 of the full table, all 1,112,064 scalar values, plus the counts);
  - `signed-links.json`: signed-link vectors from
    `internal/playback/signedlink` and session-token hashes from
    `internal/accounts/users.hashToken`.
- `gotools/` — small `package main` programs. `pwcheck`, `folddump` and
  `linkvectors` call moss's real unexported functions (`hashPassword`,
  `verifyPassword`, `fold`, `hashToken`) through `//go:linkname`, from inside
  the module, so no fixture is reimplemented. `seedadmin` adds a parity
  administrator and session to a database copy through Go's users store, for
  the real-database comparison.

## Known behaviour worth a decision

- **Postgres: `GET /api/v1/libraries/{id}` (and `PATCH`, and the create
  response path) answers 500 at `a95712f`.** `catalog.libraryCounts` appends
  `WHERE … ORDER BY` without `db.Rebind`, so Postgres sees `?` and rejects the
  query (`syntax error at or near "ORDER"`). The Postgres recording captures
  the 500 as the oracle's answer, with `expect_status_db` marking it. Decide
  whether the port keeps the bug or fixes it in both trees.
- **`GET /api/v1/tasks/{id}` and `POST /api/v1/tasks/{id}/retry` are only
  reached with 404**: a finished task's row is deleted, and the fixture scan
  finishes too fast to catch one running. The same applies to the four job
  control routes, which are only reached with 409 on a finished job.
- **`/images/…/logo` and `/images/seasons/{id}/poster` are only reached with
  404**: the TMDB stub has no logo or season artwork.
- `GET /api/v1/admin/queue/logs/stream` is recorded with an empty body: no
  task is running when it is opened. Its SSE framing is covered by the job log
  stream, which streams stored lines and the `end` event and then closes.

## Adding a step

Append to `scenario.yaml`; re-record both databases; replay twice against Go
and require `clean`. A step has `name`, `method`, `path` (`{var}` expands from
`save`), `as: admin|user|anon`, `auth: bearer|cookie`, `headers`, `json` or
`raw`, `stream`, `save` (`json:`, `header:`, `header?:`, `url:dir:json:`,
`url:file:json:`, `text`, `lines.first`), `expect_status`,
`expect_status_db`, `check` (`equals`, `not_equals`, `is_null`),
`canonical_sort`, `numbers`, `normalize: prometheus`, `wait`, `wait_jobs`,
`sleep`, `note`.

A `wait` polls `path` until its condition holds: `json` with `equals`, `in` or
`not_null` (or `list`), or `body_contains` for a text body that is not JSON.
`timeout_s` and `interval_s` bound it. `wait_jobs` polls `/api/v1/jobs` until
the jobs of one `kind`/`key` have finished, so it needs an `as:` with a session.
The replay also proves a recording against Go itself with `--no-allowances`,
which compares strictly (on Postgres Go's own O12 answers are the 500s the
recording holds, so the allowances must be off for that check).

## The scan row comparison (step 5)

`dump_scan.py` is not part of the request replay. It is how the Go-vs-Rust
scan comparison's oracle was made: point the Go server at a temp data dir and
a temp library of four corpus files (an MP4, an MKV, an MKV with subtitles and
an MP4 with two audio tracks, copied out of `vod/tests/corpus/files`), create
the library, start its scan, wait for the job to complete, stop the server and
run

    python3 parity/dump_scan.py <temp-data>/moss.db > crates/moss/tests/fixtures/scan_rows_go.json

The dump holds the libraries, movies, series/seasons/episodes, video files and
tracks the scan wrote, with random ids, timestamps, the file version and the
library root path left out. `crates/moss/tests/scan_parity.rs` scans the same
files through the Rust code (the real vod adapter and the O13 locator) and
requires the same dump; set `MOSS_TEST_CORPUS=<vod>/tests/corpus/files` to run
it. Re-record the fixture if the scan or the probe changes.
