# Integration report — 2026-10-22 (session: orchestrate subagents for the moss plan)

Status: FINAL — work stopped before task 5.1 (per user). Phase 4 (shows) is complete
and merged; every claim in this file can be re-checked without the author. docs/PLAN.md
is the source of truth for task list and ground rules.

## Context

- Repo: `github.com/kownip/moss` at `/Users/littlerandom/development/kownip/moss` (main checkout, branch `main`).
- Plan: `docs/PLAN.md`. Session start state: tasks 0.1–3.2 done and merged; tree clean at `b2c74bc`.
- Approach followed this session: parse worktree subagents per task
  (one paseo workspace per task, branch-off from `main`), integrator reviews every
  diff (report = claim, diff = fact), merges with `--no-ff` merge commits, updates
  plan checkboxes (plain commit messages, no Co-Authored-By/footer anywhere).

## Agent configuration (user-directed decisions)

- Subagent provider/model: `opencode/opencode/deepseek-v4.1-flash-free`
  (provider string `opencode`, model id inside settings for the opencode provider:
  full id `opencode/deepseek-v4.1-flash-free`; thinking `high`; mode `build`;
  feature `yolo=on`). Earlier `commandcode/deepseek/deepseek-v4.1-flash` was replaced
  mid-session: switching the model of a running commandcode-harnessed agent is NOT
  possible (the CLI rejects the opencode model id); the agent must be recreated on
  the opencode provider (this cost one errored 4.1 run — its worktree was clean, nothing lost).
- The model has a 200k context limit: briefs are kept short, they point at files to
  read (never paste file contents), and off-limits packages are listed explicitly.
- Worktrees: `~/.paseo/worktrees/3cm58je5/<slug>`; each needs an untracked `go.work`
  (`go 1.26.2`, `use .`, `replace github.com/kownip/vod => /Users/littlerandom/development/kownip/vod`)
  because `go.mod`'s `../vod` replace does not resolve from a worktree. Do not edit `go.mod`.
  All decisions recorded in gbrain under `projects/moss/decisions/*`.

## Tasks integrated this session (in order)

### 4.1 Shows schema and store — agent `f4007f4d…`, branch `task-4-1-shows-schema`, commit `443f04f`
- Files: `0003_shows.sql` (series/seasons/episodes/series_provider_data), `internal/catalog/model.go`,
  `internal/catalog/shows.go` (22 store methods), `shows_test.go`.
- Review verdict: approved. Migration mirrors movie conventions (TEXT ids, epoch-ms BIGINT, JSON-as-TEXT,
  match_status CHECK, cascades, UNIQUE (series_id, number)/(season_id, number)).
- Judgment call accepted: extra metadata-apply/provider-data methods beyond the enumerated ones —
  otherwise the new columns/tables had no write path; 4.4 consumes them (`ApplySeriesMetadata`,
  `ApplyEpisodeMetadata`, `SetSeries/SetEpisodeLockedFields`, `SetSeries/SetEpisodeMatchStatus`,
  `SaveSeriesProviderData`, `SeriesProviderData`).
- `shows.go` is 657 lines vs `movies.go`'s 122 — proportional to the movie-side surface spread
  over ~940 lines in `store.go`/`videofiles.go`/`metadata.go`; not scope creep.
- Merged `f709ab5` (main into branch), then `8245fa5` merge, plan tick `4aec81d`.

### 4.2 Show filename parser — agent `45bf900e…`, branch `task-4-2-show-parser`, commit `a62fd19`
- Files: `internal/catalog/scan/parse.go` (`EpisodeRef`, `ParsedShow`, `ParseShow`) + tests. Additive;
  `parseName`/`ParseMovie` untouched.
- Formats: `Show Name (Year)/Season 01/.../S01E02...`, `1x02`, scene style, multi-episode
  `S01E01E02`/`S01E01-E02` chains (ordered `[]EpisodeRef`); no-marker names → empty `Episodes` (skip signal).
- Explicitly out of scope (documented in the code/report): bare `E02`, `Show S01 E02` spaced,
  absolute-numbered anime, `S01E01-03` ranges.
- Decision (integrator): multi-episode files stay one `video_files` row, `owner_id` = first episode;
  parser is representation-agnostic. Recorded in gbrain
  `projects/moss/decisions/show-parser-and-multi-episode`.
- Merged `52f958e`, tick `f0f008e`.

### 4.3 Show scanner — agent `4dbe4d64…`, branch `task-4-3-show-scanner`, commit `9caac55`
- Files: `internal/catalog/scan/scanner.go` (per-kind `ownerResolver` refactor, shared probe/rescan/
  soft-delete/purge/jobs), `internal/catalog/scan/shows.go` (`showIndex`: find-or-create series by
  `ParsedShow.Key()`, season by number, episode by number, per-scan caches), tests,
  `internal/catalog/libraries/http.go` (kind validation allows `shows`, message names both kinds).
- Review verdict: approved. `Found` counts un-mappable show files on disk (document inline).
  Episode titles not guessed from filenames (left to metadata refresh).
- Integrator work after merge:
  - `internal/server/server_test.go`: removed the stale `shows → 400 unsupported_kind` row
    (commit `f07e4bd`).
  - Purge gap for shows (agent flagged; `video_files`/`movies` path never deleted series/seasons/
    episodes): implemented in `internal/catalog/videofiles.go` (commit `9276fb9`).

### 4.4 TMDB TV provider — agent `e79fb2e5…`, branch `task-4-4-tmdb-tv`, commit `645b425`
- Files: `internal/catalog/metadata/**` only: `provider.go` (`SeriesInfo`/`SeasonInfo`/`EpisodeInfo`,
  separate `SeriesProvider` interface so movie-only providers keep compiling), `series.go`
  (`RefreshSeries`, `RefreshSeriesLibrary`), `merge.go`, `manager.go` (`StartSeries`, shared private
  `start`), `images.go` (generalized for all four owner kinds), `tmdb/tv.go` (`search/tv`,
  `tv/{id}`, `tv/{id}/season/{n}`, ratings, images), fixtures under `tmdb/testdata/` marked
  UNVERIFIED against live API (plan task V.1 debt).
- Conservative episode matching (season+episode number; provider episodes never create catalog rows);
  sparse fallback; locked fields enforced via 4.1's apply methods.
- HTTP for series refresh unchanged (still `400 unsupported_library` for shows) — deliberate seam
  update belongs to a later task when refresh-over-HTTP for shows is wired.
- Merged `1732062^` (merge of `task-4-4-tmdb-tv`), plan tick in `1732062`.

### 4.5 Show browse — agent `063ea56a…`, branch `task-4-5-show-browse`, commit `09c90e9`
- Files: `internal/catalog/browse/http.go` (routes, cursor helpers generalized over
  `(sort_title, id)`, `serveImage` generalized by owner kind — movie behavior unchanged,
  `filesFrom` extraction), `internal/catalog/browse/shows.go` (list/detail/episodes/images
  routes), 901-line test mirror, route snapshot `server_test.go` (+4 routes).
- Review verdict: approved. Chosen form: `GET /api/v1/seasons/{id}/episodes`
  (single lookup; matches `ListEpisodes(seasonID)`). Season/episode lists mirror the movie
  envelope (`items: []`); episode supporting `N+1` assets/`thumb_url` reuses store methods —
  flagged: batch later only if episode lists get large.
- No server mount change needed: `browse.New(...).Routes(mux)` already mounts everything.
- Merged `4fa811b`, tick `22157a5`.

### 4.6 Episode playback and progress — agent `14c0b6b4…`, branch `task-4-6-episode-playback`, commit `de10e98`
- Files: all inside `internal/playback/**` — `episodes.go` (shared `NextEpisode` shape +
  `playback.FindNextEpisode`, one implementation of the rule), `start/` (`Items` interface
  widened to `ItemFiles` with `OwnerKind` + `NextEpisode`; `CatalogItems` resolves movie
  first then episode; playback response gains `next_episode`/`null`), `progress/` (
  kind-aware progress rows via `owner_kind`, kind-keyed resume, continue-watching with
  episode summaries and `next_episode`), plus handler tests mirroring movie tests.
- Review verdict: approved. The next-episode rule is implemented exactly as briefed:
  within season by episode number → first episode of the next season (empty seasons
  skipped) → none after the last; specials are season 0 and sort before season 1.
  Missing ids degrade to "no next episode" rather than an error (concurrent-delete safe).
- No `internal/app`/`internal/server` wiring changes were needed: the adapters originally
  wired as `start.CatalogItems(a.Store)` / `progress.CatalogItems(a.Store)` implement the
  extended consumer interfaces internally — the integrator's prepared wiring step turned
  out unnecessary.

## Final integration state

- Phase 4 merges on `main` in order: 4.1 `8245fa5` → 4.3 `3c280ce` (+ integrator fixes
  `9276fb9`, `f07e4bd`) → 4.4 `75ce36e` → 4.5 `4fa811b` → 4.6 `c7cc9d1` → plan ticks in
  `4aec81d` (4.1), `f0f008e` (4.2), `1732062` (4.3+4.4), `22157a5` (4.5),
  `21098ef` (4.6 + README shows walkthrough).
- Full-suite green (`go build ./...`, `go vet ./...`, `go test ./...`) confirmed on
  `main` after the 4.6 merge. README updated for shows (curl walkthrough, `21098ef`) —
  plan task 0.2 for this phase.
- All five subagent worktrees under `~/.paseo/worktrees/3cm58je5/` are merged into
  `main` and safe to remove (in-repo or via paseo workspace archive).
- Session ends BEFORE task 5.1 (per user): Phase 5 (web UI) not started; blocked on the
  user's decision (SPA vs server-rendered) per the plan.

## Bugs found and fixed during integration (checkable via commits)

1. `no such column: s.id` — my first purge sweep aliased `s` but never declared it
   (`SELECT s.id FROM series WHERE …`). Reproduced via the failed scan job's `error` field
   (`GET /api/v1/libraries/{id}/scan` returns `error` once `state=failed`; `waitState` in
   server_test.go does not print it — I added a throwaway repro test, since removed).
   Fix: bare `(SELECT id FROM series …)`.
2. Ordering bug: series-level ids/images sweep ran before the seasons were deleted, so the
   `NOT EXISTS (seasons)` never matched and purged series' refs survived. Fix: per-level
   sweep interleaved — per level: delete both refs tables, then the level's rows.
3. Scope bug (the important one): an unscoped sweep of file-less episodes deleted the later
   parts of multi-episode files during the SAME scan that had just created them (`scan` calls
   `PurgeRemoved` at its end; my sweep ignored the `before` cutoff entirely).
   Fix: the chain sweep is now scoped to the seasons of episode owners whose last file row was
   actually purged (`affected` list). Multi-episode later refs only die when their season is
   affected; a wrongly-swept sibling is recreated by the next scan from its live naming file.
   Regression evidence that drove this: `TestScanShowMultiEpisodeAndSkippedFiles` showed
   episodes 2/4 vanishing.
- Meta-lesson for the next agent: run the FULL suite (`go test ./...`) without truncating
  output — my earlier `tail -6` hid catalog failures behind server failure lines.

## Regression bisect invoked mid-session

`TestServesARealFileEndToEnd`/`TestScanThroughTheAPI` went red after the 4.3 merge; `git stash`
proved my purge edit was the trigger (pre-edit run passed). Root causes are bugs 1–3 above.

## Verification commands (re-runnable)

- In any checkout: `go build ./... && go vet ./... && go test ./...`
  (`go.work` needed only in worktrees; the corpus-dependent tests skip without
  `../vod/tests/corpus/files`, generate with `make -C ../vod/tests corpus`).
- Full-suite green confirmed on `main` after: 4.1 merge, 4.3 merge, 4.4 merge, and the
  final 4.6 merge (`go test ./...` unfiltered; earlier failures found and fixed are listed
  under "Bugs found").

## Remaining threads (for the next session)

- Task 5.1 (web UI) is the next plan item and the session stop point; the plan requires
  asking the user SPA vs server-rendered first.
- Phase 6 hardening (6.1 hooks consumer, 6.2 Invalidate-on-change, 6.3 Postgres contract
  tests, 6.4 metrics) unstarted, except nothing needed for Phase 4.
- Verification debt (plan): TMDB fixtures unverified against the live API (V.1, needs
  `MOSS_TEST_TMDB_KEY`); the shows metadata-refresh HTTP route intentionally still returns
  `400 unsupported_library` (4.4 kept HTTP behavior unchanged; wire `Manager.StartSeries`
  over HTTP in a later task and update that server test then).
- gbrain pages written this session: `projects/moss/decisions/subagent-model-opencode-free`,
  `projects/moss/decisions/show-parser-and-multi-episode`,
  `projects/moss/decisions/shows-wave-2-integration`. NOTE: they persist to the gbrain
  DATABASE only (write-through skipped: no repo/local_path configured on this token). Step through
  git log instead if the brain is unreachable: decisions are also stated in the commit messages
  and this file.

## Worktree/branch map (session)

| Branch | Worktree | State |
|---|---|---|
| `task-4-1-shows-schema` | `~/.paseo/worktrees/3cm58je5/task-4-1-shows-schema` | merged; worktree deletable |
| `task-4-2-show-parser` | `~/.paseo/worktrees/3cm58je5/task-4-2-show-parser` | merged; deletable |
| `task-4-3-show-scanner` | `~/.paseo/worktrees/3cm58je5/task-4-3-show-scanner` | merged; deletable |
| `task-4-4-tmdb-tv` | `~/.paseo/worktrees/3cm58je5/task-4-4-tmdb-tv` | merged; deletable |
| `task-4-5-show-browse` | `~/.paseo/worktrees/3cm58je5/task-4-5-show-browse` | merged; deletable |
| `task-4-6-episode-playback` | `~/.paseo/worktrees/3cm58je5/task-4-6-episode-playback` | merged; deletable |

Merged-in-order-base relationship: after each merge, later worktrees branched from the
updated `main` (4.3/4.4/4.5 all include parser + shows store).
