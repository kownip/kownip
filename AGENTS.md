# Notes for agents working in this repo

Also read `../AGENTS.md` (the folder above this repo): it holds the rules shared by all kownip projects. It points to notes (delegation, git/worktrees/commits) to read when the task needs them.

This is the one kownip repo: moss (Cargo workspace: the top crate at the root plus `crates/`, see `README.md`),
the vod engine in `crates/vod/`, and the web app in `kow/`. `kow/` and `crates/vod/` have their own `AGENTS.md`. Agent skills, notes and profiles are in
`.agents/`. Build and test with
cargo; the gate for moss changes is `make check` (UI-only changes in `kow/` run `kow/`'s checks instead; `./dev`, `scripts/dev/`, and docs need no test suite). `./dev` (at the root; helpers in `scripts/dev/`) runs the stack on
the data in the parent folder.

## Rules that bite

- **No Go.** The Go implementation was removed; it lives at the git tag
  `go-final` (`git show go-final:<path>`). Comments that cite `internal/...`,
  `cmd/...` or `parity/...` paths point into that tree.
- **`moss-mock` (`crates/mock/`) is not product code.** Other crates take it only as a
  dev-dependency; moss also turns it on through its `mock` feature for `src/bin/tmdb-stub.rs`.
  A crate's `testing` feature (test helpers) is turned on only from `[dev-dependencies]`.
  `scripts/check-mock-boundary.sh` enforces this.
- **vod goes through `moss-vodengine` (`crates/vodengine/`).** It is the only crate that depends on
  `vod` (`scripts/check-vod-boundary.sh`). VM1 in `TODO.md` has the rest of vod's move. Run `make vod-check` for a change there.
- **`api/openapi.yaml` is the spec** and is embedded into the binary. kow generates its types from it
  (`npm run gen:api` in `kow/`); there is no copy to update.
- **Migrations** are in `migrations/` and embedded in `crates/platform/src/db/migrate.rs`
  (`MIGRATIONS`). `0001_baseline.sql` is frozen and so is every merged migration: a server that
  updates itself on every build has already recorded it, and a test pins its checksum. A schema
  change adds the next numbered file (`0002_<what>.sql`), registers it in `MIGRATIONS`, and
  pins its checksum in `FROZEN` in `migrate_tests.rs` (the test prints the line). Write SQL that
  SQLite and Postgres both accept; see the module docs in `migrate.rs`. If the change touches a
  table in the seed, update `.secrets/moss-seed/seed.sql` too.
- Fixtures under `tests/fixtures/` were produced by the Go server (the oracle
  at `go-final`). Do not regenerate them from Rust.

## Work queue

`TODO.md` and `docs/backlog.md` (flow in the git notes). `docs/design-rules.md` keeps the API
and storage rules that outlive any task. Most `*.md` files are git-ignored (internal
docs stay local). `.gitignore` lists the ones that are tracked, this file included.

## The public site

`../kownip-site/` (its own repo) is kownip.com: the site users go to for information about the kownip
server and its docs (install, setup, configuration, guides, under `/docs/`). User docs live there, not
in this repo's `docs/`.

## Git worktrees

Common worktree rules (which tools to use, where worktrees live, closing) are
in `.agents/notes/git-and-flow.md`. Project-specific:

- **Clean up a finished worktree.** When its branch is merged into `main` and pushed, remove the worktree and
  delete the branch in the same session. Check `git status` in it first: if it has uncommitted or unmerged work,
  keep it and tell the user.
- A worktree needs no sibling symlinks: vod is in the repo.
- Parallel agents each get their own worktree and branch, and stay inside the
  files they were assigned.
