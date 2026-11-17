# moss

moss is the media server and API for libraries, metadata, accounts, playback,
and watch state. This checkout contains the Rust server port alongside the Go
implementation used as a compatibility oracle and for the existing mock/stub
development services. The normal development stack has not been switched to
the Rust server.

## Requirements and build

Use the Rust toolchain pinned in `rust-toolchain.toml`, including rustfmt and
clippy. The Rust workspace depends on the sibling `../vod` checkout at the
matching `rust-port` commit; check out the corresponding Rust port in both
repositories before building.

```bash
cargo build --locked --release -p moss-server
```

The server executable is `target/release/moss`. Use `--help` to inspect its
current command-line options. `make rust-build` is the reproducible release
build gate; `make rust-check` runs formatting, clippy, workspace unit tests,
Go-test accounting, and the vod import-boundary check.

## Additional validation

Corpus-backed tests are separate from `rust-check`. Run the scan and playback
parity tests with `MOSS_TEST_CORPUS` pointing at the absolute
`vod/tests/corpus/files` directory in the sibling vod checkout:

```bash
MOSS_TEST_CORPUS=/absolute/path/to/vod/tests/corpus/files cargo test --locked -p moss --test scan_parity --test playback_parity
```

Those tests compare Rust behavior with the Go implementation and require the
pinned corpus.

Postgres integration tests are also separate. Start a disposable Postgres
database and set `MOSS_TEST_POSTGRES_DSN` to its connection string when running
the database tests:

```bash
MOSS_TEST_POSTGRES_DSN='postgres://user:password@localhost/database' cargo test --locked -p moss platform::db::tests
```

The black-box Go parity replay lives under `parity/`; see
[`parity/README.md`](parity/README.md) for its `uv` commands and database setup.
It runs the Go oracle and Rust server against recorded scenarios. Go mock and
stub services remain part of the existing development stack.
