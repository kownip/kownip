# kownip

kownip is the media server and API for libraries, metadata, accounts, playback,
and watch state. It is a Cargo workspace: the library crates under `crates/`,
and the `moss` package at the root, which holds the app and the HTTP server
(`src/`), the server binary `moss` (`src/main.rs`) and the offline-development
binary `tmdb-stub` (`src/bin/tmdb-stub.rs`). It began as a port of a Go server; that code is gone
and is kept at the git tag `go-final`.

## Requirements and build

Use the Rust toolchain pinned in `rust-toolchain.toml`, including rustfmt and
clippy. `make check` also needs ffmpeg and vod's test media, which it copies
from `~/.cache/kownip-vod` (`crates/vod/tests/README.md`).

```bash
cargo build --locked --release      # target/release/moss
make check                          # fmt, clippy, tests, boundary checks
make vod-check                      # the heavy vod gate; needs vod-test (VOD_TEST=<path>)
```

Run `target/release/moss --help` for the command-line options.

## Configuration

Every setting is in the settings registry (`crates/config/src/registry.rs`).
For each setting, kownip uses the first of these that has a value:

1. the stored value, set in the admin portal (source `file` or `stored`)
2. an environment variable `KOWNIP_<AREA>_<NAME>` (source `env`)
3. the default

Five settings are read-only and can be set only by environment variable,
because kownip needs them before it can open the store:

| Variable | Meaning |
|---|---|
| `KOWNIP_SERVER_HTTP_ADDR` | Address kownip listens on. |
| `KOWNIP_SERVER_DATA_DIR` | Data directory. |
| `KOWNIP_SERVER_DB_DRIVER` | `sqlite` (default) or `postgres`. |
| `KOWNIP_SERVER_DB_DSN` | Database DSN. Default: `<data dir>/moss.db`. |
| `KOWNIP_SERVER_CONFIG` | Path of the settings file. Default: `<data dir>/settings.toml`. |

All other settings can be changed in the admin portal (or with `PATCH` on the
settings API):

- **Plain settings** are saved in the settings file, a TOML file with one table
  per page (for example `[playback]`, `link_ttl = "6h"`). kownip reads it once at
  start and writes it on each change (mode 0600). A bad file stops the start
  and the error names the key.
- **Secrets** (for example the TMDB API key) are saved in the database and are
  never shown again.
- **Start-up settings** (web dir, segment duration, metadata language and
  country, ffmpeg path, cache size, media cache size, session TTL, max age,
  secure cookie, HTTPS and acquisition) are read once at start. After a change
  the API reports `restart_required` until kownip restarts.

`KOWNIP_PLAYBACK_MEDIA_CACHE_BYTES` (default 1 GiB) caps the memory that
parsed media files keep between requests. The files used least recently go
first; a file that alone needs more is still played and is the only one kept.
A 24-hour file can need several hundred MB.

On the first start after an upgrade, kownip moves plain settings it finds in the
database rows into the settings file and keeps the secrets in the database.

### Acquisition

kownip is a media server for the libraries you have. It can also find and
download new media: requests, indexers, download clients and monitoring. This
is off by default.

To turn it on, set `KOWNIP_ACQUISITION_ENABLED=true`, or change the setting in
the admin portal. Then restart kownip.

While it is off:

- None of it runs, and its API routes answer 404. `GET /api/v1/server` says
  `acquisition: false`.
- kownip keeps your requests, indexers, download clients and history. They are
  there again when you turn it on.
- The app shows only the titles and episodes that kownip has. It does not search
  the metadata providers for others.
- A `.strm` export holds all files.
- Files that stream on demand from Usenet or torrents do not play.

On the first start after an upgrade, kownip turns acquisition on if the database
has an indexer or a download client and you made no choice. It saves this in the
settings file. An explicit `false` stays off.

### HTTPS

kownip can serve HTTPS and HTTP/2 on a second port, with your own certificate.
It creates no certificates. A proxy in front of kownip that serves HTTPS works
as before and needs none of this.

| Setting | Default | Meaning |
|---|---|---|
| `KOWNIP_SERVER_TLS` | `false` | Serve HTTPS. The HTTP port stays on. |
| `KOWNIP_SERVER_TLS_PORT` | `8443` | The HTTPS port, on the host of `KOWNIP_SERVER_HTTP_ADDR`. |
| `KOWNIP_SERVER_TLS_CERT` | | Certificate chain, a PEM file (absolute path). |
| `KOWNIP_SERVER_TLS_KEY` | | Its private key, a PEM file without a password (absolute path). |
| `KOWNIP_SERVER_TLS_REDIRECT` | `false` | Send clients of the HTTP port to HTTPS. |

All of them apply after a restart. A renewed certificate does not need one:
kownip reads both files again every minute, and keeps the old pair until the new
one fits. `GET /api/v1/admin/server/tls` shows the certificate in use and the
last problem.

- **A wrong setup** (a missing file, a key that does not fit, a port in use) is
  refused when you save it in the admin portal. At start it stops kownip, and
  the error names the setting and the file. To start without HTTPS, do what the
  error says: set `tls = "false"` under `[server]` in the settings file, or
  `KOWNIP_SERVER_TLS=false` when the environment turned it on. The settings file
  wins over the environment.
- **Passkeys** need a certificate that the browser trusts, and a public URL that
  is the HTTPS address with its port, such as `https://media.example.com:8443`.
- **The redirect** does not apply to `/healthz`, to this computer and to trusted
  proxies. It does apply to links that other apps have (`/x/`, `/dav`, `.strm`
  files): an app that does not follow a `308`, or does not trust the
  certificate, needs an `https://` base URL first. It goes to the same host when
  that is a name in the certificate or the server's IP address, else to the
  public URL.

The TMDB key: kownip uses the key you saved in the admin portal, then
`KOWNIP_METADATA_TMDB_API_KEY`; without one it uses its built-in key when it
has one; with neither, TMDB lookups are skipped.

The playback signing key is new on each start and is not stored, so playback
links from before a restart stop working.

The first admin is created at the first-run screen (`POST /api/v1/auth/setup`).
That endpoint is open while no user exists and closes after the first one.

## Database

A standalone instance uses SQLite (`KOWNIP_SERVER_DB_DRIVER=sqlite`, the default), stored
at `<data dir>/moss.db` unless `KOWNIP_SERVER_DB_DSN` says otherwise. Postgres is
supported by the code but is reserved for a future clustered deployment; see
issue #4.

## Backup

Stop kownip, then copy the whole data directory. It holds the database
(`moss.db`) and `settings.toml`. Both are needed: the file holds the plain
settings and the database holds the secrets. If you moved either with
`KOWNIP_SERVER_DB_DSN` or `KOWNIP_SERVER_CONFIG`, copy those paths too.

## Layout

```
Cargo.toml, Cargo.lock, rust-toolchain.toml
crates/             the library crates, one per feature area (moss-platform at
                    the bottom; moss-mock holds stand-ins for tests and
                    offline development)
src/lib.rs          the app and the HTTP server (`moss` package)
src/main.rs         the `moss` server binary
src/bin/            extra binaries (tmdb-stub)
tests/              integration tests and their fixtures (tests/fixtures)
benches/            benchmarks (`cargo bench`)
examples/           small runnable programs (`cargo run --example parse_name`)
migrations/         SQL migrations, embedded into the binary
api/openapi.yaml    the HTTP API spec (the web app pins a copy of it)
testdata/           probe and TMDB JSON used by tests
scripts/            boundary checks run by `make check`
docs/               notes; the code is the source of truth
```

## Tests

`cargo test` runs the unit and integration tests on SQLite. The contract gate
(`cargo test --lib spec_gate`) sends a request for every operation of
`api/openapi.yaml` through the router and checks each answer against it.
`app::contract_tests` need `KOWNIP_TEST_CORPUS` pointing at the absolute
`crates/vod/tests/corpus/files` directory:

```bash
KOWNIP_TEST_CORPUS="$PWD/crates/vod/tests/corpus/files" cargo test --lib app::contract_tests
```

Postgres tests are separate: start a disposable Postgres database and set
`KOWNIP_TEST_POSTGRES_DSN`, then run `cargo test -p moss-platform db::tests`.

## Offline development: the TMDB stub

`crates/mock/` (moss-mock) holds the fake TMDB API and a canned vod engine.
Crates take it as a dev-dependency; moss turns it on with `--features mock`, and product code must not use it
(`scripts/check-mock-boundary.sh`).

```bash
make tmdb-stub                                   # builds target/debug/tmdb-stub
target/debug/tmdb-stub -addr 127.0.0.1:18090     # serves a small catalogue
KOWNIP_METADATA_TMDB_BASE_URL=http://127.0.0.1:18090/3 KOWNIP_METADATA_TMDB_API_KEY=any target/release/moss
```

From the workspace root, `./dev offline` starts the stub, kownip (on a throwaway
copy of the data), and the web app together.

## Credits / Third-party code

- **InfiniDysk** (MIT, `LICENSES/infinidysk-MIT.txt`): parts of `moss-usenet` and
  `moss-par2` are derived from InfiniDysk (each file carries its source path
  and revision in its header):
  - `crates/usenet/src/`: `nntp/` (`mod.rs`, `article.rs`, `breaker.rs`,
    `client.rs`, `connection.rs`, `downloads.rs`, `metrics.rs`, `missing.rs`,
    `pool.rs`, `resolve.rs`, `tls.rs`, and `tests/`), `nzb.rs`, `layout.rs`,
    `reader/` (`mod.rs`, `cache.rs`, `gaps.rs`, `tests.rs`), `archive/`
    (`mod.rs`, `crypt.rs`, `member.rs`, `rar.rs`, `sevenzip.rs`,
    `tests/rar.rs`), `plan/` (`mod.rs`, `archive.rs`, `names.rs`), and
    `testkit/` (`mod.rs`, `corpus.rs`, `server.rs`).
  - `crates/par2/`: `src/` (`lib.rs`, `field.rs`, `plan.rs`, `repair.rs`,
    `verify.rs`) and `tests/` (`par2.rs`, `plan.rs`, `repair.rs`, `verify.rs`).
- **usenet-rs** (MIT, `LICENSES/usenet-rs-MIT.txt`): the yEnc SIMD kernels in
  `crates/usenet/src/yenc/` (`simd.rs`, the SIMD data loop in `mod.rs`, and
  the kernel agreement tests in `tests.rs`).
- **SharpCompress** (MIT, `crates/usenet/src/archive/testdata/LICENSE-SharpCompress.txt`):
  archive test fixtures in `crates/usenet/src/archive/testdata/`.
