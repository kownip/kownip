# Search: plan and decision walkthrough

Written 2026-11-02. Status: **built** (2026-11-03): prerequisites 13.P1-13.P5 and tasks 13.0-13.10, with the
departures listed under "Built" below. The walkthrough of Q1-Q27 is complete (2026-11-02) and "Plan" matches the decisions.

## How to use this file (read first if you are the agent running the walkthrough)

The user wants to go through the questions **one at a time**, in order (Q1 → Q27), unless they ask to jump.
For each question:

1. Restate it briefly in plain language, with the context from this file that matters for it (what exists today,
   what it constrains, which other questions depend on it). Do not assume the user remembers the background.
2. Give the realistic options, the trade-off of each, and the current leaning with its reason. Ask follow-ups
   when an answer is vague or opens a sub-question. Thoroughness matters more than speed here.
3. Wait for the user's answer. Do not answer for them or batch several questions together.
4. Record the answer under the question, in its `Decision:` line, with the date (format `Decided YYYY-MM-DD:`).
   Note any knock-on effects on later questions or on the Plan. If an answer makes a later question moot, mark that
   question `Moot (see Qn)`, but still mention it to the user when you get there.
5. When all questions are answered, rewrite "Plan" to match the decisions, and point `docs/PLAN.md`'s Phase 13
   entry at the final tasks.

Rules from `../AGENTS.md` still apply: noisy work (tests, builds, wide searches, big files) goes to subagents, and
commits only happen when the user asks, using Conventional Commits with no `Co-Authored-By` line. This is a
discussion. Do not write code during the walkthrough.

## Background

### What moss is
moss is a Plex/Jellyfin-style media server written in Go, using the stdlib `net/http` mux. It uses SQLite by default
(`modernc.org/sqlite`), with Postgres as an option through pgx (`MOSS_DB_DRIVER=postgres`). moss has no web UI of its
own: the client is **KOW** (`../kow`). The API contract is `api/openapi.yaml`, pinned at **0.25.0**
(`internal/server/server.go:42`), and it is checked by `openapi_test.go`. The mock server (`cmd/moss-mock`,
`internal/mock/...`) serves every spec route from fixtures so KOW can be developed against it.

### What search exists today
- `GET /api/v1/libraries/{id}/titles?q=` (`internal/catalog/browse/http.go:124`) is the only search. It parses `q`,
  caps it at 200 characters, checks library access, then filters:
  - movies: `LOWER(title) LIKE ? ESCAPE '\'` (`internal/catalog/movies.go:56-58`, `escapeLike` at `:89`)
  - series: the same (`internal/catalog/shows.go:185-187`)
- That means one field (`title`), one library per request, substring matching, results in sort-title order, no
  ranking, no index, and no episodes.
- Folding is inconsistent. SQLite `LOWER()` folds ASCII only, Postgres folds Unicode, and the mock
  (`internal/mock/server/browse.go:281-285`) uses Go's Unicode `strings.ToLower`. No path folds accents.
- Performance: the leading `%` cannot use the `*_library_sort` indexes, so every query scans the library. That is
  fine at home scale and slow at roughly 10k titles plus 100k episodes as you type.
- Tests: `internal/catalog/movies_test.go:104`, `shows_test.go:473`, `browse/http_test.go:361`,
  `browse/shows_test.go:315`.
- Nothing else exists: no FTS5, no tsvector or pg_trgm, no external engine. The admin directory browser
  (`GET /api/v1/admin/fs`) has no name filter either.

### Searchable data (migrations `internal/platform/db/migrations/0001..0006`)
| Entity | Table | Text worth searching |
|---|---|---|
| Library | `libraries` | `name`, `root_path`, `kind` |
| Movie | `movies` | `title`, `sort_title`, `original_title`, `overview`, `tagline`, `genres` (JSON), `keywords` (JSON), `production_companies`, `collection_name`, `year` |
| Series | `series` | same as movies, plus `networks` |
| Season | `seasons` | `title`, `overview` |
| Episode | `episodes` | `title`, `overview` |
| File | `video_files` | `rel_path`, `container`, `edition`, `media_info` (JSON) |
| Track | `tracks` | `title`, `language`, `codec` |
| External id | `external_ids` | tmdb, imdb and tvdb ids |
| User | `users` | `username`, `display_name` (admin data) |
| Role | `roles` | names (admin data) |

**There is no cast or crew table.** People search would need new metadata storage first.

Settings are served by `GET/PATCH /api/v1/admin/config` (task 10.10). There is no registry of "settings pages",
because pages belong to KOW.

### Auth and access model (Phase 12)
- Local passwords (argon2) and opaque session tokens, sent as the `moss_session` cookie or as a Bearer token
  (`internal/accounts/auth/http.go`).
- Two levels. **Admin**: the `users.is_admin` flag, which sees everything. **User**: sees only the libraries granted
  to them, through a role or directly (`internal/accounts/access/service.go`). `library` is the only grant scope;
  tag-based scopes are in the backlog.
- Routes are gated in `internal/server/server.go` (`publicRoutes`, `adminRoutes`, `requireUser` → 401,
  `requireAdmin` → 403).
- Library visibility: `identity.Visible` / `identity.CanSee` (`internal/platform/identity/identity.go:39,62`).
  `Visible` trusts the `IsAdmin` flag on the session's user, while non-admins have their grants re-read from the DB.
- House rules from 12.8: an ungranted resource behaves as if it **does not exist** (404 `not_found`, never 403, with
  the same body as a truly missing id). Features do not import `accounts/access`. Each consumer defines a small
  interface and `internal/app` wires it in. The mock must apply the same filtering to its fixture user.
- No row-level security exists in the DB. Stores return unfiltered rows, and filtering is the caller's job.

### What KOW has and wants
- The KOW header search (`kow/packages/admin/src/components/Header.tsx:70-83`, `hooks/useGlobalSearch.tsx`) only
  filters the Libraries table in the browser. `pages/LibraryItems.tsx` uses the per-library `?q=`.
- `kow/MOSS-REQUESTS.md` §16 (lines 471-530) is KOW's full request. In summary:
  - Index at write time.
  - `GET /api/v1/search?q=&kind=&limit=&cursor=`, with hits carrying `kind`, `id`, `title`, a sub-line, `poster_url`,
    `library_id` and `score`.
  - Ranking by tier: exact title, then title prefix, then word prefix, then substring, then other fields.
  - A long list of fields to index.
  - Decisions wanted on prefix, accent, case and typo behaviour, the latency floor and minimum length, access
    filtering in moss, and freshness.
  - It notes that FTS5 with the `unicode61` and `trigram` tokenizers is compiled into `modernc.org/sqlite`. This is
    claimed in KOW's doc, **not yet verified in moss**.
- `kow/BACKLOG.md:36-44` "Search in moss" says the work is blocked on an API contract. It also suggests indexing
  **settings** and "other useful things", not just media.

## Questions

Each question gives context, options and the current leaning. The leaning is a starting point for the discussion,
not a decision.

### A. Search areas: what can be found

**Q1. Which kinds are in scope, and in which release?**
Candidates, from user-facing to admin-only:
- movies, series, episodes
- seasons
- people (cast and crew), which needs a new credits table
- collections and genres as openable results, not just matching text
- libraries
- files and paths
- settings and admin pages
- users and roles
- jobs and activity

Every kind added grows the index, the access rules and the API's `kind` enum.
*Leaning:* v1 has movies, series, episodes and libraries. v1.1 adds files and settings as admin-only kinds. People
wait until metadata stores credits.
Decision: Decided 2026-11-02: v1 kinds are movies, series, episodes and libraries (seasons out, people wait for
credits storage). Collections and genres: matching text only, no openable results (no page for them yet).
Knock-on effects: the user wants **two separate search surfaces**. The in-app search is user-level and covers media
and libraries only. Admin-page search (files/paths, settings, users, roles, jobs) is its own endpoint, shown on the
admin pages. That makes the "admin kinds" in Q5 moot for the in-app endpoint (see Q5, Q2, Q6). Library access
filtering still applies to the in-app endpoint (an ungranted title must not appear). The user also wants search to
help **discovery/explore** with titles from an online metadata database (see Q1a).

**Q1a. (new) Should in-app search also return online discovery results?**
Raised by the user during Q1. Titles the user has no copy of, from an online metadata source (TMDB is the existing
provider), shown alongside or after local hits. Open sub-questions: separate endpoint or a `scope` on `/search`;
how discovery hits are labelled and kept apart from owned titles; how it interacts with access filtering (a hidden
library's title must not be revealed as "in your library"); provider rate limits, caching and API keys; offline
behaviour; what a discovery hit opens in KOW.
Decision (partial, 2026-11-02): discovery hits may be seen and opened by any user; they never claim anything about
server contents in libraries the caller cannot see. A request for a title that already exists is accepted and the
user sees only "Requested"; only the admin sees "exists in library X" on the requests page and chooses "Duplicate"
or "Allow user access" (a quick-create policy rule). Requests and per-title grants are a separate phase, and search
only reserves room for them (the Q8 filter function). Remote metadata must not be queried repeatedly: moss stores or
caches what it fetches from TMDB to protect the API quota. Remote metadata goes in a separate library-less table
(working name `titles_metadata`) with a column naming the remote database it came from; library items link to it.
The user prefers the client to call one search API, with immediate (local) results not waiting on slow (remote) ones.
Decided 2026-11-02: existing movie/series metadata columns move into `titles_metadata` (option i; a catalog
refactor with a migration, to be planned as its own task). The user proposed (and we are discussing) that type-ahead
search only reads local data (libraries plus `titles_metadata`) and that querying remote providers is an explicit
user action ("Search Online" item, leading to a search page that fans out to all metadata providers and stores every
result in `titles_metadata`). If accepted, this supersedes the deadline-and-follow-up idea. Query cache: in-memory
with a short TTL, used to stop repeated provider calls for the same query.
Closed 2026-11-02: Q1a is decided as follows.
- Type-ahead `GET /search` is local only: library items plus `titles_metadata`. Owned titles in visible libraries
  rank above discovery-only rows, and a `titles_metadata` row linked to a visible library item is shown once, as the
  local hit. A row linked only to a hidden library appears as a plain discovery hit with no claim about the server.
- A "Search Online" item is always shown at the bottom of the "Titles" section of the search box. It leads to a
  search page backed by a separate endpoint (working name `/search/online`) that fans out to all configured
  metadata providers, stores every result in `titles_metadata`, and answers in a single request once all providers
  have replied. Per-provider progress or streaming is a later optimisation.
- Online search is gated by a permission that is granted to everyone by default, plus a per-user rate limit
  (this replaces the "no rate limit" leaning of Q22 for this endpoint).
- Requests and per-title grants are a separate phase; search only reserves room for them (Q8).

**Q2. How do settings and admin pages become hits?**
Settings pages are KOW routes that moss knows nothing about. Options:
- (a) KOW searches a static list of its own pages and settings, and merges those hits with the moss results.
- (b) moss serves a settings registry, with keys, labels and descriptions, and indexes it.
- (c) Both: moss indexes setting keys and values, and KOW maps them to pages.

*Leaning:* (a). It keeps moss free of UI knowledge.
Decision: Decided 2026-11-02: option (b), with name-only matching. moss serves a registry of admin settings, each
with a dotted key, and searches it by name. Admin settings use the key prefix `admin.settings.*` (for example
`admin.settings.transcode.*`). They are searched only through the separate admin search endpoint and never appear in
the in-app `/search`. App/user settings (Profile icon > User Settings / Personalize) are a different set with
different keys (prefix to be chosen, for example `user.settings.*`). KOW maps keys to its pages.
Correction, same day: matching is on the setting's name, and also fuzzy on its description; setting *values* are not
searched. The registry also holds admin *pages* (Users, Roles, Jobs) as entries. The settings/config system will be
reworked so each setting declares its key, label and description in one place (a task of its own, with a contract
change to `/api/v1/admin/config`). The user wants user-level settings and pages ("Display", "Video Playback")
searchable from the in-app search too, for quick navigation, as a separate kind from the admin ones. Open: whether
those user settings are stored in moss (a moss registry) or only in KOW (a static list in the client).
Decided 2026-11-02: "fuzzy" includes typo tolerance, for the settings and pages registries only (in-memory edit
distance in Go). The user wants per-user preferences stored permanently in moss, so they follow the user across
platforms (for example default audio/subtitle language). That points to a moss-side user settings store plus a
`user.settings.*` registry. Confirmed 2026-11-02 against the code: moss stores no per-user preferences today
(migration 0004 `settings` is server-wide key/value; 0005 `users` has no settings columns; the `Preferences` schema
at `api/openapi.yaml:2761-2772` is only an optional per-request field on `PlaybackRequest`). KOW keeps all its
user settings in browser localStorage (`kow/packages/admin/src/prefs.ts`, never sent to moss), and
`kow/MOSS-REQUESTS.md:39` lists server-side defaults as open. So the per-user settings store is new work, a
prerequisite task alongside the config rework; the `Preferences` schema is a natural starting shape. Q2 is closed.

**Q3. Can scanned but unmatched files be found?**
A file that has been scanned but has no metadata yet has only a filename. Options:
- searchable by filename for everyone who can see the library
- searchable for admins only
- invisible until metadata lands

This also affects which fields an episode or movie row has before it is matched.
*Leaning:* searchable by parsed filename title for anyone who can see the library, and by raw path for admins only.
Decision: Decided 2026-11-02: filenames and paths are never searchable in the in-app search. They are searchable
only on the admin search endpoint (admin pages). An item appears in the in-app search once it has been scanned and
its metadata retrieved. The in-app search treats `titles_metadata` (text) plus the library items that link to it
(visibility) as its source of truth. Unmatched or not-yet-scanned items are invisible there. Knock-on effects: the
index is built from `titles_metadata` joined to library placements, so one metadata row can have several library
placements (same title in two libraries), which Q18/Q20 must handle (one hit per title, showing a visible
library). Whether episodes and seasons also move into `titles_metadata` (decision (i) named movies and series) needs
settling in Q18.

**Q4. Do per-user facets belong in search?**
Examples are "unwatched", "in progress", favourites, and boosting what the user is currently watching. These depend
on the user, so they cannot live in a shared index. They need a join at query time against watch progress.
*Leaning:* not in v1. Keep these as browse filters. Revisit boosting in Q14.
Decision: Decided 2026-11-02: no per-user facets in search. People search for a title and open it for more detail.
Out of scope for this doc but noted by the user: the title page's play button should default to "Continue" (resume),
with "Play from Beginning" in its dropdown (a KOW/playback matter). No boosting, so Q14 ranking is the same for every
user.

### B. Privileges: who sees what

**Q5. How are kinds separated by role?**
Non-admins get media and library kinds, only from granted libraries. Admin-only kinds are files, raw paths, users,
roles and jobs. What happens when a non-admin sends `kind=file`?
- (a) the kind is silently dropped or returns no hits
- (b) 400 with an unknown or forbidden kind error
- (c) 403

*Leaning:* (a). It matches the 12.8 rule that forbidden things look nonexistent, and it doesn't reveal admin kinds.
Decision: Moot (see Q1): admin kinds live on a separate admin-only search endpoint, so the in-app `/search` has no
admin kinds to hide. Unknown `kind` values on `/search` still need a defined response (to settle in Q20).

**Q6. What do admins see?**
Do admins search everything by default? Do we want an "only libraries I'd normally use" toggle, or "search as user
X" to check what a user can see? Impersonated search needs a careful design so that it can never widen access.
*Leaning:* admins see everything. "Search as user" goes to the backlog.
Decision: Decided 2026-11-02: the in-app search and the admin search are completely separate. The admin search is
reachable only from the admin site. In the in-app search, admins see only what they are allowed to see, through the
same visibility function as everyone else (today `identity.Visible` gives `is_admin` users every library, so an
admin sees all libraries unless that rule changes). "Search as user" and an "only my libraries" toggle are not
built (backlog).

**Q7. Could counts and suggestions leak hidden titles?**
Totals, facet counts per kind, "did you mean" suggestions, and scores normalised across the whole index can all
reveal that hidden titles exist. Options:
- no totals, `next_cursor` only, like the other lists
- totals computed only over visible rows

Note that FTS5 bm25 statistics are corpus-wide, so scores are affected by rows the user cannot see. That is a minor
leak through ranking, and probably acceptable, but it should be decided.
*Leaning:* no totals, cursor only. Accept the bm25 corpus statistics and document them.
Decision: Decided 2026-11-02: no totals and no facet counts; `next_cursor` only. No "did you mean" suggestions. The
user is not worried about title existence leaking, since it exposes nothing confidential, so the corpus-wide bm25
statistics are accepted without further mitigation (document it in the spec). The sensitive part that remains is
library names and any claim about server contents, which stay behind the access filter.

**Q8. Will future access scopes reach the index?**
Today the only scope is `library`. Will moss get content ratings or parental controls, tag-based grants (backlog),
or per-title hiding? If so, the index should carry those attributes (`rating`, `tags`) now, so filtering can be a
join or a column check rather than a later schema change.
*Leaning:* key every row by `library_id` now, and design the filter as a function, so new scopes add a predicate.
Don't store rating or tag columns yet.
Decision: Decided 2026-11-02: option (a). Every indexed row is keyed by `library_id`, and the access filter is a
single function that new scopes extend with a predicate. No rating or tag columns yet. Future per-title grants attach
to the library placement (the library item), not to the shared `titles_metadata` row.

**Q9. What happens to a demoted admin mid-session?**
`identity.Visible` trusts the session user's `IsAdmin`. A demoted admin may keep admin visibility until their
session's user is reloaded. Check how the session user is loaded per request before deciding; this is about the
existing access code, not just search.
*Leaning:* if `IsAdmin` is re-read on every request, nothing is needed. If it is cached, fix it as a separate task
before search ships.
Decision: Decided 2026-11-02: when an admin is demoted, their sessions are ended immediately (they are logged out).
That makes a stale `IsAdmin` impossible. Not yet verified: whether the existing code already revokes sessions on
demotion; if not, it is a separate task that must land before the admin search ships (check `internal/accounts/`).

**Q10. Will profiles or shared accounts change "the caller"?**
Separate profiles under one account are in the backlog (Phase 12 backlog: "separate profiles under one account").
If profiles get their own grants later, search must filter by profile, not by account.
*Leaning:* filter through the same identity context as browse, so profiles come for free when identity learns about
them.
Decision: Decided 2026-11-02: option (a). Search takes its visibility from the identity context and never reads
grants itself. Clarified with the user: "profile" means a user set up with a bundle of (possibly many) policies, not
several people under one login. That is handled by the Q8 filter function, provided the function can express
exceptions (for example "library L except title T") as a predicate on library placements, evaluated in SQL before
`LIMIT`, and not only as a list of library ids.

### C. Matching and ranking

**Q11. Substring matching or token prefixes?**
Today's `LIKE '%q%'` finds "atma" inside "Batman". FTS5 `unicode61` gives token and prefix matching ("bat*" finds
Batman) but no matches inside a word. The `trigram` tokenizer gives substrings, but needs at least three characters
and ranks worse. Options:
- (a) unicode61 only, accepting the regression for mid-word matches
- (b) trigram only
- (c) both: unicode61 for ranked hits and trigram as a substring fallback tier

*Leaning:* (c). Q22's minimum length interacts with this.
Decision: Decided 2026-11-02: option (a), `unicode61` only (token and prefix matching). Mid-word substring matches
("atma" in "Batman") are accepted as a regression. Knock-on: no trigram tier, so Q12's CJK fallback and Q22's
3-character floor no longer apply. Still to verify in 13.0: that FTS5 and `unicode61` are compiled into
`modernc.org/sqlite`.

**Q12. How should text be folded?**
Case and accent folding are a must (`amelie` finds Amélie; `unicode61 remove_diacritics 2`). Open points:
- transliteration (ß/ss, æ/ae, ligatures)
- CJK and Thai titles, which unicode61 splits badly and trigram handles acceptably
- punctuation such as "Spider-Man", "spiderman" and "spider man", or "WALL·E"

*Leaning:* fold case and diacritics, and normalise punctuation and hyphens both at index time and on the query. Rely
on the trigram tier for CJK. No transliteration table in v1.
Decision: Decided 2026-11-02: fold case and diacritics (`unicode61 remove_diacritics 2`) at index time and on the
query. Punctuation and hyphens are normalised on both sides, and each title also gets a separator-free variant so
"spiderman" matches "Spider-Man" (lowercasing alone does not do this: the tokenizer splits "spider-man" into two
tokens, while "spiderman" is one). No transliteration table in v1. CJK and Thai: prefix-only matching in v1, noted in
the spec as a known limit (the user has no significant libraries in those scripts; trigram was dropped in Q11).

**Q13. Are typos in scope?**
FTS5 has no fuzzy matching. Options:
- out of scope
- the spellfix1 extension (check that it is available in `modernc.org/sqlite`)
- edit distance in Go over titles only, as a "did you mean" step when there are no hits

*Leaning:* out of scope for v1. Say so in the spec.
Decision: Decided 2026-11-02: option (a), typo tolerance for media titles is out of scope for v1 and the spec says
so ("Search Online" covers a mistyped title through the provider's own search). Option (b), `spellfix1`, goes on the
backlog list to be worked on eventually; before then, check that it is available in `modernc.org/sqlite` and what
the Postgres equivalent would be (`pg_trgm` similarity), since the two drivers must behave alike. Typo tolerance for
settings and pages is separate and already decided (Q2).

**Q14. What are the ranking rules?**
Tiers in order: exact title, title prefix, word prefix, substring, then other fields (overview, keywords,
companies). Within a tier, by bm25, then by `sort_title`. Open points:
- Does a series rank above its episodes for the same term?
- Is there a per-kind weight, so movies and series rank above episodes?
- Is a stable tie-break needed for cursor pagination? (yes)

*Leaning:* tiers, then a kind weight (series and movie above episode), then bm25, then `sort_title`, then id. No
per-user boost in v1 (Q4).
Decision: Decided 2026-11-02: match tier (exact title, title prefix, word prefix, other fields; no substring tier
after Q11), then owned-before-discovery (Q1a), then kind weight (movie and series above episode), then bm25, then
`sort_title`, then id. Because the tier comes first, an episode with a better tier can still outrank a series.
Libraries always rank after all media hits. No per-user boost (Q4).

**Q15. What query syntax do we support?**
Plain text only, or simple operators (`year:1999`, `kind:episode`, `"exact phrase"`, `-exclude`, `S02E03`)? Raw FTS5
syntax must never reach `MATCH` unescaped, because it would be an injection or parse-error surface.
*Leaning:* plain text, escaped into FTS5 phrase and prefix terms. Special-case `SxxEyy` and 4-digit years as
structured matches. No user-facing operators in v1.
Decision: Decided 2026-11-02: plain text only, escaped into phrase and prefix terms; raw input never reaches `MATCH`.
No user-facing operators in v1. `SxxEyy` is a structured match. A 4-digit number is treated as a ranking hint for
matching years and is still matched as text (so titles like "1917" and "2012" work); the user did not comment on this
point, so it is the default and can be revisited.

### D. Index architecture

**Q16. Postgres parity?**
FTS5 only exists in SQLite. "Cloud later" implies Postgres. Options:
- (a) a search-store interface with both an FTS5 implementation and a Postgres implementation (tsvector, plus
  `pg_trgm` and `unaccent`) from day one, under the same contract tests (as in 6.3)
- (b) SQLite first, with Postgres falling back to the `LIKE` behaviour and a documented gap
- (c) do the work in Go, with an in-process index such as bleve, the same on both drivers

*Leaning:* (a)'s interface, with SQLite implemented first and Postgres as a following task before search is declared
done. The ranking tiers must be expressible in both. Ask how close "cloud later" is.
Decision: Decided 2026-11-02: option (a). A search-store interface with an FTS5 implementation (SQLite) and a
Postgres implementation (tsvector with prefix matching, plus `unaccent`; `pg_trgm` only if needed), both passing the
same contract and relevance tests (the 6.3 pattern). Postgres is a v1 requirement: search is not done until both
pass. SQLite may be built first. The ranking tiers (Q14) must be expressible in both. The settings/pages registries
are in-memory and not driver-specific.

**Q17. When is the index updated, and how is it rebuilt?**
Options for updates:
- in the same transaction as catalog writes in the stores
- as a scan phase
- as a separate job fed by change events (`Invalidate` exists from 6.2)

For rebuilds: a migration, a `moss reindex` command, or an admin job (a new job kind; the backlog notes a shared
job-manager wrapper once a third job kind exists). Also: how far behind a metadata refresh can the index lag?
*Leaning:* update inline in the store's write transaction, so there is no lag. Add a `reindex` admin job, plus a
migration that triggers a rebuild when the index shape changes.
Decision: Decided 2026-11-02: update inline, in the same transaction as the write (catalog, `titles_metadata`,
library placements, library delete), on both drivers. The rebuild path (an admin `reindex` job reachable from the
admin site, plus an automatic rebuild when a migration changes the index shape) is the default; the user did not
comment on it, so it can be revisited.

**Q18. One index table or one per kind?**
- One FTS table with `kind`, `ref_id` and `library_id` columns makes cross-kind ranking consistent, gives one query
  and one place for the access join.
- One table per kind lets columns and weights differ per kind, at the cost of a merge at query time.

*Leaning:* one table, or one per tokenizer if Q11 is (c). Generic columns `title`, `alt_titles`, `body` and `extra`,
weighted per column in bm25.
Decision: Decided 2026-11-02: option (a). One index with `kind`, `ref_id` and `library_id`, generic columns (`title`,
`alt_titles`, `body`, `extra`) weighted per column in bm25, and a side table mapping each indexed title to its
library placements for the access join, so a title in two libraries is one hit showing a library the caller can see.
Episodes and seasons also get `titles_metadata` rows (`kind` of movie, series, season or episode, with a parent
link), so all metadata lives in one place. Episode and season rows are created only for series a library actually
holds; a discovery-only series is stored without its episodes. Seasons are in the structure but not searchable
(Q1). This extends decision (i) and makes the catalog migration larger.

**Q19. Which metadata languages are indexed?**
Is only the primary metadata language indexed, or alternate titles and translations too, if the TMDB provider fetches
them? `original_title` is already stored.
*Leaning:* `title`, `original_title` and `sort_title` only. Translations wait until metadata fetches them.
Decision: Decided 2026-11-02: option (b). Alternate titles and translations are indexed (the `alt_titles` column from
Q18). To protect the provider quota they should be fetched in the same detail request as the rest of the metadata
(TMDB supports appending alternative titles and translations to a details call), not as extra calls, and only when
a title's details are fetched, so discovery rows from a search result have them only after their details are
fetched. Decided (the user delegated the call): store all returned aliases in a `title_aliases` table (title id,
language, type, text), and index only the languages configured by the server owner, defaulting to the metadata
language plus the original language. The configured languages are an `admin.settings.*` setting.

### E. API shape and UX

**Q20. What shape does the endpoint have?**
`GET /api/v1/search?q=&kind=&limit=&cursor=`, user-level and filtered by access. One response shape must serve both
the header dropdown and a results page. Options:
- (a) one flat ranked list
- (b) results grouped by kind, with the top N per kind
- (c) flat, with a `group=kind` parameter

Hit fields, from KOW's request: `kind`, `id`, `title`, a sub-line (year, `S01E04`, library name), `poster_url`,
`library_id`, `score`. Should it also return a parent (the series for an episode)? Should `score` be exposed at all,
given that its scale is meaningless?
*Leaning:* flat ranked list, cursor paginated. KOW groups the results in the dropdown. Expose the tier, not the raw
bm25 score.
Decision: Decided 2026-11-02 (the user delegated the call to efficiency): `GET /api/v1/search?q=&kind=&library_id=&limit=&cursor=`,
user-level, one flat ranked list with a cursor and no totals. A hit carries `kind`, `id`, `title`, a sub-line,
`poster_url`, `library_id` (absent for discovery rows), the match tier (not the raw bm25 score) and, for episodes,
the parent series id and title. Settings and pages from the user registry appear in the same list as the kinds
`setting` and `page`. An unsupported `kind` returns no hits for that kind instead of an error. The online search is
a separate endpoint (Q1a).

**Q21. What happens to the per-library `?q=`?**
- keep it as is
- re-implement it on the index, so it is consistent and fast
- deprecate it in favour of `/search?library_id=`

*Leaning:* re-implement on the index, keeping its sort order (alphabetical) and contract. Also add a `library_id`
filter to `/search`.
Decision: Decided 2026-11-02: re-implement the per-library `?q=` on the index, keeping its contract and alphabetical
(`sort_title`) order, and add the `library_id` filter to `/search`. Mid-word matches stop working there too (Q11).
This also fixes the folding mismatch between SQLite, Postgres and the mock.

**Q22. Minimum length, latency and rate limits?**
- The minimum query length interacts with trigram's 3-character floor. Is `q=a` accepted and answered with
  token-prefix matching only?
- Latency target, for example p95 under 50 ms for a 2-3 character query at 10k titles plus 100k episodes on
  home-server hardware.
- Is a rate limit per session needed (KOW debounces)?

*Leaning:* 1 character is accepted but uses prefix only; trigram starts at 3. p95 under 50 ms, measured by a
benchmark. No rate limit in v1.
Decision: Decided 2026-11-02: 1 character is accepted (no trigram floor after Q11). Latency target is p95 under 50 ms
for a 2-3 character query at 10k titles plus 100k episodes on home-server hardware, proven by a benchmark. No rate
limit on `/search`. `/search/online` has a per-user rate limit (the number is a setting), because each call spends
provider quota (Q1a).

**Q23. What does a hit open, and why did it match?**
- Is there a deep link per kind (movie, series, episode, library, file, setting), or does KOW build links from `kind`
  and `id`?
- Should hits carry highlighted snippets or a `matched_field` ("matched in overview"), using FTS5 `highlight()` and
  `snippet()`?

*Leaning:* KOW builds links. Return a `matched` field name and an optional snippet for non-title matches.
Decision: Decided 2026-11-02 (the user asked for a recommendation): KOW builds links from `kind` and `id` (plus the
parent series id for episodes); moss returns no URLs. Each hit carries a `matched` field naming where the text
matched (title, original title, alias, overview, and so on) and, for non-title matches, a short snippet with the
matched words marked, computed only for the returned page (FTS5 `snippet()`, Postgres `ts_headline`).

**Q24. Recent searches and suggestions?**
Should recent searches be stored server-side per user, for sync across devices, or stay client-only in KOW? Is there
a "suggest" or autocomplete endpoint separate from search?
*Leaning:* client-only, and no separate suggest endpoint. The search endpoint with a small `limit` is the autocomplete.
Decision: Decided 2026-11-02: recent searches stay client-only in KOW (browser storage) for v1, capped in size and
de-duplicated, with the oldest dropped first and a "clear" action (a KOW matter). They can move to the per-user
settings store later without changing search. No separate suggest endpoint; `/search` with a small `limit` is the
autocomplete.

**Q25. How closely must the mock match?**
The mock serves every spec route. Does it need the same ranking, or is close enough fine: substring matching plus a
simple tier sort over fixtures, with the same access filtering?
*Leaning:* close enough on ranking, exact on access filtering and response shape. The contract test covers the shape.
Decision: Decided 2026-11-02: the mock only has to be good enough to exercise every UI feature in KOW. Ranking may be
approximate (prefix/substring matching plus a simple tier sort over fixtures). Access filtering for the fixture user
and the response shape (all fields, cursor, unsupported kinds returning nothing) should still be right, since KOW
behaviour depends on them, and the contract test checks the shape. The mock also serves a small canned list for the
online search and the settings/pages registries.

### F. Process

**Q26. Do we write the contract before the code?**
Write the OpenAPI addition (a bump to 0.26.0) and the final version of this doc first, then reply to KOW in
`kow/MOSS-REQUESTS.md` §16, since the KOW backlog is blocked on the contract. Implement only after that.
*Leaning:* yes.
Decision: Decided 2026-11-02: yes, the contract comes before the code. Finish the walkthrough, write the OpenAPI
additions (0.26.0 or several steps, since the metadata-table refactor, the settings/config rework and the per-user
settings store are prerequisites), update `docs/api.md` and this doc, reply to `kow/MOSS-REQUESTS.md` §16, then
implement.

**Q27. What tests prove access and relevance?**
- Access: a table test over users, like 12.8's. A user with no grants gets no hits. A grant reveals the library's
  hits, and revoking it hides them. A non-admin never gets an admin kind. Cursors and counts do not leak. The mock
  applies the same rules.
- Relevance: a fixture corpus with expected orderings, such as "bat" giving Batman before "The Bat Whisperer", and
  "amelie" finding Amélie.
- A latency benchmark (Q22), and the same tests against Postgres (Q16).

*Leaning:* all three, plus Postgres contract tests if Q16 is (a).
Decision: Decided 2026-11-02: all of it. Access table test (including the two-libraries case, cursors, no totals,
demotion, mock parity), a relevance fixture corpus (including "spiderman" and owned-above-discovery), a latency
benchmark, and the same contract and relevance tests on SQLite and Postgres. Online search is tested against a
provider stub or mock server, never the real remote API, so tests cannot burn the provider rate limit. The same goes
for any other test that would touch a remote metadata server.

## Plan

Written 2026-11-02 from the decisions above. Task numbers continue `docs/PLAN.md` as Phase 13. Things that changed
in `PLAN.md` while this walkthrough ran, and how this plan treats them:

- **15.1 (per-user preferences store, migration 0007, spec 0.26.0) is done.** The per-user settings store from Q2 is
  therefore not new work: extend it with the keys search needs (default audio/subtitle language) and put the
  `user.settings.*` registry on top. Its first key is `subtitle-style`, so decide whether existing keys are renamed
  or aliased to the `user.settings.*` scheme. The spec is already 0.26.0, so the search contract is the next bump
  (0.27.0 or later), not 0.26.0.
- **14.5 (online metadata search) is the same feature as `/search/online` (Q1a).** Merge them: one task, owned by
  this plan. 14.5 says results "that already exist locally are marked as such"; that must follow the rule in Q1a:
  a result is marked as local only when it links to a library the caller can see, and says nothing otherwise.
- **14.1 (tags research) may add a `tags` filter to search.** Not decided here; revisit after 14.1.

Prerequisites (separate tasks, before the search tasks that need them):

- [x] **13.P1 Metadata table refactor** (Q1a, Q18, Q19). New library-less `titles_metadata` (movie, series, season,
  episode kinds, parent link for episodes and seasons, `provider` plus `provider_id`, unique on the pair, `fetched_at`
  and a TTL for refreshes) and `title_aliases` (title id, language, type, text). The metadata columns of
  movies, series, seasons and episodes move into it, and library items link to it; episode and season rows exist
  only for series a library holds. Migration, backfill, and every consumer updated. This is the largest task.
- [x] **13.P2 Settings and config rework** (Q2). Each setting declares key, type, default, label, description and
  page in one place. Admin keys use the `admin.settings.*` prefix; pages (Users, Roles, Jobs) are registry entries
  under `admin.pages.*`. Contract change to `GET/PATCH /api/v1/admin/config`; the existing keys are inventoried
  and aliased or renamed.
- [x] **13.P3 User settings registry** (Q2, after 15.1). Server-side keys under `user.settings.*` with label and
  description (default audio/subtitle language and similar), and the in-app pages that KOW owns merged client-side.
- [x] **13.P4 Demotion ends sessions** (Q9). Verify the existing behaviour; if a demoted admin keeps a session,
  revoke sessions on demotion. Must land before the admin search ships.
- [x] **13.P5 Remote provider mock server** (Q27). A small stand-in for the TMDB API used by every test and by the
  mock, so no test calls the real API or spends its rate limit.

Search tasks:

- [x] **13.0 Contract and checks** (after the walkthrough). Verify: FTS5 and `unicode61` are compiled into
  `modernc.org/sqlite`; TMDB detail calls can append alternative titles and translations; the provider's cache-term
  limits (sets the `titles_metadata` refresh TTL). Then write the OpenAPI additions: `GET /api/v1/search`,
  `GET /api/v1/search/online`, the admin search endpoint, and the config changes from 13.P2; update `docs/api.md`,
  this doc and `kow/MOSS-REQUESTS.md` §16, and close the KOW backlog item blocked on the contract.
- [x] **13.1 Index store and normalisation** (after 13.P1; Q11, Q12, Q16, Q18). A search-store interface with an
  FTS5 implementation (`unicode61`, `remove_diacritics 2`): one index with `kind`, `ref_id`, `library_id`, generic
  weighted columns (`title`, `alt_titles`, `body`, `extra`), and a placements side table. A shared normalisation
  helper (case and accent folding, punctuation, a separator-free variant of each title) used by indexing and
  querying.
- [x] **13.2 Postgres store** (after 13.1; Q16). tsvector with prefix matching and `unaccent`, behind the same
  interface, passing the same contract and relevance tests. A v1 requirement: search is not done without it.
- [x] **13.3 Inline indexing and reindex** (after 13.1; Q17). Update the index in the same transaction as every
  write that changes it (scan, metadata refresh, online-search inserts, placements, library delete). An admin
  `reindex` job and an automatic rebuild when a migration changes the index shape.
- [x] **13.4 Query engine and access filter** (after 13.1; Q8, Q10, Q12, Q14, Q15). Escape plain text into
  phrase and prefix terms; `SxxEyy` structured match and a 4-digit year hint. Rank by tier, owned before discovery,
  kind weight, bm25, `sort_title`, id; libraries last. One access function from the identity context, applied in SQL
  before `LIMIT`, that can express exceptions per library placement. Stable cursor, `kind` and `library_id` filters,
  no totals, 1-character queries allowed.
- [x] **13.5 `GET /api/v1/search`** (after 13.4; Q20, Q23). User-level route; hits carry `kind`, `id`, `title`,
  sub-line, `poster_url`, `library_id` (absent for discovery rows), match tier, `matched` and an optional snippet,
  and the parent series for episodes. Unsupported `kind` returns no hits. Settings and pages from the user registry
  (13.P3) are returned as their own kinds.
- [x] **13.6 Per-library `?q=` on the index** (after 13.5; Q21). Same contract and alphabetical order.
- [x] **13.7 Online search** (after 13.P1, 13.P5; Q1a; replaces 14.5). `GET /api/v1/search/online`: fans out to the
  configured providers, stores every result in `titles_metadata`, answers in one request once all providers have
  replied, short in-memory query cache, a permission (granted to everyone by default) and a per-user rate limit
  (a setting). Never claims local ownership unless the caller can see the library. Per-provider progress is a later
  optimisation.
- [x] **13.8 Admin search** (after 13.P2, 13.P4; Q1, Q2, Q3). A separate admin-only endpoint (403 for non-admins)
  for settings and pages (name plus fuzzy description, typo tolerant, in memory), files and raw paths, users, roles
  and jobs. Never reachable from the in-app search.
- [x] **13.9 Mock parity** (after 13.5, 13.7, 13.8; Q25). Approximate ranking over fixtures, correct access
  filtering for the fixture user and the exact response shape; canned online results; the settings and pages
  registries.
- [x] **13.10 Tests and benchmark** (alongside each task, finished last; Q22, Q27). Access table test (including a
  title in two libraries and cursors), relevance fixture corpus, a p95 under 50 ms benchmark at 10k titles plus
  100k episodes, the same tests on SQLite and Postgres, and online search tests against the provider mock (13.P5).
- [x] **KOW follow-up (in `../kow`, not moss).** Point the header search at `/api/v1/search`: grouped dropdown
  (Titles, Libraries, Pages and settings), "Search Online" always at the bottom of the Titles section, the online
  search page, links built from `kind` and `id`, capped client-side recent searches with a clear action, the admin
  search bar, and the "Continue" / "Play from Beginning" play button. Update `kow/BACKLOG.md`.

### Built (2026-11-03)

What was built, task by task, and where it departs from the plan above.

- **13.P1 Metadata table** (migration 0008). `titles_metadata`, one row per (provider, provider id) for the
  movie, series, season and episode kinds, with a parent link. Season and episode ids are keyed as
  `<series id>/s<n>[e<m>]`. `title_aliases` has language, country, type and text. `movies`, `series`, `seasons`
  and `episodes` gain `metadata_id`.
  - A metadata refresh writes the primary provider's description and links the item. Catalogs from before
    0008 are backfilled at start.
  - **Departure:** the item tables keep their own copy of the fields instead of moving them out. An admin's
    `locked_fields` belong to one item, and with one shared row an edit in one library would change every
    library that holds the title. `titles_metadata` is the canonical, library-less store. The item columns
    are the item's effective values. No other package reads these tables, so a later move only changes
    `internal/catalog`.
  - A search result never overwrites a row filled from a details call.
- **13.P2 Settings registry.** Every `MOSS_*` setting declares a registry name (`admin.settings.<page>.<name>`),
  a label and a page next to its type, default and description, in the one existing registry.
  `GET /api/v1/admin/config` returns `name`, `label` and `page`. `PATCH` accepts the names as aliases of the
  keys, so no existing key is renamed. The admin pages registry (`admin.pages.*`) lives in
  `internal/admin/adminsearch`. There are four new settings under `admin.settings.search.*`: online search for
  users, online searches per minute, alias languages and alias countries. They apply live.
- **13.P3 User settings registry.** `user.settings.*` in `internal/accounts/preferences`, over two new
  preference keys, `audio-language` and `subtitle-language` (`{"version": 1, "language": "fr"}`), plus the
  existing `subtitle-style`. The names are accepted as aliases of the keys, and nothing is renamed.
  `GET /api/v1/me/settings` lists the registry. The client's own pages stay in KOW and are merged there.
- **13.P4 Demotion ends sessions.** Before this, demotion did not revoke sessions: a demoted admin kept a
  session, and a cached session kept `IsAdmin` for a while. Demoting now revokes every session of the user.
  The mock's tokens are fixed per user, so there is nothing to revoke there.
- **13.P5 TMDB stand-in.** `internal/catalog/metadata/tmdb/tmdbstub`, with `cmd/tmdb-stub` to run it. It
  serves the search, details, season, configuration and image endpoints in TMDB's shapes, and counts requests.
  The tests and the mock use it, and so can a local moss: set `MOSS_TMDB_BASE_URL`, a new setting for a
  stand-in.
- **13.0 Contract.** Spec 0.27.0 adds `search`, `searchOnline`, `getTitleMetadata`, `listUserSettings`,
  `adminSearch` and `reindexSearch`, plus the config fields. TMDB details calls now append
  `alternative_titles` and `translations`, which costs no extra request (Q19). The tests verify that FTS5
  `unicode61` is present in `modernc.org/sqlite`. TMDB's terms (section 1.C) forbid caching its data for longer than
  6 months. `admin.settings.search.metadata_max_age` (default 150 days, capped at 180) bounds `titles_metadata`: a sweep
  a minute after start, then daily, fetches expired rows again when a library holds them and deletes the rest
  (`metadata.Service.SweepTitles`).
- **13.1-13.4 Index and query.** `internal/catalog/search`.
  - Tables: `search_docs` plus FTS5 on SQLite (`search_fts`, and `search_title_fts` for titles alone), and
    generated `tsv` / `tsv_title` tsvector columns on Postgres. Text is folded in Go (`golang.org/x/text`,
    already in the module graph), so neither driver needs `unaccent`.
  - The package owns this schema, not a migration, and rebuilds it when `schemaVersion` changes.
  - Indexing runs inline, in the write's transaction.
  - Discovery entries are `titles_metadata` movie and series rows. One is hidden from callers who can see a
    library that holds it. Aliases are indexed by the configured languages and countries.
  - Queries run as phases in rank order, each a slice with a cheap source, and stop when the page is full.
  - Within the exact and title-prefix tiers the score is the shorter title, not bm25.
  - A 4-digit year is matched as text and also ranks equal tiers.
  - The series title is matched only with `SxxEyy`.
  - A caller with no grants still gets discovery hits.
- **13.5 / 13.6.** As specified. User settings come after every title and library, as `kind: setting`.
  Snippets are `{text, match}` segments built in Go, the same on both drivers. The per-library `?q=` matches
  titles by token prefix on the index.
- **13.7 Online search.** `GET /api/v1/search/online`.
  - It fans out to every provider and kind, stores the results, and answers once all have replied.
  - Each (provider, kind, query, year) is cached in memory for 10 minutes.
  - The permission is "online search for users" (administrators always have it). The per-user limit counts
    provider requests, not cached answers.
  - Errors: 403 `online_search_disabled`, 429 `rate_limited` with `Retry-After`, 503 `no_providers`,
    502 `provider_error`.
  - **Departure:** the permission is a server setting, not a per-role permission, since moss has no
    permission system beyond library grants. It can become a role permission when one exists.
- **13.8 Admin search.** `GET /api/v1/admin/search` (403 for non-admins). It searches pages and settings by
  name and label, then description, with typos tolerated (`internal/platform/registry`, an optimal string
  alignment distance). It also searches files by raw path (substring), users, roles and jobs. Values are never
  searched.
- **13.9 Mock.** It serves every new route. Online search answers from the stand-in's catalogue, and the
  admin search runs moss's own handler over the fixtures. Ranking is approximate.
- **13.10 Tests.**
  - Index contract, relevance, access, discovery and alias tests run on SQLite and Postgres.
  - A real metadata refresh runs against the stand-in.
  - End-to-end HTTP tests cover online search (stand-in, cache, limit, permission), admin search, the user
    settings registry and demotion.
  - `TestSearchLatency` (12k titles plus 100k episodes) measured p95 1.4 ms on SQLite and 1.3 ms on Postgres.
    The full index build took about 16 s on each.
- **KOW** (done in `../kow`, 2026-11-03):
  - `@kow/shared` has the search, online, metadata and admin-search clients, plus recent searches (capped,
    de-duplicated, clearable).
  - The client search pane groups Titles (with "Search online" always last), Libraries, and Pages and settings.
    Every hit opens a page.
  - New pages: `#/title/:id` (movie, or series with seasons and episodes), `#/library/:id`, `#/search/online` and
    `#/discover/:id`.
  - The play button follows Q4: "Continue" from the saved position, with "Play from Beginning" in its menu.
  - The admin header shows moss admin search results under the field.
  - The video plays in the browser's own player, which handles HLS in Safari and on iOS; other browsers wait for
    the KOW player.

Backlog: people and credits (needs credits storage), `spellfix1` typo tolerance for media titles (check
`modernc.org/sqlite` and the Postgres equivalent first), "search as user", requests and per-title grants (own phase,
Q1a and Q8), query operators, per-user boosts, recent searches stored in the per-user settings store.
