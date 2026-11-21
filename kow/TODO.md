# TODO

The queue of work that needs doing, in the order to take it. When an item is
done, verified (its gate passes), committed and merged, **delete it from this
file**. Nothing here is history; `git log` is. Not-yet-important work lives in
`docs/backlog.md`. An item needs its gate written before it starts.

## Home progressive loading

- [ ] Keep Home title cards and Play buttons in place on hover. Move the shimmer to Play when the pointer reaches it. Check both hover targets at desktop width. Check the cards at 390px. Run the Home page tests.

- [ ] Remove the carousel edge highlight from the ultrawide Home backdrop. Gate: check both carousel edges at desktop and ultrawide widths, and run the targeted Home tests.

- [ ] Align the Previous arrow above the ultrawide Home title. Gate: check that the arrow stays in place as the title changes, check desktop and ultrawide layouts, and run the targeted Home tests.

- [ ] Increase the space between the ultrawide Home title block and the first shelf. Gate: check the shelf gap and Previous arrow position at ultrawide widths.

- [ ] Reveal the title page body after the poster-to-hero expansion completes. Gate: transition lifecycle and reduced-motion tests, lint and typecheck; verify the sequence in a browser.

- [ ] Make the poster-to-hero opening transition faster and smoother. Gate: title transition tests, lint and typecheck; feel-check the opening in a browser.

- [ ] Show the Home poster play control for playable series as well as movies and resume cards. Gate: Home card tests, lint and typecheck.

- [ ] Expand hero navigation hit areas to the outer thirds and make the Home hero title open its page with press feedback. Gate: Home navigation tests, lint and typecheck; verify hit testing at desktop and phone widths.

- [ ] Fade the title page when returning instead of shrinking its hero into the poster. Gate: title transition and Home navigation tests, lint and typecheck.

- [ ] Add subtle pointer press and release feedback to Home controls. Gate: lint and typecheck; check pointer and reduced-motion behavior on Home.

- [ ] Keep Safari ultrawide backdrop layers synchronized through interrupted transitions. Gate: targeted hero layer tests, app and shared tests, lint and typecheck; verify in Safari.

- [ ] Skip the Home backdrop in ultrawide keyboard navigation while keeping its buttons accessible, and keep first-row navigation responsive in Safari. Gate: targeted navigation, focus-delay and responsive tests; app tests, lint and typecheck.

- [ ] Prevent old and new ultrawide backdrops flashing during Safari hero changes. Gate: verify Safari's computed styles and hero switching, app tests and lint; check the transition visually in Safari.

- [ ] Wait for a sustained pointer hover before switching the Home hero while loading artwork immediately. Gate: targeted dwell, cancellation and keyboard tests; app tests, lint and typecheck.

- [ ] Fix the ultrawide Home hero background flicker when hovering the first row. Gate: targeted hero transition tests, app tests and lint; check hover on an ultrawide display.

- [ ] Preload first-row clear art alongside hero backdrops. Gate: targeted preload test, app tests, lint and typecheck.

- [ ] Fade Home card artwork in after it loads, respecting reduced motion. Gate: targeted image load/error tests, app tests, lint and typecheck; visual check with delayed images.

- [ ] Prioritize initial Home requests while preserving parallel loading. Gate: verify request priorities, app tests, typecheck and lint.

- [ ] Show the hero and Continue Watching frames immediately; resolve Continue Watching cards independently and select the first available hero without waiting for later cards. Gate: targeted loading-order tests and app tests, typecheck and lint pass; check Home at desktop and 390px with delayed responses.

## 1. Scheduler admin UI (moss tasks 16.8; pin is 0.35.0, scheduler API is in it)

- [ ] **Finish and verify the scheduler admin pages**: job priorities, progress and
  controls, failed-task inspection and retry, queue and live logs, library
  unprobed/failed files, automatic metadata, per-title refresh, scheduler settings.
  The pages exist (`packages/admin/src/pages/Queue.tsx`, `JobPage.tsx`,
  `SchedulerPages.test.tsx`); review and integrate the work in the tree, do not
  restart it. Gate: `npm run build && npm test && npm run lint && npm run typecheck`
  green, and a browser check at desktop and 390px of the job, queue, task detail
  and library failure flows.
- [ ] **Regenerate `packages/admin/src/api/openapi.json`** (`npm run gen:docs` in
  admin). It says 0.34.0; the pin (`api/PIN.md`) is 0.35.0. Own commit. Gate:
  `info.version` equals the pin and `ApiDocs.test.tsx` passes.

## 2. Browser checks owed

- [ ] **Pages after the one-app move** (Phase 4) and the **library page**
  (`apps/app/src/libraries/LibraryPage.tsx`, built 2026-11-13, never checked): look
  at them at desktop and 390px. Gate: checked, with defects fixed or listed here.

## 3. Library settings, expandable library rows, settings box

Design: mock-up in `design/admin-library-settings/` (option 4 for the rail and tab strip, option 5A for the expandable
rows). Take these in order; each step builds on the one before. moss has one `root_path` per library and no per-library
metadata provider; only `name`, `scan_interval_s` and `auto_metadata` can be patched.

- [ ] **Healthy state.** Add `healthy` to `StatusKind`: nothing queued, running or paused for the library, no failed
  files in its last scan, and `unmatched` and `unprobed` both 0. If counts are unavailable, keep "Scanned". Add
  `StateCheckIcon` so the shape carries the meaning. Gate: `librariesModel` tests for every
  transition; state-pill render test; lint and typecheck.
- [ ] **Settings box.** `SettingsBox` on the `Preview` shell: a section rail on the left (its own look, not the shell
  rail), content on the right, one Done button. Sections: **General** (name, scan interval), **Folders** (the single
  `root_path`, read-only, with a note that a change means delete and recreate) and **Metadata** (automatic metadata
  switch; no provider picker until moss has one). Fields save on change with the "Saved" stamp the Settings page uses.
  Add multi-folder libraries and per-library metadata provider to `MOSS-REQUESTS.md`. Delete `LibraryEditDrawer`. Gate:
  tests for section switching, saving through `useUpdateLibrary`, Escape and focus return; lint and typecheck; browser
  check at 390px and desktop.
- [ ] **Docs.** `GLOSSARY.md`: Settings box, Library details, Healthy, Library settings. Update `PAGES.md` (Libraries
  page and the settings view), `TOKENS.md` and `MOTION.md` (gear, hover ring token) and `docs/decisions.md` (why the
  defaults live in Library settings). Gate: each doc matches the code that shipped in the steps above.

## 4. Acquisition follow-ups

- [ ] **Accept Sonarr and Radarr custom format JSON** in the format import dialog (`FormatTransfer.tsx`), as
  pasted from guides: `specifications` with `fields`. Wait for moss item 10's mapping table. Gate: converter
  tests with real exports, a report of dropped conditions in the dialog, lint and typecheck.
- [ ] **File naming screen.** A Naming tab on Acquisition for the moss naming settings (`/admin/naming`: the five formats, colon and multi-episode options, default release groups) with a sample line from `POST /admin/naming/test`, and a rename dialog per library (preview table, then apply). Gate: model and page tests, lint and typecheck, a browser check at desktop and 390px, `PAGES.md` and `TOKENS.md` updated.
- [ ] **Release profiles screen.** After moss item 9: a Release profiles tab on Acquisition, as cards and a dialog
  (terms with scores, required and ignored terms, an "Applies to" choice of movies, shows or both), with a test field. Gate: model and page tests, lint and
  typecheck, a browser check at desktop and 390px, `PAGES.md` and `TOKENS.md` updated.

## Lounge Rooms (synchronized group watching)

Plan: `../moss/docs/lounge-rooms.md` (local only). L1 to L9 are merged. One part of the L8 gate is still open.

- [ ] **L8 (rest). Safari and iOS Safari matrix.** Already done: Chrome and Firefox guests (sync median 10 to 33 ms,
  no re-land), a hidden Chrome tab, blocked autoplay, and a throttled guest (8 Mbps: the room waits for the first two
  stalls, then the guest catches up alone). Automated Safari reported its window as hidden because the screen was
  locked. In that state it drifted about 200 ms and was not stable. Results: `/tmp/lounge-e2e/matrix.json`.
  Gate: with the screen unlocked, a Chrome host and a Safari guest in a visible window, 3 fresh rooms. The sync
  median is 40 ms or less over 20 s from Play. Pause, seek, host-only controls, and leave and rejoin all pass. On a
  real iPhone (iOS Safari), join by code, then play, pause and seek follow the host, and "Tap to unmute" works.
  Record the numbers here or in the plan, then delete this item.
- [ ] **L10. Lounge Rooms browser suite** (`e2e/`, Playwright, `npm run e2e`; not part of `npm test`). Replaces the
  throwaway scripts in `/tmp/lounge-e2e`. A setup script starts moss with throwaway data (like `./dev clean`) and kow
  dev on free ports, and creates the test users through the admin API. Two browser contexts per test (host and
  guest), positions read through `timelineOffsetMs`. Cases: start a room and join by code (the player opens); join
  from the room list; sync (median |host−guest| ≤ 40 ms over 20 s); pause; seek; host-only controls and settings
  apply; leave and rejoin (one strip entry per user); the resume card after a reload; the late-joiner prompt; blocked
  autoplay (Chrome); a hidden guest tab; no sideways overflow at 390 px on home, title, join and player pages.
  Projects: Chromium for all cases, Firefox for the sync cases. Gate: `npm run e2e` passes 3 runs in a row on macOS;
  each case fails when its fix is reverted (spot check: the join-by-code fix `bbbcd9a` and the flat `set_settings`
  fix); README section on how to run it; lint and typecheck.
- [ ] **L12. Lounge gaps found by the audit (kow part).** Plan 5.4 pieces that are not built: the Up Next prompt in
  the prompt slot (countdown, Play now = `next_now`, Cancel = `cancel_next`, under the control policy); End room for
  the host in the widget (confirm; not for the acting host); uninvite in the invite view; "Catching up on your own"
  with Rejoin (`rejoin_gate`); the host's Leave confirmation names the new host; a controller test for a room that
  pauses during a landing. Gate: component and controller tests, `wire-examples.json` re-copied from moss, lint,
  typecheck, a browser check at 390 px and desktop.
- [ ] **Safari refuses 4K HDR10 HEVC remux** (found 2026-11-21 in the Lounge Safari runs; not Lounge code). kow's
  capability probe (`apps/app/src/title/capabilities.ts`) asks for `hvc1.1.6.L93.B0` (Main, SDR, 1080p), so moss serves
  the 4K PQ Main 10 remux (`CODECS="hvc1.2.4.H150.90,ec-3"`, `VIDEO-RANGE=PQ`), and Safari 27 fails at the master
  playlist (`video.error` 3). The media playlist alone loads. Evidence: `/tmp/l8b`. Ask the user before changing
  playback behaviour. Gate: find which part Safari refuses (10-bit, PQ, level 150, or the master); kow probes what it
  sends with `mediaCapabilities` (profile, `transferFunction: 'pq'`, size), or moss picks a variant Safari plays;
  "The Biggest Little Farm: The Return" plays in Safari 27 and still plays as remux in Chrome.
