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

- [ ] **7. Per-profile size limits** (moss part; the kow dialog follows in `kow/TODO.md`). Design:
  `docs/acquisition-single-set.md` section 3.2. A profile gets `sizes: [{ quality, min, preferred, max }]`, an
  override for each quality it lists; no entry means the global table. Old stored bodies read as no overrides
  (`#[serde(default)]`, no migration). Same `SizeLimits::validate()` as the global limits; a quality must be
  one of the profile's items and appear once. A group name or unknown key fails as a bad body (the field is the
  `Quality` enum). A refusal names the quality (`details.quality`) with new reason codes. `limits_of` takes the
  profile and reads its entry first, then the global table; it serves both the size check
  (`src/release/decision.rs`) and the preferred-size ranking (`src/release/rank.rs`). `Profile` stops deriving
  `Eq` (`f64`); update the struct literals in the tests. The global table and the quality routes do not change.
  Update `api/openapi.yaml` (profile body, new refusal reasons). Gate: unit tests that an override beats the global
  table, that no override falls back, that an old body still loads, and decision tests for a release that
  passes the global limits but fails the override (and the reverse), and a ranking test that prefers the override's preferred size; API tests for create, change, read-back
  and each refusal; `make check`.
- [ ] **8. File naming and renaming** ([#6](https://github.com/kownip/moss/issues/6), high priority; does not wait for item 6). Naming
  tokens (title, year, season, episode, quality title, release group, custom formats with an "Include custom
  format when renaming" switch), a rename step with a preview, rules for illegal characters, path length and
  collisions. Gate: written with the item; it ends by removing the kow "Not built yet" note on the Sizes tab.
- [ ] **9. Release profiles: storage, admin API and test route.** (Does not wait for item 6.) `src/release/terms.rs` has the matching
  (must contain, must not contain; no preferred terms); nothing stores or serves it. Before building,
  read the release profile code of both apps in `../reference/` and keep only what they still have (both have
  required and ignored terms, an indexer and tags; Sonarr v5 has an indexer list and excluded tags).
  Each profile has `applies_to`: `movies`, `shows` or `both` (default `both`); a profile applies only to a candidate of that kind (`docs/acquisition-single-set.md` section 3.3). Add a table, CRUD routes under `/api/v1/admin/release-profiles`, a spec entry, and a way to test a release
  name against a profile. Gate: API tests for create, read, change, delete and every refusal reason; a test that a `shows` profile ignores a film and a `both` profile applies to both; tests that a film release meets a `release_type` condition as false and a negated one as true (absent field);
  `make check`. The kow screen follows in `kow/TODO.md`.
- [ ] **10. Importer from Radarr and Sonarr: design first.** Write `docs/importer.md` after items 7 and 9; no code
  in this item. Rules already decided are in `docs/acquisition-single-set.md` section 4 (one pool, sizes become
  per-profile overrides, suffix or merge on a name clash, unknown qualities and look-around patterns reported).
  Also needed: a mapping table for sources, modifiers, languages and indexer flags, and a rule for each setting
  that would clash in one pool (section 4), and the default runtime for an episode with none (110 minutes today).
  Still open: the source API versions, how an API key is read and kept, a dry run before any write, and what to
  do with a second import. Gate: the design is written and read by the owner; it lists a test for each rule.
