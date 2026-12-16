---
name: verify-library-access
description: "Formally verify per-user library access control and UI/cache invalidation across UserModal, moss access grants, search, catalog, images, playback, segments, acquisition, Watch Together rooms, and the event stream using TLA+, /statechart, Rust enforcement tests, and Vitest UI tests. Use before finishing any change to per-user library grants, route access guards, search visibility filtering, UserModal, or SSE cache invalidation."
---

# Verify Per-User Library Access

This skill verifies that users without access to a library cannot read, search, stream, download, warm, probe, or hold stale UI/cache entries for that library or any item inside it. It combines a bounded TLA+ state model checked by TLC (`docs/tla/LibraryAccess.tla`) with executable Rust enforcement suites (`moss`) and frontend UI/cache tests (`kow`).

**Sync commit:** `ade48014` *(update this commit SHA after committing changes covered below and confirming `scripts/check.sh` passes at the new commit)*

## When this skill applies

Run `git diff --name-only fa19900d..HEAD` (and `git status --short` for uncommitted edits). If any file in the **Coverage record** below changed, follow this skill before calling the change done.

## Coverage record

| Layer | Covered codebase files & symbols | What it verifies |
| --- | --- | --- |
| TLA+ model ([LibraryAccess.tla](../../../../docs/tla/LibraryAccess.tla), [LibraryAccess.cfg](../../../../docs/tla/LibraryAccess.cfg), [LibraryAccessBuggy.cfg](../../../../docs/tla/LibraryAccessBuggy.cfg)) | `kow/apps/app/src/admin/pages/UserModal.tsx`<br>`crates/accounts/src/access/mod.rs`: `set_user_libraries`, `set_library_access`, `libraries`, `allowed`<br>`crates/platform/src/identity.rs`: `visible`, `can_see`, `visible_libraries`<br>`src/server/events.rs`: `Feed::{warm_access, take, next}`<br>`kow/apps/app/src/events/refresh.ts`: `coveredBy`, `StreamRefresher`<br>`crates/acquisition/src/http.rs`: `Handler::resolve_title`, `title_acquisition` | Concurrent interleavings of `UserModal` saves, `/api/v1/admin/libraries/{id}/access` edits, rapid grant-then-revoke races, `/api/v1/events` SSE delivery (`access_prev` + `access_batches > 1`), React Query cache invalidation (`libraryKeys.all`, `searchKeys.all`, `titleKeys`, `progressKeys`), and catalog-ID refusal on `title_acquisition`. |
| Rust enforcement & isolation suites | `crates/accounts/src/access/tests.rs`: `library_grants_decide_visibility`<br>`src/server/app_tests_enforce.rs`: `grants_make_libraries_visible_and_playable`, `exhaustive_library_access_upheld_across_all_surfaces`<br>`src/server/events.rs`: `feed_notifies_both_granted_and_revoked_users_on_access_change`<br>`crates/acquisition/src/http_tests.rs`: `title_acquisition_hides_ungranted_catalog_titles`<br>`crates/search/src/http_tests.rs` | Exhaustive HTTP matrix for zero-grant and partial-grant users across `/api/v1/libraries*`, `/titles*`, `/rows*`, `/collections*`, `/movies/{id}`, `/series/{id}*`, `/episodes/{id}`, `/images/*`, `/search*`, `/continue-watching`, `/items/{id}/{progress,playback,segments}`, `/files/{id}/download`, `/titles/{id}/acquisition`, and `/watch-together/rooms`. |
| Frontend UI & cache suites | `kow/apps/app/src/admin/pages/Users.test.tsx`<br>`kow/apps/app/src/events/refresh.test.ts` | `UserModal` side-rail navigation (`Account`, `Library access`, `Sign-in`), `PUT /api/v1/admin/users/{id}/libraries` persistence, `UsersTable` pills, and `StreamRefresher` `coveredBy` invalidation for libraries, search, titles, and progress. |

## How to run the check

Run one command from the repository root (requires Java 11+, `tla2tools.jar` at `~/.local/lib/tla/tla2tools.jar` or `$TLA2TOOLS`, `cargo`, and `npm install` in `kow/`):

```sh
bash .agents/skills/verify-library-access/scripts/check.sh
```

To run only the TLC model check (~1s):

```sh
bash .agents/skills/verify-library-access/scripts/check.sh --tla-only
```

Always read every TLA+ result with the pstack `/statechart` skill on `docs/tla/LibraryAccess.tla` and `docs/tla/LibraryAccess.cfg` (or `docs/tla/LibraryAccessBuggy.cfg` to inspect the unpatched counterexamples). `/statechart` translates counterexamples into shortest step sequences and renders reachable states visually.

## Properties, harm, and bounds

**Bounds & assumptions (`docs/tla/LibraryAccess.tla`):**
- Two non-admin viewers (`{"family", "bob"}`) and two libraries (`{"films", "shows"}`), with bounded in-flight event backlog `MaxQueue = 2`.
- Models admin mutations from `UserModal` (`PUT /api/v1/admin/users/{id}/libraries`) and direct library grants (`PUT /api/v1/admin/libraries/{id}/access`), `Feed` per-user SSE filtering, React Query cache keys, and server route lookups against `dbGrants`.
- Does not model administrator bypass (`is_admin = TRUE` sees all libraries by design), disabled/expired sessions (closed via `Session` recheck on `/api/v1/events`), or WebDAV/STRM filesystem exports (covered separately by `crates/files` tests).

**Verified properties:**
- **`NoUnauthorizedServerLeak`** *(server endpoints)*: No server query may resolve or disclose a catalog item ID, search hit, file, image, playback link, progress record, or Watch Together room target in a library absent from `dbGrants[user]`.
  *Harm:* An unauthorized user could enumerate hidden libraries/titles or stream restricted media.
- **`NoStaleAccessAtRest`** *(SSE + client cache)*: Once pending `/api/v1/events` batches drain (`feedQueue[u] = <<>>`), no user's `kow` cache retains a revoked library (`clientCache[u].libs = dbGrants[u]`) or stale `search` / `title` results (`~searchStale /\ ~titleStale`).
  *Harm:* Revoking a user's access in `UserModal` or granting a new library leaves stale cached results in open tabs until `staleTime` expires or reload.
- **`TypeOK`**: All state variables remain within their modeled types and queue bounds.

## Workflow when code changes

1. **Check diff against the coverage record:** Inspect changed files across `UserModal.tsx`, `access/`, `search/`, `catalog/`, `acquisition/`, `playback/`, `events.rs`, and `events/refresh.ts`.
2. **Update the TLA+ model and executable tests if behavior changed:** Keep every action guard in `docs/tla/LibraryAccess.tla` and assertion in `src/server/app_tests_enforce.rs` matched one-to-one with the code. Never weaken an invariant or drop a route from the matrix to force a pass.
3. **Run the check and inspect with `/statechart`:** Execute `bash .agents/skills/verify-library-access/scripts/check.sh` and inspect any TLA+ violation with `/statechart`. Distinguish:
   - **Real bug:** The model faithfully reflects the code and an invariant fails (for example `LibraryAccessBuggy.cfg` demonstrates `resolve_title` missing `can_see` and `Feed` dropping revocations). Fix the code, not the invariant.
   - **Modeling error:** A TLA+ action guard or update diverges from the implemented Rust/TypeScript code. Align the `.tla` action and re-verify.
4. **Confirm on a temporary break if modifying guards:** Verify the suite still catches a removed guard before trusting a pass.
5. **Advance the sync commit:** Only after committing and confirming `check.sh` passes at the new commit, update **Sync commit** in this file.
