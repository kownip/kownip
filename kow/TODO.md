# TODO

The queue of work that needs doing, in the order to take it. When an item is
done, verified (its gate passes), committed and merged, **delete it from this
file**. Nothing here is history; `git log` is. Not-yet-important work lives in
`docs/backlog.md`. An item needs its gate written before it starts.

## Modern web platform pass

- [ ] Check the native dialog, popover and IME changes in Safari (Chrome is checked at desktop and 390px). Gate: in Safari, open a drawer, a drawer over a drawer, a page confirm, the keyboard shortcuts preview and a menu inside a drawer; Escape and the backdrop close only the top layer; the episode description expands (max-height fallback); with a Japanese IME, Enter that picks a candidate in the Lounge name field does not submit.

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

## Lounge Rooms (synchronized group watching)

Plan: `../moss/docs/lounge-rooms.md` (local only). L1 to L9 are merged. One part of the L8 gate is still open.

- [ ] **L8 (rest). Safari and iOS Safari matrix.** Done: Chrome and Firefox guests, a hidden tab, blocked autoplay,
  a throttled guest, the browser suite (`npm run e2e`). Safari (macOS, visible): join, pause, seek, host-only and
  rejoin pass; sync fails with a steady offset of 53 to 251 ms. iOS 27.2 Simulator: join, play, pause and seek pass
  (load-before-play fix); a steady start offset of about 110 ms; "Tap to unmute" shows but the tap is unverified
  because the Mac's audio output hung. Both offsets are on native HLS: find why the driver's start correction does
  not remove them. Evidence: `/tmp/lounge-e2e/matrix.json` (`l8_safari`, `l19_ios`). Gate: with working audio and an
  unlocked screen, Chrome host + Safari guest, 3 fresh rooms, median ≤ 40 ms; iOS guest median ≤ 40 ms and the
  unmute tap works; `npm run e2e` passes without `E2E_NO_AUDIO`. Record the numbers, then delete this item.
- [ ] **Safari refuses 4K HDR10 HEVC remux** (found 2026-11-21 in the Lounge Safari runs; not Lounge code). kow's
  capability probe (`apps/app/src/title/capabilities.ts`) asks for `hvc1.1.6.L93.B0` (Main, SDR, 1080p), so moss serves
  the 4K PQ Main 10 remux (`CODECS="hvc1.2.4.H150.90,ec-3"`, `VIDEO-RANGE=PQ`), and Safari 27 fails at the master
  playlist (`video.error` 3). The media playlist alone loads. Evidence: `/tmp/l8b`. Ask the user before changing
  playback behaviour. Gate: find which part Safari refuses (10-bit, PQ, level 150, or the master); kow probes what it
  sends with `mediaCapabilities` (profile, `transferFunction: 'pq'`, size), or moss picks a variant Safari plays;
  "The Biggest Little Farm: The Return" plays in Safari 27 and still plays as remux in Chrome.

## Passkeys and OIDC provider (waits on moss `TODO.md` P1 to P7)

Design: `../moss/docs/passkeys-oidc.md`. Re-pin the moss spec after each moss item lands. Hide every passkey and OIDC
control when `/api/v1/server` reports `passkeys: false` or `oidc_provider: false`.

- [ ] **K1. Sign in with a passkey** (after moss P2): button on the login page, plus browser autofill (conditional UI).
  Gate: component tests with a mocked `navigator.credentials`; checked by hand in a browser against `./dev` over HTTPS.
- [ ] **K2. Account → Passkeys** (after P2): list, add, rename, remove, remove password. Gate: component tests including
  the `last_sign_in_method` refusal; checked by hand.
- [ ] **K3. Login codes** (after P3): admin "Create login link" on a user, with copy and expiry; `/#/login/code/<code>`
  signs in and offers to add a passkey. Gate: component tests; link used once by hand.
- [ ] **K4. Admin → Apps (OIDC clients)** (after P5): list, create, edit, secrets shown once, allowed roles, claims
  preview, key rotation. Gate: component tests for each form and refusal.
- [ ] **K5. Authorize and consent page** (after P6): `/#/authorize/<id>` signs in if needed, shows the app and scopes,
  approves or denies. Gate: component tests; a full sign-in from a test client by hand.
- [ ] **K6. Account → Connected apps** (after P7): list and revoke. Gate: component tests.
