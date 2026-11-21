# TODO

The queue of work that needs doing, in the order to take it. When an item is
done, verified (its gate passes), committed and merged, **delete it from this
file**. Nothing here is history; `git log` is. Not-yet-important work lives in
`docs/backlog.md`. An item needs its gate written before it starts.

## Release choice and automation (Sonarr and Radarr style)

Design and reasons: `docs/release-choice.md` (read it first). Sonarr, Radarr and
Prowlarr source for reference: `../reference/` (read only). All three are GPL-3.0
and moss has no license yet: learn the rules from them, but copy no regex, code
or test file. Items 1 to 5 (the release name parser, the quality list, profile and upgrade rules, custom formats with per-profile scores, the decision engine with release profile terms and ranking, and the numbering of anime releases, in `src/release/`, with the admin API of items 2 and 3 in `src/admin/quality/`) are done. Request flow and indexer client come last.

- [ ] **6. Request record, search trigger, Newznab/Torznab client and
  blocklist.** Replaces the bare `wanted` flag (see "Wanted titles" in
  `docs/backlog.md`). The client talks to any Newznab or Torznab feed, including
  one from Prowlarr; moss does not embed Prowlarr. Behind a trait, so tests use a
  fake feed. Write the gate with the item, after the download source choice in
  `docs/backlog.md` ("Download sources and subtitle fetching") is made.

- [ ] **8. File naming: left over.** The engine, the settings API (`/admin/naming`, `/admin/naming/test`) and the rename preview and apply are done. Still to do: (a) by hand, `PUT /admin/naming`, `POST /admin/naming/test`, a read-only folder (403 `files_not_writable`), a busy library (409 `library_busy`), and the `too_long` and `missing_metadata` plan statuses; (b) the kow naming settings screen and rename dialog (`kow/TODO.md`). Gate: (a) shown on a copy of `.content`; (b) as in the kow item.
- [ ] **9. Release profiles: storage, admin API and test route.** (Does not wait for item 6.) `src/release/terms.rs` has the matching
  (must contain, must not contain; no preferred terms); nothing stores or serves it. Before building,
  read the release profile code of both apps in `../reference/` and keep only what they still have (both have
  required and ignored terms, an indexer and tags; Sonarr v5 has an indexer list and excluded tags).
  Each profile has `applies_to`: `movies`, `shows` or `both` (default `both`); a profile applies only to a candidate of that kind (`docs/acquisition-single-set.md` section 3.3). Add a table, CRUD routes under `/api/v1/admin/release-profiles`, a spec entry, and a way to test a release
  name against a profile. Gate: API tests for create, read, change, delete and every refusal reason; a test that a `shows` profile ignores a film and a `both` profile applies to both; tests that a film release meets a `release_type` condition as false and a negated one as true (absent field);
  `make check`. The kow screen follows in `kow/TODO.md`.
- [ ] **10. Importer from Radarr and Sonarr: design first.** Write `docs/importer.md` after item 9 (item 7, per-profile sizes, is done); no code
  in this item. Rules already decided are in `docs/acquisition-single-set.md` section 4 (one pool, sizes become
  per-profile overrides, suffix or merge on a name clash, unknown qualities and look-around patterns reported).
  Also needed: a mapping table for sources, modifiers, languages and indexer flags, and a rule for each setting
  that would clash in one pool (section 4), and the default runtime for an episode with none (110 minutes today).
  Still open: the source API versions, how an API key is read and kept, a dry run before any write, and what to
  do with a second import. Gate: the design is written and read by the owner; it lists a test for each rule.

## Lounge Rooms (synchronized group watching)

- [ ] **L11. Lounge test audit.** Map every scenario in `docs/lounge-rooms.md` section 8 and every settled edge case
  in section 11 to a test by name, in a table in the plan (moss room, actor or socket tests; kow controller, driver
  or component tests). Write the missing tests. A scenario that the code does not meet is a bug: fix it with its
  test, or add an item here. Gate: the table has no empty row; `cargo test --locked` and kow `npm test` pass;
  `make check`.
- [ ] **L12. Lounge gaps found by the audit (moss part).** The `end` client message (plan 4.1; host only, never the
  acting host): the room ends and every member gets `ended`. Account deletion of the host follows plan 3.5 (the role
  moves as on Leave; library access loss in 3.7 still ends the room): a room event with its sim test, called from user
  deletion when that API exists. Gate: room-sim and socket tests, `wire_examples.json` updated, `make check`.
