# TODO

The queue of work that needs doing, in the order to take it. When an item is
done, verified (its gate passes), committed and merged, **delete it from this
file**. Nothing here is history; `git log` is. Not-yet-important work lives in
`docs/backlog.md`. An item needs its gate written before it starts.

## Release choice and automation (Sonarr and Radarr style)

Design and reasons: `docs/release-choice.md` (read it first). Sonarr, Radarr and
Prowlarr source for reference: `../reference/` (read only). All three are GPL-3.0
and moss has no license yet: learn the rules from them, but copy no regex, code
or test file. Items 1 to 5 are pure functions on text: no network, no download
client. Request flow and indexer client come last.

- [ ] **1. Release name parser (movies and episodes).** Built in
  `src/release/` (token-based, no regex; plan in `docs/release-parser-plan.md`).
  It also covers the episode forms of item 5 (season and episode, multi-episode,
  season and multi-season packs, daily, mini-series, absolute numbers), because
  the real data is mostly episodes. Output: title and alternate titles, year,
  episodes, source, resolution, modifier and quality, codec, bit depth, HDR,
  audio and channels, service, languages, edition, revision, group, IMDb and
  TMDB id, hardcoded subtitles, and a junk result for empty, hashed and
  password names.
  Gate: `tests/release_corpus.rs`: every hand-checked case in
  `tests/release_corpus/hand.jsonl` passes; agreement with Sonarr and Radarr
  labels on the sample in `tests/release_corpus/arr.jsonl` stays above the
  floors in the test; random and very long input does not panic and stays
  linear; `make check` green.
- [ ] **2. Quality list, quality profile and upgrade rules.** The fixed quality
  list (source, resolution, modifier), profile (ordered items and groups, allowed
  flag, cutoff, upgrade switch), quality sizes in MB per minute of runtime, and
  the upgrade function with its reason codes (`docs/release-choice.md` section
  6). Gate: unit tests for ranking and for each upgrade reason code;
  `make check` green.
- [ ] **3. Custom formats.** Typed conditions (release title, release group,
  edition, language, source, resolution, modifier, size, year, indexer flag, and
  release type for episodes), `negate`, `required`, the type-grouped match rule,
  per-profile scores, minimum, cutoff and minimum-upgrade scores. Gate: unit tests
  for the match rule, scoring and the three score settings; a profile with a
  custom format score changes the upgrade result; `make check` green.
- [ ] **4. Decision engine and ranking.** One function: release in, list of
  rejections out (reason code plus text), cheap checks first. Includes release
  profile terms (required and ignored, plain or `/regex/`), size, quality allowed,
  minimum score, blocklist check and upgrade over the existing file. A separate
  ranking function for accepted releases. Gate: tests on a list of fake releases;
  every reason code is reachable by a test; the ranking order matches section 6
  of the finding; `make check` green.
- [ ] **5. Anime numbering.** The parser (item 1) reads absolute numbers but
  does not map them to seasons, and does not use scene numbering. Map absolute
  numbers to season and episode with the TVDB or TMDB episode guide, and decide
  if moss needs scene mapping (Sonarr's `SceneMappings` table). Gate: tests on
  a fake guide; names with absolute numbers resolve to the right episode;
  `make check` green.
- [ ] **6. Request record, search trigger, Newznab/Torznab client and
  blocklist.** Replaces the bare `wanted` flag (see "Wanted titles" in
  `docs/backlog.md`). The client talks to any Newznab or Torznab feed, including
  one from Prowlarr; moss does not embed Prowlarr. Behind a trait, so tests use a
  fake feed. Write the gate with the item, after the download source choice in
  `docs/backlog.md` ("Download sources and subtitle fetching") is made.
