# TODO

The queue of work that needs doing, in the order to take it. When an item is
done, verified (its gate passes), committed and merged, **delete it from this
file**. Nothing here is history; `git log` is. Not-yet-important work lives in
`docs/backlog.md`. An item needs its gate written before it starts.

- [ ] **Lighter Home loading.** Continue Watching items carry what a card and the hero draw (`library_id`, `genres`,
  `poster_url`, `still_url`, `backdrop_url`, `logo_url`), so a client builds the row from one request. The series
  detail stops embedding each season's cast and crew (133 of 156 KB on a 4-season show; no client reads them) and
  counts episodes without loading them. Gate: progress and catalog tests for the new fields and the slimmer seasons;
  spec updated and re-pinned in kow; `make check`. Branch: perf/home-load, worktree: ../kownip-worktrees/home-load/moss

- [ ] **One series row per show.** (Found 2026-11-28 on Jujutsu Kaisen: three rows for one TMDB id in one
  library, made by imports before `ef3f9f6`; the user's title page was the newest row, while imports attach to the
  oldest, so a working grab looked like a failure.) (1) A library holds one series (or film) per TMDB id: a scan or
  import that would make a second row uses the first, and an existing duplicate is merged into the oldest row
  (episodes, files, watch progress, history, tags, requests). (2) The redownload log says "a release is already on its
  way" (info), not "the search failed", when the found release is already being downloaded. (3) Fix the `poll.rs`
  module comment: a failed import parks as `import_failed`, it is not retried every pass. Gate: scan and import tests
  (a second folder for the same TMDB id uses the first row; two existing rows merge with files, progress and
  history), a redownload test for the log level; spec if the target
  shape shows; `make check`.

- [ ] **Fix the server-info tests broken by the passkeys switch** (found 2026-11-23, after `4f527ba`
  "feat(signin): apply the public URL at once and add a passkeys switch"). `GET /api/v1/server` no longer returns
  `passkeys` (it is null), so `server::tests::server_info_needs_no_sign_in` and
  `server_info_reports_public_url_features` fail (`src/server/tests.rs` 1243, 1269). Decide whether the field moved
  (then update the tests and the spec) or was dropped by mistake (then restore it). Gate: `make check` passes on main.

- [ ] **L14 (moss). Acknowledged Lounge commands.** Every client command (`play`, `pause`, `seek`, `set_item`,
  `next_now`, `set_settings`, ...) carries `cid`, a counter per device. moss answers each one: `ack {cid, rev}`, also
  when the command changes nothing, or `error {code, cid}`. moss drops a repeated `cid` from the same device, so a
  resent command applies once. Plan: add a section to `docs/lounge-rooms.md` (4.1) before code. Gate: room tests (ack
  for an applied command, ack for a no-op, error with cid, a duplicate cid applied once, also after a reconnect);
  spec and `src/lounge/wire_examples.json`; `make check`.

## Media segments (skip intro, recap and credits)

Design: `docs/media-segments.md` (read it first; local file). Client skip buttons: `kow/TODO.md` and
`nip-apple/TODO.md`, after S4 is in the pinned spec. Decided 2026-11-24: off by default, native detection is the only
default source, community databases opt-in; tune on the starr FUSE mounts against Plex x IntroDB. Deferred parts: `docs/backlog.md` "Media segments". Opt-in
submission to the community databases: GitHub issue #7 (low priority).

**Note for feat/media-segments (2026-11-24):** kow's admin portal now lives in `kow/apps/app/src/admin/` (merged
into kow `main` as 0762dfd, refactor/merge-admin). Any kow segments work (admin screen, skip buttons) starts from kow
`main`. The moss branch has no kow changes and is on moss `main` 5a24dec.

**Status (2026-12-01):** S0 to S5 code is merged into main (segment migrations are 0061 to 0063). Still open: the S2 and S3 gates (harness runs on starr data) and the S5 rest below.

- [ ] **S2. Segment evaluation harness.** A dev command; gold set = Plex markers on `ssh starr` cross-referenced with
  the IntroDB export (agree within 5 s). Scores each source or detector: edges within 2 s and 5 s, missed, per kind;
  lists Plex/IntroDB disagreements with native's value for review by hand. Gate: on starr data it reproduces the
  coverage and agreement tables in doc section 3.1.
- [ ] **S3. Native detection: extract and compare** (doc 5.3). Needs S0 and ffmpeg. Per file extract task (lanes
  `disk` + new `segments`, size 1, counts against the transcode process cap): one ffmpeg pass over the intro window
  (25% or 10 min) and the end window, giving PCM for `rusty-chromaprint`, 2 fps grey frames for perceptual hashes,
  silence, black and cut marks; store prints by content key and episode. Per season compare task (lane `cpu`, no
  reads): Hamming alignment of prints and frame hashes, intro 15-120 s in at least 2 episodes, show-wide fallback, end
  window shared span = credits and unmatched content after = post-credits scene; edge snapping (silence -50 dB 0.33 s,
  cut, keyframe, chapter; 5 s in, 2 s out). A time-aware Governor for quiet hours and a daily byte budget per library.
  Tune on a cached sample from the starr FUSE mounts (pull once). Gate: harness on the gold set: intros at least 90%
  within 5 s, credits reported; a test that each file is read once (a second run reads nothing); Governor tests;
  `make check`.
- [ ] **S5. Opt-in community sources** (doc 5.5). Each off by default: IntroDB daily export import (ODbL attribution
  in the server info only when its data is used), TheIntroDB and AniSkip lookups in a lane `introdb_api` with a token
  bucket under 30 per 10 s for TheIntroDB (send `duration_ms` and `details=true`) and under 120 per window for AniSkip;
  honour 429 and `retry_after`. Ask for new items at once, no data after 7 days, data after 30 days. Setting "skip
  detection where community data passed the check" (off). Admin keys per server as secrets (for issue #7 only).
  Gate: stub-server tests (429, cache, refetch ages, budget, duration group); off means no network call; harness score
  per source; `make check`.
- [ ] **Credits detection: small CNN frame classifier** (GitHub issue #8). A per-second credits score from a small
  CNN over the end window, as one input to the detector (verifier for the card rule, sole source for movies and
  episodes with their own end music; audio matching stays first). Training code lives outside moss in
  `../kownip-credits-cnn/`; moss gets an ONNX model and a `tract` inference prototype in new files
  (`src/segments/detect/cnn.rs`). Built on a snapshot of feat/media-segments; integration lands after that branch
  merges. Gate: held-out by show (4 Western TV, 3 anime, 2 Asian drama, 30 movies): credits found, start within 2 s
  and 5 s, median error, early starts over 4 s about 0, compared with audio + cards on the same files; Rick and Morty
  S1 E04/E06/E10 at least as good as the card rule; no credits invented in Criminal Minds S2; model size and CPU time;
  results in `docs/credits-cnn.md`. Branch: feat/credits-cnn, worktree: ../kownip-worktrees/credits-cnn/moss

## Release choice and automation (Sonarr and Radarr style)

Design and reasons: `docs/release-choice.md` (read it first). Sonarr, Radarr and
Prowlarr source for reference: `../reference/` (read only). All three are GPL-3.0
and moss has no license yet: learn the rules from them, but copy no regex, code
or test file. Items 1 to 5 (the release name parser, the quality list, profile and upgrade rules, custom formats with per-profile scores, the decision engine with release profile terms and ranking, and the numbering of anime releases, in `src/release/`, with the admin API of items 2 and 3 in `src/admin/quality/`) are done. Request flow and indexer client come last.

- [ ] **6. Request record, search and grab:** moved to "Indexers and download clients" (D3a to D3d).

- [ ] **8. File naming: left over.** The engine, the settings API (`/admin/naming`, `/admin/naming/test`), the rename preview and apply, and the kow screens (Acquisition → Naming, a library's Rename files) are done. Still to do by hand on a copy of `.content`: `PUT /admin/naming`, `POST /admin/naming/test`, a read-only folder (403 `files_not_writable`), a busy library (409 `library_busy`), and the `too_long` and `missing_metadata` plan statuses. Gate: each shown on the copy.

## Indexers and download clients

Design: `docs/downloaders.md` (read it first). Decided 2026-11-22: indexers are
Newznab and Torznab feeds (Prowlarr feeds included, Prowlarr not embedded);
download clients are outside clients (Sonarr-style adapters) plus two built-in
engines (Usenet on InfiniDysk crates, torrent on librqbit), each with a download
mode and an on-demand mode served through vod's `Source`. SABnzbd, NZBGet and the
torrent clients are GPL: learn from their docs and API, copy no code.

All of D1 to D9 is built and committed, not merged: moss branch `feat/downloaders` (D1 to D6, D8,
D9) and kow branch `feat/acquisition-screens` (D7: the Acquisition tabs Indexers, Download clients,
Search, Activity and Requests, and Request on the Discover page; D9 screens). D9 is per-indexer
limits, back-off, result cache, pages and download client. As built: `docs/downloaders.md`
sections 9 to 11.

D10 (moss and kow branches `feat/request-pages`, on top of the two above): the Acquisition page is split into
Requests, Releases and Download, each with a Settings view, and Naming moves to Library settings. moss adds
`GET /admin/download-queue`, paging and state filters on `GET /admin/grabs`, `DELETE /admin/grabs/{id}`,
`GET /admin/library-profiles`, and title and requester names on requests. Gate: `make check`, kow typecheck, lint,
tests and build, and a browser look at 390px and desktop width (not done by the agent). To merge: look at the kow screens in a browser at 390px and desktop width (not
done by the agent), merge both branches, then delete this section.

- [ ] **D11. Run every indexer Prowlarr runs: design first** (asked 2026-11-25, with the importer). moss
  reads only Newznab and Torznab feeds today, so the importer reports Prowlarr's site-specific (Cardigann YAML
  definition) indexers as not importable. Write `docs/indexer-definitions.md`: how moss would run the definitions
  (search, login and cookies, Cloudflare, rate limits, categories), where the definitions come from and how they are
  kept current, and the license position (the Prowlarr code is GPL; the definitions repository's license must be
  checked before use). No code in this item. Gate: the note is written and read by the owner; it lists a test for each rule.


- [ ] **D15. Search like Sonarr: ids and title, both.** Prowlarr's history on starr (2026-11-26) shows that Sonarr sends two
  searches per episode to each indexer and merges them: `tvsearch` with every id the indexer takes (tvdb, tvmaze, imdb, tmdb)
  plus season and episode, and `tvsearch` with the cleaned title (`JoJos Bizarre Adventure 2012`, the year added to tell
  titles apart) plus season and episode. For anime it also sends `search` `Title 2012 10` and `tvsearch` `q=10` with the ids.
  Radarr sends only `movie` with `imdbid`, and never a title. moss sends one search: ids if the indexer takes any, else the
  title. Add the title search beside the id search for episodes and seasons, merge and dedupe by guid, keep tvmaze ids. Do
  not add a title search for films. After D14. Gate: newznab URL tests for each shape, merge and dedupe tests, query-limit
  accounting; `make check`.

## Other apps read the library (Jellyfin, Emby, Kodi, Infuse, Plex)

Design: `docs/other-apps.md` (local file, so a brief must carry what it needs). Planned 2026-11-30. X1 to X4d
are merged. X3 and U7 share one WebDAV server (design 6.4).

- [ ] **X5. Other apps: checks by hand** (X1 to X4d are merged; these parts of their gates need a person and real
  apps). (1) Jellyfin plays and seeks an on-demand episode from the `.strm` export. (2) WebDAV in Infuse or VLC, rclone
  and Finder. (3) A media server (Jellyfin or Plex) and Sonarr on the same Mac scan a test library through the mount and
  play a file. (4) A 24-hour soak of the mount with no hang. (5) The macOS mount on a standard (non-admin) account. (6)
  The Linux mount on a real Linux host, with Plex or Jellyfin in a second container through `rslave` (Docker Desktop
  passed 2026-12-01). Gate: each one done and its result written in `docs/other-apps.md`.
- [ ] **X4e. Mount setup docs** (kownip-site later): per platform, with the Plex/Jellyfin advice (no scan on change, no
  thumbnails, intro or credits analysis on this library) and the licence notes. Gate: someone who did not write it
  gets a mount on clean macOS and Ubuntu in under 5 minutes. Draft: `docs/local-mount-setup.md` (local, written
  2026-12-01, not yet tried by anyone). Before it ships: Linux release builds and any official Docker image need
  `--features fuse` (the Makefile builds with no features today), and the compose file needs a real image name.

## In-house Usenet engine (decided 2026-11-26: replace InfiniDysk)

Rebuild the built-in Usenet engine in house, both download mode and on-demand (DAV) mode. D17's InfiniDysk patch stays
only as a stopgap until this passes the same tests. Forking InfiniDysk (MIT) as the starting point is allowed, but the
engine must live in moss and be maintained by us; if any InfiniDysk code is used, the docs must say which parts so we
can credit them later (and keep its MIT notice).

Design: `docs/usenet-engine.md` (research: `docs/usenet-engine-research.md`; both local, so a brief must carry what it
needs). Base: InfiniDysk's engine crates copied into `src/usenet/`, credited per section 9 of the design. One item at a
time, after the current title-management and kow work. Each step keeps moss working.

- [ ] **U4. Planner and switch-over.** `plan` (PAR2 names with the 95-100 % size guard, name scoring, layouts,
  members, sample STAT) returning `ImportPlan`; new marker layout format, with no `server` key (markers name no
  provider; reads go to the provider pool; design section 1, decided 2026-12-03); `engine_usenet.rs` and `storage/stream.rs` on
  the new code; remove the InfiniDysk dependencies, the Cargo `[patch]` and the in-memory DB. Gate: planner tests on
  obfuscated, PAR2-named, RAR, 7z and plain NZBs; an on-demand grab end to end on the fake server; a marker imported through one provider plays after
  that client is replaced by another provider; the Night of the
  Living Dead REMUX plays live; on starr one reader does at least 61 MB/s and a seek gets its first byte in under 0.3 s (nzbdav's numbers, design section 11); `cargo tree` shows no infinidysk; `make check`. Also: one `UsenetRuntime` that owns the engine's process-wide state (optimizations.md M-P1-5 group 1, moved here: the new engine gets it from the start; tune the reader preset windows on starr; the probe preset stays strict, and the derived AES key is stored as is (decided 2026-12-04).
- [ ] **U5. Download mode.** Strict wide-window fetch to disk, PAR2 verify and repair (par2-rs), extraction (stored
  copy, rars, sevenz-rust2, external unrar fallback), keep-it from on-demand. Gate: download, repair and extract tests
  with missing blocks; a download uses more than 2 connections; on starr at least 95 MB/s on the baseline release (design section 11, SABnzbd did 105); `make check`.
- [ ] **U6. Health checks on the new engine.** Port V2's checker call to `usenet::health`; the job, table and actions
  stay. The checker reports step changes as events (a `watch` channel), with no sampling; the per-step timing line
  in the check log stays (replaces `StepClock`'s 100 ms poll; optimizations.md M-P2-6). Gate: V2's tests pass on the new engine; `make check`.
- [ ] **U7. WebDAV export.** Read-only `/dav/` (one server with X3: access-key auth, the shared byte server), Range 206, HEAD, PROPFIND depth 0/1, NZB upload; off
  by default. Gate: PROPFIND and Range tests (206, HEAD, bad ranges), auth, a 7z member byte-exact; `make check`.
- [ ] **U8. SABnzbd API.** nzbdav's modes over moss's queue and history (version, status, get_cats, get_config,
  fullstatus, addfile, addurl, queue, history, with deletes). Gate: a test per mode, Sonarr's add-and-poll sequence
  replayed; `make check`.

## Importer (Sonarr, Radarr, Prowlarr)

Design: `docs/importer.md` (read it first; local file, so a subagent brief must carry what it needs). Decided
2026-11-25: a moss import API (connect, dry run, apply) and a kow wizard (Admin → Settings → Import, in `kow/TODO.md`);
sources by live API and by backup zip; several instances of each app; Prowlarr indexers copied direct (the rest is D11);
imported acquisition starts paused until the admin switches over. Reference source in `../reference/` is GPL-3.0: copy
no code, regex or test. Fixtures come from throwaway containers with no real keys. Migrations: take the next free
number at merge (title management and media segments both claim 0048). Take the phases in order.

- [ ] **I1. Acquisition settings (G5) and rename on import (G7).** Retention, minimum age, maximum size, propers mode
  and `paused` (design 7.4); `rename_episodes` and `rename_movies` on the naming config, on by default (7.1); the
  import keeps the release file name when off. Automatic searches do nothing while paused; manual ones still run.
  Gate: API tests for each setting and refusal; decision tests for retention, minimum age, maximum size and each
  propers mode; import tests with rename on and off; a paused requests sweep grabs nothing; `make check`.
- [ ] **I2. Language on quality profiles (G8).** `language` (`any`, `original` or a language name; default `any`) on
  profiles; the decision refuses a release whose parsed languages lack it (5.2). Check that moss stores a title's
  original language; add it if not. Gate: profile API tests; decision tests for any, original and a named language,
  and a release with no parsed language; `make check`.
- [ ] **I3. Release profiles (was item 9).** Storage, CRUD under `/api/v1/admin/release-profiles`, spec, and a route
  that tests a release name against a profile. Fields: name, enabled, `applies_to` (`movies`, `shows`, `both`,
  default `both`), required and ignored terms (`src/release/terms.rs`), an indexer list, tags and excluded tags (tags
  wait for T5; until then the fields are refused). Read both apps' release profile code in `../reference/` first.
  Gate: API tests for create, read, change, delete and every refusal; a `shows` profile ignores a film and a `both`
  profile applies to both; a film release meets a `release_type` condition as false and a negated one as true;
  `make check`. kow screen in `kow/TODO.md`.
- [ ] **I4. Delay profiles (G4).** An ordered list with tags, one default (design 7.3); CRUD and reorder routes; the
  decision engine holds a found release as pending for the delay before an automatic grab (bypass rules
  included). The hold acts in T6's automatic searches; until T6 merges, test it on the requests sweep. Gate: API
  tests (order, one default, refusals); decision tests for each delay, protocol and bypass rule, and the tag
  match; `make check`.
- [ ] **I5. Snapshot and readers.** `ArrSnapshot` (design 3), the API reader (Sonarr v3 and v5, Radarr v3,
  Prowlarr v1; timeouts and a 50 MB cap) and the backup reader (zip limits, zip-slip guard, read-only SQLite,
  schema check), several instances. No writes. Gate: reader tests on fixtures from throwaway containers of each
  app and a backup of each; a test per refusal (bad key, wrong app, too big, bad zip, unknown schema); a test that
  no secret reaches a log line; `make check`.
- [ ] **I6. Mapper, plan and apply: qualities, sizes, custom formats, profiles.** Design 5, 9 and the apply
  transaction. Gate: one test per mapping rule in design 15 for this part (quality table, size overrides, each
  specification and negated split, type-change truth table, pattern refusal, merge and suffix); a dry run writes
  nothing; apply is all-or-nothing; `make check`.
- [ ] **I7. Plan and apply: indexers, clients, path mappings, naming, settings, release and delay profiles, tags.**
  Design 6, 7. Gate: matcher tests for each level (same, likely, possible, none) and the typed-key resolution;
  client and path mapping tests; naming, G7 and G5 clash tests; release and delay profile import; tag
  normalization and collision; `make check`.
- [ ] **I8. Import API, sessions and second import.** Routes under `/api/v1/admin/imports` (design 11), sessions
  (24 h), `imports` and `import_links`, the skip, update and decide rules (design 10), spec. Gate: API tests for
  each route and refusal; a second import of an unchanged source changes nothing; an edited item is offered for
  update; nothing is ever deleted; `make check`; then the kow wizard item can start.
- [ ] **I9. Monitored titles (after T1 and T5 merge).** Root folders to libraries, title matching and the monitor
  mapping (design 8.1, 8.2), as a job, with the search spread (8.3, default 24 h). Gate: tests for each row of the
  8.2 table, the scan-before-match rule, a title moss lacks gets a guide row, the spread of `searched_at`;
  `make check`.
- [ ] **I10. Switch-over.** The report's "Switch over" step and the route that turns `paused` off (8.4). Gate: API
  test; a manual run on a copy of `.data` with the owner's backups (keys typed, never stored): import, then switch
  over, and moss searches.

## Sign in with an outside provider (Google, Apple, any OIDC)

moss as an OIDC client: a person signs in to kownip with an account from a provider
the server admin sets up. Each admin brings their own credentials (their own Google
Cloud or Apple developer app). There is no shared kownip.com relay. This is the
reverse of the OIDC provider that is already built. Needs `KOWNIP_SERVER_PUBLIC_URL`,
because each provider must know the callback address before sign-in.

- [ ] **E1. Design note.** Write `docs/external-sign-in.md` before code. Cover: the
  provider record (preset, issuer, client ID, secret or Apple key, button label, on
  or off); the callback path; state, PKCE and nonce; the ID-token checks; the table
  that links an outside account (issuer + `sub`) to a user; the rules per provider
  (create unknown users or refuse them, link by verified email or not, the role for
  a new user); how a signed-in user links and unlinks an account; how secrets are
  stored and never returned by the API; what happens when the public URL is unset.
  Use the `openidconnect` crate unless the note gives a reason not to. Gate: the
  owner reads the note; it lists a test for each rule.
- [ ] **E2. Generic OIDC client.** Provider storage, admin CRUD under
  `/api/v1/admin/sign-in-providers`, the public list of on providers for the
  sign-in page, the start and callback routes, account links, and spec entries.
  Gate: an end-to-end test that signs in through moss's own OIDC provider (or a
  second moss); tests against a mock provider for a wrong nonce, a wrong issuer,
  an expired token, an unverified email, a refused unknown user and a replayed
  state; API tests for every admin refusal; `make check`.
- [ ] **E3. Google preset.** Fills in the issuer `https://accounts.google.com` and
  shows the redirect URI to copy. Gate: preset tests; a sign-in with a real Google
  Cloud app on `http://localhost` (free; the owner does it when ready).
- [ ] **E4. Apple preset (experimental).** Apple is not standard OIDC: the callback
  is a POST (`response_mode=form_post`); the client secret is a JWT that moss signs
  from the `.p8` key, Team ID and Key ID and renews by itself (6 months at most);
  the name comes only on the first sign-in, as a form field; there is no userinfo
  endpoint; the email can be a relay address, so link by `sub` only. Gate: tests
  against a mock that acts like Apple for each of these points. Mark it
  experimental in the UI until someone with an Apple developer account signs in
  with it.

## Optimization report items (agreed 2026-12-04)

Source: `optimizations.md` in this repo (local file; each item's section is the spec). Each item also gets its
entry in `kownip/docs/` (README section "Recording decisions, changes and verifications"). One commit per item on
the branch; merge into `main` only when the user asks.

- [ ] **Follow-ups decided 2026-12-04 (after the merge of the four optimization branches).** Gate per line; `make check`.
  - [ ] `users::set_disabled` also revokes the user's OIDC refresh tokens (run the `SessionsRevoked` hooks), like the
    admin PATCH does. Gate: a test that disables through `set_disabled` and the refresh grant fails. (Opus)
  - [ ] SQL identifiers as enums (M-P3-7): `UserFlag`, `TitleTable` and the rest replace `&str` table/column
    parameters; reuse `kind.table()`. Same branch as the line above. Gate: no `&str` identifier reaches a `format!`
    SQL string; SQL text unchanged; `make check`. (Opus)
  - [ ] Port the Linux localmount idle sweep to `platform::timer` (skipped in M-P1-3: it does not compile on macOS).
    Gate: `cargo check --features fuse` and its tests in the local `rust:1.100.0-slim-bookworm` Docker image.
  - [ ] `usenet::nntp`: health requests get a reserved share of 1-2 connections, so they cannot starve behind a long
    download queue (strict lanes stay for the rest). Gate: a pool test where health completes while downloads saturate.
  - [ ] `usenet::nntp`: a TLS handshake test with a test-only `rcgen` certificate. Gate: the test passes.
  - [ ] Run the x86_64 yEnc SIMD tests (SSE2, AVX2) on an x86 host (starr, in a Rust container, no providers) before U4.
    Gate: the yEnc fuzz and golden tests pass there.
- [ ] **One calendar and HTTP-date implementation on `chrono`** (M-P3-4, Sonnet; after the 2026-12-04 merge). Gate: the
  five copies and two formatters replaced by `Timestamp` methods; a table test with the edge dates keeps the output bytes;
  `make check`.
- [ ] **One lock policy: `parking_lot`** (M-P3-3, Sonnet). The last moss cleanup: start after every branch above is
  merged (M-C2, M-C3, M-P3-2 included). One module per commit. Gate: no `std::sync::Mutex`/`RwLock` outside
  `tokio::sync`, no poison helpers, `clippy::await_holding_lock` on; `make check`.
- [ ] **Test-only production functions** (M-C3 groups 1-3, Opus; with M-C2 after the three batches merge). Gate: per
  `optimizations.md` M-C3; each missing wire-up reported; no lost coverage; `make check`.
- [ ] **Remove the lint suppressions that hide problems** (M-P3-2, Sonnet; with M-C2 after the three batches merge).
  Gate: each allow in the M-P3-2 table gone; `make check` (clippy `-D warnings`).
- [ ] **Delete unused pub items; turn on `unreachable_pub`** (M-C2, Sonnet). Start only after fix/security-hardening,
  refactor/background-runtime and fix/moss-small-fixes are merged (it touches files all three edit). Gate: the 24 items
  and their orphaned helpers gone; `unreachable_pub` warns on nothing; `make check`.
- [ ] **Drop the prefix indexes on movies and series** (M-P2-5; a separate agent started by the user claims it with
  its branch and worktree). Gate: SQLite and Postgres query plans before and after, no plan worse; `cargo test
  platform::db` and `catalog::`; `make check` before merge.
