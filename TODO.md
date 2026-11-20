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

- [ ] **8. File naming and renaming** ([#6](https://github.com/kownip/moss/issues/6), high priority; does not wait for item 6). Naming
  tokens (title, year, season, episode, quality title, release group, custom formats with an "Include custom
  format when renaming" switch), a rename step with a preview, rules for illegal characters, path length and
  collisions. Design: `docs/file-naming.md` and `docs/file-naming-parity.md` (one config row in `naming_config`; Sonarr/Radarr token syntax; preview then apply by plan id; the switch `include_in_name` lives in each custom format's JSON).
  Build in this order, each step with its tests, `make check` at the end:
  1. Token parser and renderer (`src/naming/`): every token in the doc, `:N` pad and truncate, unknown token refused at save. Tests: each token on a movie and an episode; pad; truncate from start and end; unknown token; empty token collapses its separator.
  2. Cleaning: illegal characters (replace or remove), reserved names, trailing dot and space, 255-byte components, root-escape refusal (`..`, absolute). Tests for each, including a multi-byte cut on a character boundary.
  3. `include_in_name` on custom formats (no migration); `{Custom Formats}` and `{Custom Format:Name}`. Tests: switch off lists nothing; on lists the matching format; spec field round-trips.
  4. Settings and `POST /admin/naming/test`. Tests: read, change, refusals, sample output.
  5. Plan and apply: `rename-preview` and `rename` (statuses `move`, `unchanged`, `collision`, `too_long`, `missing_metadata`); the row's `rel_path` and the file move together; sidecars move; stale plan, running scan and unwritable folder refused. Tests on a temp library: movie, episode, collision on disk, collision inside a plan, nothing changes without apply, `video_files.id` and watch progress kept, the next scan finds no new file.
  6. Spec, then kow: done (note removed, switch in the format editor). Left: a kow naming settings screen and rename dialog.
  Gate: all six steps' tests pass, `make check` clean, and a manual rename of a copy of `.content` shows old and new names before and nothing changed until apply.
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

Plan: `docs/lounge-rooms.md` (local only: `*.md` is not tracked). Read it
before each item. Order across repos: vod L1 and L2 first, then L3 to L5 here,
then kow L7 and L8. Section numbers below are plan sections.

- [ ] **L3. Room core: a pure state machine** (`src/lounge/room.rs`, no I/O, no
  clock; every rule takes `now`). Build in this order, each step with its tests
  from a simulated-client harness (injected delay, jitter, disconnects):
  1. State, phases and the gate (3.1, 3.2): Paused, Playing, Waiting, Ended;
     `position_at`; `rev`; ready tolerance; scheduled start with lead; gate
     deadline from `gate_timeout`; `waiting_on`.
  2. Commands and control (3.3): play, pause, seek, `seen_rev`, toggle
     debounce, seek merge, `control`, `not_allowed`.
  3. Stalls (3.4): `STALL_GRACE`, each `stall_policy`, repeat stalls to
     CatchUp, `rejoin_gate`.
  4. Members and hosts (3.5): per-user membership, devices, Away and offline,
     acting host (5 s handoff, own access required, full powers except end,
     kick-host and transfer), `transfer_acting`, host return, Leave, one room
     at a time.
  5. Late joiners (3.6): Joining, `in_sync`, the join prompt, `wait_for`
     (30 s), `resume_now`, `restarting`.
  6. Item end and up next (3.2): end by projection, seek to the end, up-next
     countdown, `auto_next`, `next_now`, `cancel_next`.
  7. Settings, names and access decisions (3.1, 3.5, 3.7, 3.8): settings
     validation, name rules and the generated name, invites, open, closed and
     hidden listing rules, room passes and share prompts, can't play.
  Gate: every scenario in plan section 8 that needs no socket passes;
  `make check`.
- [ ] **L4. Saved rooms** (3.9). Migration with `lounges`, `lounge_members`,
  `lounge_invites`. Write on every `rev`, and `last_active_at` every 30 s while
  Playing. Load at boot: a Playing room comes back Paused at
  `position_at(last_active_at)`. Nobody connected: Paused. End and delete
  after 7 days with nobody connected. Gate: tests for restart (Paused at the
  right position), idle end, one room per user, rows deleted on end;
  `make check`.
- [ ] **L5. Transport and access** (3.7, 3.9, 3.10, 4).
  1. axum `ws` feature; the room actor (one tokio task per room) and registry;
     outbound `watch` snapshot plus bounded event queue.
  2. Routes: create, lookup by code, room list, `current`, the WebSocket.
     Origin check (exact match), 4 KiB messages, 20 messages per second, 5
     wrong codes per minute, Ping every 20 s, Away after 45 s with no Pong.
  3. Room passes in `/playback` (optional `lounge` id); a progress write that
     relies on a room pass is refused.
  4. `lounge_sharing` library column (migration, default true) in the admin
     library API.
  5. Access store and catalog changes notify the registry; a 60 s sweep as a
     fallback (3.7).
  6. Admin room list. OpenAPI for all of it; re-pin the spec in kow.
  Gate: integration tests with a real socket and two clients (sync messages,
  a foreign Origin refused, a flood closed, revoked access removes a member, a
  deleted file ends the room, a pass allows `/playback` only in the room);
  `make check`.
- [ ] **L9. Polish.** Drift telemetry from `report` as a histogram in
  `/metrics`. Gate: the histogram shows in `/metrics` during a two-client test.
