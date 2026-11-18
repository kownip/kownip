# moss

moss is the media server and API for libraries, metadata, accounts, playback,
and watch state. It is a single Rust package: the library in `src/`, the server
binary `moss` (`src/main.rs`), and the offline-development binary `tmdb-stub`
(`src/bin/tmdb-stub.rs`). It began as a port of a Go server; that code is gone
and is kept at the git tag `go-final`.

## Requirements and build

Use the Rust toolchain pinned in `rust-toolchain.toml`, including rustfmt and
clippy. The package depends on the sibling `../vod` checkout (`vod` crate, by
path), so check out `vod` next to this repository before building.

```bash
cargo build --locked --release      # target/release/moss
make check                          # fmt, clippy, tests, boundary checks
```

Run `target/release/moss --help` for the command-line options. Configuration
is by `MOSS_*` environment variables.

## Database

A standalone instance uses SQLite (`MOSS_DB_DRIVER=sqlite`, the default), stored
at `<data dir>/moss.db` unless `MOSS_DB_DSN` says otherwise. Postgres is
supported by the code but is reserved for a future clustered deployment; see
issue #4.

## Layout

```
Cargo.toml, Cargo.lock, rust-toolchain.toml
src/lib.rs          the library; one folder per feature
src/main.rs         the `moss` server binary
src/bin/            extra binaries (tmdb-stub)
src/mock/           stand-ins for tests and offline development (feature `mock`)
tests/              integration tests and their fixtures (tests/fixtures)
benches/            benchmarks (`cargo bench`)
examples/           small runnable programs (`cargo run --example parse_name`)
migrations/         SQL migrations, embedded into the binary
api/openapi.yaml    the HTTP API spec (kow pins a copy of it)
testdata/           probe and TMDB JSON used by tests
scripts/            boundary checks run by `make check`
docs/               notes; the code is the source of truth
```

## Tests

`cargo test` runs the unit and integration tests on SQLite. Corpus-backed tests
need `MOSS_TEST_CORPUS` pointing at the absolute `vod/tests/corpus/files`
directory of the sibling vod checkout:

```bash
MOSS_TEST_CORPUS=/absolute/path/to/vod/tests/corpus/files cargo test --test scan_parity --test playback_parity
```

Postgres tests are separate: start a disposable Postgres database and set
`MOSS_TEST_POSTGRES_DSN`, then run `cargo test platform::db::tests`.

## Offline development: the TMDB stub

`src/mock/` holds the fake TMDB API and a canned vod engine. It is compiled
only for tests or with `--features mock`, and product code must not use it
(`scripts/check-mock-boundary.sh`).

```bash
make tmdb-stub                                   # builds target/debug/tmdb-stub
target/debug/tmdb-stub -addr 127.0.0.1:18090     # serves a small catalogue
MOSS_TMDB_BASE_URL=http://127.0.0.1:18090/3 MOSS_TMDB_API_KEY=any target/release/moss
```

From the workspace root, `./dev offline` starts the stub, moss (on a throwaway
copy of the data), and kow together.
