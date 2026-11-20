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
- [ ] **Release profiles screen.** After moss item 9: a Release profiles tab on Acquisition, as cards and a dialog
  (terms with scores, required and ignored terms, an "Applies to" choice of movies, shows or both), with a test field. Gate: model and page tests, lint and
  typecheck, a browser check at desktop and 390px, `PAGES.md` and `TOKENS.md` updated.
- [ ] **Remove the "Not built yet" note** on the Sizes tab (and the `.acq-soon` tag) when moss item 8 (file
  naming) ships. Gate: the note and its test are gone; the title field still works.

## Lounge Rooms (synchronized group watching)

Plan: `../moss/docs/lounge-rooms.md` (local file; moss does not track `*.md`).
Approved by the user on 2026-11-20 (playback feature). Order across repos: vod
L1 and L2, then moss L3 to L5, then L7 and L8 here. L6 has no dependency and
can start at any time. Section numbers below are plan sections.

- [ ] **L6. Transport seam in the player** (5.2). No Lounge code.
  1. Tests that pin down `PlayerHost` as it is: resume point on load, loading
     animation then play, quality change keeps position and play state, space
     and `k` toggle, skip, scrub release seeks, click while loading pauses,
     the muted fallback.
  2. `player/transport.ts` (`LocalTransport`): `play`, `pause`, `seek`, `skip`,
     each marked user or automatic. Every element call in `PlayerHost`
     (`toggle`, `skip`, scrub, `pauseLoading`, the loading-screen effects, the
     load and quality handoff) goes through it.
  Gate: the step-1 tests pass before and after step 2; solo playback is
  unchanged in a browser; lint and typecheck.
- [ ] **L7. Sync client** (`apps/app/src/lounge/`, 5.1 to 5.3). After moss L5
  and the re-pinned spec.
  1. `clock.ts`: offset from ping and pong, 8 samples, lowest delay, monotonic
     client clock, fast pings on change, visibility and reconnect.
  2. `socket.ts`: `hello` with capabilities, reconnect with backoff, a new
     `welcome` treated as a fresh join.
  3. `controller.ts` (pure): buffer ahead then land, the drift prompt (2 s for
     3 s; 5 s with no answer syncs up; after Stay ask again at every further
     5 s; reset on pause/play or seek), Joining and `in_sync`.
  4. `driver.ts` and `LoungeTransport`: `requestVideoFrameCallback` sampling,
     measured `play()` delay, seek cost per stream type, real-stall detection,
     reconcile on wake, muted fallback with "Tap to unmute", the loading
     animation as the Joining screen, no pause on mini player expand, no
     progress for room-pass members.
  Gate: unit tests for clock and controller (every threshold, landing,
  re-target, the prompt); two Chrome tabs start within 100 ms of each other
  and stay within 2 s for 10 minutes; lint and typecheck.
- [ ] **L8. Lounge UI** (5.4). After L7.
  1. Lounge widget: header icon in `Shell` `actions` (count, pulse), the
     not-in-a-room list with marks and join by code, the in-a-room view, the
     settings view, the invite picker, Leave. Bottom sheet on a phone. The
     same widget from the player's tools row.
  2. Player: member strip, notices, the prompt slot (join, share, drift, up
     next) with a queue, waiting screen, mini player chip, host-only disabled
     controls.
  3. Elsewhere: "Start a Lounge Room" on the title page (optional name), the
     join route `#/lounge/<code>`, the auto-rejoin card, the admin library
     setting "Allow sharing in Lounge Rooms".
  Gate: page and component tests; a browser check at desktop and 390px;
  manual test matrix (Chrome, Firefox, Safari on macOS, iOS Safari) with a
  throttled network; `PAGES.md` and `TOKENS.md` updated for new patterns; lint
  and typecheck.
