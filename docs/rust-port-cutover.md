> **Historical.** Written while the Rust server was ported from Go. The Go code and the `parity/` harness are gone (git tag `go-final`); the crate layout and commands below predate the single-package layout. Read the code and `README.md` for the current state.

# Cutover: running the Rust moss in the kownip stack

Written 2026-11-16 (step 9.7). **Nothing outside this worktree was changed.**
This file is the exact edit list for the developer-mode stack once the user
approves the switch; until then `./dev real` keeps running the Go binary.

The Rust server is drop-in: same `KOWNIP_*` environment, same data directory
(`moss.db`, `images/`), same ports, same Postgres DSN. Step 9.2's hand-over test
started Go over Rust-written data and Rust over Go-written data, in both
directions on SQLite and Postgres, with `schema_migrations` unchanged, so a
switch (and a rollback) is a binary swap.

## 1. `./dev` (line numbers are the file at the time of writing)

`/Users/littlerandom/development/kownip/dev` is a Node script that builds each
Go service with `go build` and restarts it on source changes. The moss service
becomes a cargo build; **`moss-mock` stays Go** until its port exists.

1. **`dev:151`** — `goBuild`'s only build line:
   `spawnSync('go', ['build', '-o', next, svc.pkg], { cwd: KOWNIP_DIR, ... })`.
   Generalise the function to either toolchain, for example:

   ```js
   function build(svc) {
     mkdirSync(BIN_DIR, { recursive: true })
     const next = svc.bin + '.next'
     const r = svc.rust
       ? spawnSync('cargo', ['build', '--release', '-p', 'moss-server'], { cwd: KOWNIP_DIR, encoding: 'utf8' })
       : spawnSync('go', ['build', '-o', next, svc.pkg], { cwd: KOWNIP_DIR, encoding: 'utf8' })
     if (r.status !== 0) { for (const l of (r.stderr + r.stdout).trim().split('\n')) out(svc.name, l); return false }
     if (svc.rust) {
       const built = join(KOWNIP_DIR, 'target', 'release', 'moss')
       if (!existsSync(built)) { out(svc.name, `no release binary at ${built}`); return false }
       cpSync(built, next)
     }
     spawnSync('mv', ['-f', next, svc.bin])
     return true
   }
   ```

   (`goBuild` is called in two places and renamed with it: `restartGo` and the
   initial build loop.)

2. **`dev:183-189`** — `watchMoss`'s `relevant` test and `IGNORED_DIRS`:
   watch `.rs`, `Cargo.toml` and `Cargo.lock` for the Rust service (and keep
   `.go`/`go.mod`/`go.sum` for the mock), and add `target/` to `IGNORED_DIRS`
   (`['data/', 'testdata/', 'docs/', '.git/', 'target/', 'node_modules/']`),
   or the watcher rebuilds on its own output.

3. **`dev:278`** — the real-backend plan entry:
   `{ name: 'moss', pkg: './cmd/moss', bin: join(BIN_DIR, 'moss'), cwd: KOWNIP_DIR, go: true, ... }`
   becomes `{ name: 'moss', rust: true, bin: join(BIN_DIR, 'moss'), cwd: KOWNIP_DIR, ... }`
   (drop `pkg`/`go`). `env` is unchanged: the Rust binary reads the same
   `KOWNIP_PLAYBACK_SIGNING_KEY`, `KOWNIP_SERVER_DATA_DIR`, `KOWNIP_SERVER_DB_DRIVER`, `KOWNIP_SERVER_DB_DSN`,
   `KOWNIP_SERVER_HTTP_ADDR`, `KOWNIP_SERVER_WEB_DIR`, `KOWNIP_TMDB_*`, `KOWNIP_TRANSCODE_FFMPEG_PATH`, etc.

4. **`dev:287`** — the mock entry keeps `pkg: './cmd/moss-mock'`, `go: true`
   and the Go build path. `./dev mock`, `./dev moss-mock` and every
   `mock:*` scenario are unaffected.

5. **`dev:310`** — the build-or-fail loop (`if (svc.go) { log('building …');
   goBuild(svc) ... }`) becomes `if (svc.go || svc.rust) { ... build(svc) ... }`,
   and the `watchMoss(svc)` call at the end of the same loop runs for the Rust
   service too (it already receives `svc`).

6. **`.dev/bin` refresh** — `.dev/bin/moss` is a stale Go binary from an earlier
   run. Delete it (or let the first `./dev real` overwrite it); the script
   copies the fresh build into place before starting.

7. The naming in the prompt (`restart moss`, `watch on`) needs no change; the
   service is still called `moss`.

## 2. kownip_regression (`/Users/littlerandom/development/kownip/kownip_regression`)

`harness/stack.ts` builds moss and the TMDB stub with `go build` in every run.
In the copy under `/tmp` the build was replaced by two prebuilt binaries and
both suites pass (Go and Rust); for the real repository the change is:

```ts
// Before
for (const name of ['moss', 'tmdb-stub']) {
  const build = spawnSync('go', ['build', '-o', path.join(this.dir, name), `./cmd/${name}`], { cwd: moss, encoding: 'utf8' });
  if (build.status !== 0) throw new Error(`building ${name}: ${build.stderr}`);
}

// After: the binary under test comes from the environment, the stub stays Go.
const mossBin = process.env.KOWNIP_BIN;   // e.g. moss/target/release/moss
const stubBin = process.env.STUB_BIN;   // the Go cmd/tmdb-stub build
if (!mossBin || !stubBin) throw new Error('KOWNIP_BIN and STUB_BIN must be set');
await cp(mossBin, path.join(this.dir, 'moss'));
await cp(stubBin, path.join(this.dir, 'tmdb-stub'));
// Both spawn() calls then pass this.dir (not `moss`) as cwd, because the cwd
// must exist and the copied binaries live beside it.
```

`KOWNIP_SRC`/`KOW_SRC` keep their meaning for `KOW_SRC` (Vite is started from
`kow/apps/app`); `KOWNIP_SRC` is then unused. `KOWNIP_VIDEO` is unchanged.

## 3. `moss-mock`

Stays Go for now. It is a UI dev tool, not moss functionality (handoff section
2), it is not part of any gate, and the Rust worktree does not port
`internal/mock`. `go.mod` therefore stays in the repository until both the mock
and `cmd/tmdb-stub` are ported (the stub is used by the parity harness and by
kownip_regression).

## 4. Documentation updates

- **Root `AGENTS.md`**: the gate line ("moss/vod: `go build ./... && go test
  ./..."") and the stack table. moss becomes `Rust (cargo)`, with
  `cargo build --release -p moss-server && cargo test --workspace` as its gate;
  `vod` stays Go in its table row until its own cutover; note that `moss-mock`
  and `cmd/tmdb-stub` are still Go and need `go` on PATH.
- **moss `README.md` and `AGENTS.md`**: the build/run section (`cargo build
  --release -p moss-server`, binary at `target/release/moss`, the same `KOWNIP_*`
  variables), the test gate (`cargo test --workspace`, 5 runs on SQLite and 2
  with `KOWNIP_TEST_POSTGRES_DSN` before calling a change done; the corpus tests
  need `KOWNIP_TEST_CORPUS`), the parity harness (`parity/README.md`, including
  `--no-allowances` for the Go-vs-recording check), and a pointer to this file
  and to `docs/rust-port-handoff.md`.
- `docs/PLAN.md` (cross-project): the moss line becomes the Rust server once the
  switch is made; the cutover checklist is this file.

## 5. Deleting the Go code (only after the user approves)

Nothing is deleted today: the Go tree at `a95712f` is the oracle the parity
harness compares against, and `parity/` re-records from it. When the stack runs
the Rust server everywhere **and** the user says to delete:

1. Keep, because they are still used: `parity/` (its `gotools/` programs are
   `package main` inside the module and call Go's real unexported functions),
   `cmd/tmdb-stub`, `internal/mock` + `cmd/moss-mock`, `go.mod`/`go.sum`/
   `go.work`, `testdata/probe/`, and the migrations under
   `internal/platform/db/migrations/` (the Rust code `include_str!`s them in
   place).
2. Delete the rest of the Go tree (`cmd/moss`, `api/` Go code, and
   `internal/` except `internal/mock`, `internal/catalog/metadata/tmdb/tmdbstub`
   if the parity harness stops using it, and `cmd/tmdb-stub`).
3. Re-record nothing: the recordings stay as the Go oracle's answers; they were
   recorded from the Go binary in the same tree.
4. `scripts/test-accounting.sh` compares Go test names; it can go with the Go
   tests, or stay as a historical record (it would then find nothing).

## 6. Rollback

The data is the contract, not the binary:

- **SQLite**: stop the Rust server, start the Go binary on the same data
  directory (`go build -o /tmp/moss-go ./cmd/moss` from the Go tree), keep the
  same `KOWNIP_PLAYBACK_SIGNING_KEY`. Sessions created by either server work on the other.
- **Postgres**: same, with the same `KOWNIP_SERVER_DB_DSN`.
- **Neither re-runs a migration on the other's data** (step 9.2.3:
  `schema_migrations` identical before and after the second server starts), and
  the search index built by one is accepted by the other (`EnsureSchema`
  reports no rebuild; step 6 proved the Go-built index is read as is).
- Known remaining differences to expect after a rollback (see
  `docs/rust-port-notes.md`): Go's `libraryCounts` returns 500 on Postgres for
  `GET`/`PATCH /api/v1/libraries/{id}` (O12), Go's `Content-Length` framing
  (O25), the 2-minute idle timeout (O26), and `invalid_json` message text.

## Commit order (added 2026-11-16 by the orchestrator)

moss's Rust workspace depends on `../vod/crates/vod` by path, and most of the
Rust vod port is still uncommitted in the vod worktree. Commit (and later merge)
vod's `rust-port` branch together with, or before, moss's `rust-port` branch.
Verify a clean checkout of both builds and passes `cargo test --workspace`
before cutting over.
