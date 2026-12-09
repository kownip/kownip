# TODO

The queue of work that needs doing, in the order to take it. When an item is
done, verified (its gate passes), committed and merged, **delete it from this
file**. Nothing here is history; `git log` is. Not-yet-important work lives in
`docs/backlog.md`. An item needs its gate written before it starts.

- [ ] Default port 23976, after moss DP1 is committed: run `api/sync.sh` and `npm run gen:api`; change the example address in `StrmExport.tsx`, the sample addresses in `OtherApps.test.tsx` and `PhoneLibraries.test.tsx`, the `vite.config.ts` comment, the README, and `RESERVED_PORTS` in `e2e/support/env.ts`. The SABnzbd and qBittorrent 8080 defaults stay. Gate: tests for the changed components, lint and typecheck.

- [ ] Mobile view work (scope set with the user as it goes). Gate: tests for changed components, lint and typecheck; check 390px on a real phone and desktop. Branch: feat/mobile-view, worktree: /Users/littlerandom/development/kownip-worktrees/mobile-view/kow
- [ ] Ask moss for sized images: `srcset`/`sizes` with moss `?w=` (320, 640, 960, 1280, 1920) on sign-in strips, Home hero and shelves, title backdrops, posters and episode stills. Waits for moss "Image sizes" in the pinned spec. Gate: tests that each image picks a `w` for its layout width; check the network panel at 390px and desktop.
- [ ] Assorted UI fixes and updates, asked by the user one at a time in one session (scope set as it goes). Gate: tests for changed components, lint and typecheck; desktop and 390px check of each change. Branch: feat/ui-polish, worktree: /Users/littlerandom/development/kownip-worktrees/ui-polish/kow
  - [ ] Episode row actions (title page, selected episode): keep Continue, Restart, Watched, Details and Subtitles on one row. When space runs short, labels collapse to icons in order: Details first, then Subtitles, then Play (Continue).
  - [ ] Episode row spec line ("1080p · HEVC · … · Transcodes to play") is missing until an episode is played: moss leaves `.kownip-stream` files unprobed until first play (investigating the cause).
  - [ ] Open question: moss to send quality names on grabs and history (non-admins see keys).
- [ ] Match the Home and phone navbar logos to the Admin logo. Gate: check the logo color in each navbar stylesheet.

## Title page

- [ ] Check the import-failed screens in a browser (client settings, title page Import failed with Retry import and Pick another release, admin queue row). Gate: desktop and 390px.

- [ ] Show the space full-size episode stills use (moss `GET /api/v1/admin/images/usage`) beside the moss stills settings, after it is in the pinned spec. The settings themselves (`KOWNIP_METADATA_STILLS*`) show on the settings screen with no change. Gate: a test for the usage line; check that the three settings show and save; lint and typecheck; desktop and 390px in a browser.

- [ ] Follow the moss item "Every listed episode is a library episode", after it is in the pinned spec. (1) A
  "Delete title" action for an admin on the library and title pages: confirm, then call the moss delete API; it
  removes the title, its pictures and details. (2) The up-next card: when moss lists skipped episodes, say "E4 is
  not in your library. Up next: E5", then count down as now. When there is no next episode but a missing one, say
  "The next episode, E4, is not in your library" and do not count down. (3) Seasons show "N of M episodes"; a
  season with no files shows as missing. (4) An episode with no file has an `id` now: its details open from it.
  Gate: tests for the delete confirm, both up-next texts and the season count; lint and typecheck; desktop and
  390px in a browser.


## Libraries

- [ ] Refresh the server name in Libraries after Admin saves or resets it. Gate: settings test for the saved name and reset. Branch: fix/library-server-name, worktree: /Users/littlerandom/development/kownip-worktrees/library-server-name/kow

## Modern web platform pass

- [ ] Check the native dialog, popover and IME changes in Safari (Chrome is checked at desktop and 390px). Gate: in Safari, open a drawer, a drawer over a drawer, a page confirm, the keyboard shortcuts preview and a menu inside a drawer; Escape and the backdrop close only the top layer; the episode details panel opens from Details and Previous and Next step through the season; with a Japanese IME, Enter that picks a candidate in the Lounge name field does not submit.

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
  The pages exist (`apps/app/src/admin/pages/Queue.tsx`, `JobPage.tsx`,
  `SchedulerPages.test.tsx`); review and integrate the work in the tree, do not
  restart it. Gate: `npm run build && npm test && npm run lint && npm run typecheck`
  green, and a browser check at desktop and 390px of the job, queue, task detail
  and library failure flows.
- [ ] **Regenerate `apps/app/src/admin/api/openapi.json`** (`npm run gen:docs` in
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
  pasted from guides: `specifications` with `fields`. Wait for moss importer I6 (mapping table in `moss/docs/importer.md` 5.4). Gate: converter
  tests with real exports, a report of dropped conditions in the dialog, lint and typecheck.
- [ ] **Release profiles screen.** After moss importer I3: a Release profiles tab on Acquisition, as cards and a dialog
  (required and ignored terms, indexers, tags and excluded tags, an "Applies to" choice of movies, shows or both), with a test field. Gate: model and page tests, lint and
  typecheck, a browser check at desktop and 390px, `PAGES.md` and `TOKENS.md` updated.

- [ ] **Acquisition settings, delay profiles, profile language and rename switch.** Screens for moss importer I1
  (retention, minimum age, maximum size, propers, paused; rename episodes and rename movies on Naming), I2 (the
  language field on a quality profile) and I4 (delay profiles as an ordered, draggable list with tags). After each
  moss phase is committed and the spec re-pinned. Gate: model and page tests, lint and typecheck, a browser check at
  desktop and 390px.
- [ ] **U4b (kow). Download clients: delete warning for provider-free markers.** After moss U4b and a re-pinned spec. In
  `ClientDependentsDialog.tsx` and `ClientModal.tsx`, warn about Usenet files only when no Usenet provider is left;
  deleting one of several, or changing the provider, gives no such warning. The torrent warning stays. Gate: tests
  for one of several, the last client and a provider change; lint and typecheck; a browser check at desktop and 390px.
- [ ] **Import wizard (Admin → Settings → Import).** After moss importer I8. Steps: add sources (URL and key, or a
  backup zip; several instances), type masked secrets, review the plan (matched indexers and clients to confirm,
  clashes to decide, dropped items with reasons), apply, then the report with the Switch over step (I10). Titles
  step after I9. Design: `moss/docs/importer.md` section 12. Gate: a test per step and its request body, error
  states, lint and typecheck, a browser check at desktop and 390px.

## Lounge Rooms (synchronized group watching)

Plan: `../moss/docs/lounge-rooms.md` (local only). L1 to L13 and the phone, presence and room UI work are merged; their gates are met (L8 Safari: 2026-11-23, medians 35, 7 and 15 ms).

- [ ] **L14 (kow). Acknowledged Lounge commands.** After moss L14 and a re-pinned spec. The driver gives each
  command a `cid` and keeps it until moss answers. With no answer in time, or after a reconnect, it sends the command
  again, unless the room has moved past it (rev). The player stays as the user set it until the answer; a refusal or
  a command that cannot be delivered shows "Couldn't reach the room". Gate: unit tests (resend after a reconnect,
  no resend when the room moved on, a refusal returns the player to the room state); e2e: the guest's socket drops
  right after a pause, and the pause still reaches the room after the reconnect.
- [ ] **Safari refuses 4K HDR10 HEVC remux** (found 2026-11-21 in the Lounge Safari runs; not Lounge code). kow's
  capability probe (`apps/app/src/title/capabilities.ts`) asks for `hvc1.1.6.L93.B0` (Main, SDR, 1080p), so moss serves
  the 4K PQ Main 10 remux (`CODECS="hvc1.2.4.H150.90,ec-3"`, `VIDEO-RANGE=PQ`), and Safari 27 fails at the master
  playlist (`video.error` 3). The media playlist alone loads. Evidence: `/tmp/l8b`. Ask the user before changing
  playback behaviour. Gate: find which part Safari refuses (10-bit, PQ, level 150, or the master); kow probes what it
  sends with `mediaCapabilities` (profile, `transferFunction: 'pq'`, size), or moss picks a variant Safari plays;
  "The Biggest Little Farm: The Return" plays in Safari 27 and still plays as remux in Chrome.

## Media segments (skip intro, recap and credits)

- [ ] Add skip buttons to the player, after moss S4 (segments API) is in the pinned spec. "Skip intro" and "Skip recap"
  while inside the segment; "Skip credits" jumps to the next scene (end of the block), not the file end; next-episode
  autoplay waits for the `final` credits block. Gate: player tests for each kind, a credits block followed by a scene,
  `end_ms` null, no button outside a segment; lint and typecheck; check desktop and 390px in a browser. Branch: feat/media-segments, worktree: /Users/littlerandom/development/kownip-worktrees/media-segments/kow
- [ ] Add the admin segments screen, after moss S4 (admin code now lives in `apps/app/src/admin/`; rebase on `main` first): per item list of segments with every source's candidates, edit,
  lock, delete, re-resolve, "detect now" on a show, season or item; Settings: the detection switch (on by default),
  per-library mode, per-show include/exclude, quiet hours, budget, opt-in community sources; the IntroDB attribution
  line on the About page (only when IntroDB is on).
  Gate: tests for edit, lock and re-resolve; lint and typecheck; check desktop and 390px in a browser. Branch: feat/media-segments, worktree: /Users/littlerandom/development/kownip-worktrees/media-segments/kow

## Optimization report items (agreed 2026-12-08)

Spec: the section with the same id in `optimizations.md`, or in `optimizations-ext.md` for the `-X` ids (local files). Read
the decision line under its heading first. Take them in this order. "Common gate": app and shared tests, lint and typecheck; a
UI change also needs a browser check at 390px and desktop. Each item also gets its entry in `kownip/docs/`.

- [ ] **K-P1-1. Show errors at once, and retry only when it helps** (Opus). One `createQueryClient` with a `shouldRetry`
  rule; mutations never retry. Gate: common gate; `shouldRetry` tests (404 no, 500 and network yes, then stop); stop moss with
  a title page open, start it again, and the page recovers with no reload.
  Branch: perf/optimization-high, worktree: /Users/littlerandom/development/kownip-worktrees/optimization-high/kow
  Status (2026-12-08): committed (`d75319f`, and `b2ff1ce` for the Home rows). The shared part and the Home rows are reviewed. Owed: a
  look at each changed screen, and the moss stop and start check.
- [ ] **K-P1-2. Make the "Up next" countdown keep time** (Sonnet). A `useCountdown` hook with a fixed end time, in Up next and
  the Lounge sync prompt. Decided: it keeps counting while the app is in the background, so the next episode starts. Gate:
  common gate; a hook test where time jumps 30 s in one tick and the action fires exactly once.
  Branch: perf/optimization-high, worktree: /Users/littlerandom/development/kownip-worktrees/optimization-high/kow
  Status (2026-12-08): committed and reviewed (`1d63d5c`). Owed: a check in a real hidden tab and in iOS Safari.
- [ ] **K-C2. Remove the personal shortcuts UI** (Sonnet). Decided: remove it entirely; the user brings it back later as a
  feature. The report's fix (connect it to moss) is not wanted. Remove "Shortcuts and Pins" and the `row-shortcuts` switch
  from Preferences, the shortcuts group on Home (and "Shortcuts and pins" in its search list), the placeholder page
  `#/shortcuts`, and its entries in the top nav and account menu. Keep keyboard shortcuts and their help, and the moss API.
  Gate: common gate; no link to `#/shortcuts` is left; Home's nav and Preferences checked at 390px and desktop.
  Branch: perf/optimization-high, worktree: /Users/littlerandom/development/kownip-worktrees/optimization-high/kow
  Status (2026-12-08): committed and reviewed (`abe5e4c`).
- [ ] **K-C1. Remove the demo and mock data** (Sonnet). Approved 2026-12-04. After K-C2, which removes the last screen that
  uses the invented shortcuts. Gate: common gate; Home, a title, play, back, at 390px and desktop;
  `grep -rn "isDemo\|demoTitle\|home/mock" apps/app/src` finds nothing.
  Branch: perf/optimization-high, worktree: /Users/littlerandom/development/kownip-worktrees/optimization-high/kow
  Status (2026-12-08): committed and reviewed (`38a3b00`). Owed: press Play on a title with a real moss. The buttons that do
  nothing are K-C8.
- [ ] **K-C8. Hide the buttons that do nothing** (Sonnet). Approved 2026-12-08. Hide them until the features exist: "More actions" on the Home
  hero (`HomePage.tsx`, `PhoneHero.tsx`), "My list" / "Watchlist" on a title page (`TitleDetail.tsx`, two layouts), "Mark all watched"
  (`titleMore.tsx`) and the mock actions in the admin Libraries menu (`Libraries.tsx`). Then delete `mockMessage`. Gate: common gate;
  `grep -rn mockMessage apps packages` finds nothing; Home, a title page and Libraries checked at 390px and desktop.
- [ ] **K-C3. Delete the API docs page that no route opens** (Sonnet). Approved 2026-12-04. The page, its 942 KB
  `openapi.json`, its generator and both `gen:docs` scripts. Also delete the item "Regenerate
  `apps/app/src/admin/api/openapi.json`" above: it has no purpose after this. Gate: common gate; `npm run build` still
  makes the admin chunk.
  Branch: perf/optimization-high, worktree: /Users/littlerandom/development/kownip-worktrees/optimization-high/kow
  Status (2026-12-08): committed (`eb5411e`); I checked what it deletes. At the merge, also delete the "Regenerate" item above.
- [ ] **K-P1-3. Stop swipes from misfiring after a screen closes** (Opus). `afterTransition` and `swallowNextClick` helpers in
  Drawer, SwipeRow and heroSwipe, cancelled on unmount. Gate: common gate; tests for both helpers; drawer drag, swipe rows and
  the Home hero at 390px with touch, also with reduced motion.
  Branch: perf/optimization-high, worktree: /Users/littlerandom/development/kownip-worktrees/optimization-high/kow
  Status (2026-12-08): committed and reviewed (`3e97532`). Touch check done in headless Chromium on a test page. Owed: the same
  gestures on the real pages with moss, and on an iPhone.
- [ ] **K-T1. A Home test that failed once** (found 2026-12-08). "keyboard navigation tracks the hero title in its source row" in
  `HomePage.test.tsx` failed in one full run. Not reproduced: 31 runs alone, 12 of the file and one full run under heavy load passed.
  Guess, not confirmed: the test waits for the marker only, then uses elements it read before the hero changed. If it fails again, keep
  the failure text first. Gate: the cause is known; no retry and no longer timeout.
- [ ] **K-P2-5. Describe each data request once** (Sonnet). Query options and key builders per resource; key values do not
  change. After K-P1-1. Gate: common gate per resource; no `queryKey: ['libraries']` outside `queries/`; a library edited in
  admin updates on Home and in admin.
- [ ] **K-X2. Typed API layer from the server's spec** (Opus). Needs K-P2-5. One resource per commit, the lint rule last. A gap
  in the spec is fixed in moss and re-pinned, never in kow's copy. Gate: common gate per resource; a renamed field in the
  schema fails the typecheck; the lint rule bans raw `request` calls outside `queries/` and `shared/api/`.
- [ ] **K-P3-1. Keep only the `canvas` backdrop** (Sonnet). Approved 2026-12-04. Delete the other three variants, their CSS,
  images and generator. Gate: common gate; the glow looks the same on Home and a title page at 390px and desktop.
- [ ] **K-P2-7. Stop a damaged setting from breaking a page** (Sonnet). One storage module with every key in one file; key names
  do not change. Gate: common gate; tests with blocked storage and with damaged values; saved settings survive.
- [ ] **K-X6. Preferences follow the user to every device** (Sonnet). Needs K-P2-7. Decided: recent searches too. Uses moss's
  `/me/preferences/{key}`; add the missing keys to moss and its spec first, then re-pin. Gate: common gate; a setting changed on
  one device shows on another; local values are uploaded once; no flash of the old look.
- [ ] **K-P2-1. Save battery while the player buttons show** (Opus). Gate: common gate; a 10 s performance recording before and
  after; bright and dark scenes in Chrome and Safari.
- [ ] **K-P2-8. Fix the causes behind the silenced lint warnings** (Opus). One file per commit. Gate: common gate per file; the count
  before and after; a manual play test (start, seek, subtitles, next episode, a room with two browsers).
- [ ] **K-X3. Give the video player one clear owner** (Opus). After K-X2, K-P2-1 and K-P2-8. Tell the user before you start. Gate:
  common gate; a manual play test after every step in Safari and Chrome, with a two-browser room.
- [ ] **K-P2-6. Load the Home rows in the supported way** (Sonnet). `useQueries`. Gate: common gate; the Home tests.
- [ ] **K-X5. Keep one saved copy of Home** (Sonnet). After K-X2, K-P2-6 and K-P2-7. Only the kow half; the one-request endpoint
  waits for a measurement. Gate: common gate; Home opens at once and then refreshes, at 390px and desktop.
- [ ] **K-P2-2. Keep following a search after a network drop** (Sonnet). After K-P1-1. Gate: common gate; a search on a series
  survives a short network drop and its message ends with the result.
- [ ] **K-P2-3. Give two different queues two different names** (Sonnet). Gate: common gate; `grep -rn "useQueue\b"` finds nothing.
  Branch: perf/optimization-high, worktree: /Users/littlerandom/development/kownip-worktrees/optimization-high/kow
  Status (2026-12-08): committed and reviewed (`fd4cf21`).
- [ ] **K-P2-4. Ask for news only when something is happening** (Sonnet). After K-P2-3. A new grab must also refresh the queue, so the
  downloads badge still updates within 10 s. Gate: common gate; the requests of an idle Dashboard counted before and after.
- [ ] **K-X1. Admin pages that update by themselves** (Opus). Needs moss M-X4 and K-X2. One page at a time; a timer goes only when its
  replacement works, and polling comes back when the connection is down. Gate: common gate; a job and a download update in an
  open page with no polling; a lost connection recovers.
- [ ] **K-X7. A "Scheduled" section on the admin Jobs page** (Sonnet). Needs moss M-X1 and a re-pinned spec. Each timed job with
  how often it runs, last run, next run and "Run now", like Sonarr's scheduled tasks. Gate: common gate; tests for a schedule
  that never ran, one with no next run, and a failed "Run now".
  Branch: perf/optimization-high, worktree: /Users/littlerandom/development/kownip-worktrees/optimization-high/kow
  Status (2026-12-09): committed with the HTTPS settings section; waits for the merge into main.
- [ ] **K-C4. Switch on the buttons on the Developer page** (Sonnet). Gate: common gate; both files download from the page.
  Branch: perf/optimization-high, worktree: /Users/littlerandom/development/kownip-worktrees/optimization-high/kow
  Status (2026-12-08): committed and reviewed (`494d55f`). Owed: download both files from a real moss.
- [ ] **K-P3-2. Standard timing for the last animations** (Sonnet). Gate: common gate; each changed part checked by eye.
- [ ] **K-P3-3. Remove small leftovers** (Sonnet). Gate: common gate; the logo looks the same.
- [ ] **K-C5. Delete parts that nobody uses** (Sonnet). Gate: common gate; `npm run build`.
- [ ] **K-C6. Delete styling that nothing uses** (Sonnet). After K-C5. Check for class names built at run time. Gate: common gate; every
  changed page checked at 390px and desktop.
- [ ] **K-P3-4. Split the longest files** (Sonnet). After K-X3. Moves only. Gate: common gate after each file.
- [ ] **K-C7. Clear out old experiments and files** (Sonnet). After K-C5 and K-P3-4. Gate: common gate; `npx knip` finds nothing new.
- [ ] **K-P3-5. Remove needless comments** (Sonnet). Last. Gate: common gate; a reviewer samples 20 removed comments.
