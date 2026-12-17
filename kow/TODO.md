# TODO

The queue of work that needs doing, in the order to take it. When an item is
done, verified (its gate passes), committed and merged, **delete it from this
file**. Nothing here is history; `git log` is. Not-yet-important work lives in
`docs/backlog.md`. An item needs its gate written before it starts.

- [ ] **Manual checks owed (from merged work, collected 2026-12-10).** Each needs a person, a real moss, or a device.
  - Ask moss for sized images: a real moss and TMDB; dpr above 1 in a browser.
  - Space used by full-size stills: a real moss.
  - Every listed episode is a library episode: a real moss and a real room.
  - Skip buttons and admin segments screen: a real moss; Safari and iOS by hand. (kow has no About page: the IntroDB licence line
    shows on the Dashboard and in Segments settings while moss lists it. After moss M-N4 changes the IntroDB default, run `npm run gen:api`.)
  - K-P1-1: look at each changed screen; the moss stop and start check (title page recovers with no reload).
  - K-P1-2: a real hidden tab and iOS Safari.
  - K-C1: press Play on a title with a real moss.
  - K-C8: admin Libraries at 390px; a series page with episodes.
  - K-P1-3: the same gestures on the real pages with moss, and on an iPhone.
  - K-N1: Safari and a phone, on a session signed in over 10 minutes ago, with both confirm paths.
  - K-P2-5: Home, a title page and admin in a browser with a real moss.
  - K-X2: the pages with a real moss.
  - K-P3-1: a look on an iPhone.
  - K-P2-7: Safari with blocked storage, and two real tabs.
  - K-P2-1: Safari itself, a phone, a real 4K file.
  - K-P2-8: Safari, a phone, a real moss, a real two-person room.
  - K-X3: Safari, a phone, a real moss, a real two-person room.
  - K-P2-6: Home with a real moss.
  - K-X5: Safari, a phone, a real moss, two users in one browser.
  - K-P2-2: a search on a real series with a short network drop.
  - K-P2-4: count the requests of an idle Dashboard; the downloads badge with a real grab.
  - K-X1: a real moss, the public address, a phone.
  - K-X7: a real moss, a real certificate, a phone.
  - K-C4: download both files from the Developer page of a real moss.
  - K-P3-2: look at the three timing changes in motion (list skeletons, busy pulse, side rail scale).
  - K-P3-3: a passkey sign-in and a Watch Together room with two people against a real moss.
  - K-C6: the Watch Together widget, the phone library page and an expanded row on admin Libraries.

- [ ] Default port 23976, after moss DP1 is committed: run `npm run gen:api`; change the example address in `StrmExport.tsx`, the sample addresses in `OtherApps.test.tsx` and `PhoneLibraries.test.tsx`, the `vite.config.ts` comment, the README, and `RESERVED_PORTS` in `e2e/support/env.ts`. The SABnzbd and qBittorrent 8080 defaults stay. Gate: tests for the changed components, lint and typecheck.

- [ ] Mobile view work (scope set with the user as it goes). Gate: tests for changed components, lint and typecheck; check 390px on a real phone and desktop.
- [ ] Assorted UI fixes and updates, asked by the user one at a time in one session (scope set as it goes). Gate: tests for changed components, lint and typecheck; desktop and 390px check of each change.
  - [ ] Episode row actions (title page, selected episode): keep Continue, Restart, Watched, Details and Subtitles on one row. When space runs short, labels collapse to icons in order: Details first, then Subtitles, then Play (Continue).
  - [ ] Episode list: a click on the open episode closes it; shift and cmd/ctrl click mark several episodes with a floating action strip; a List/Table view switch (the table is for administrators: a Status column (quality, download, not aired, missing only while monitored), video, audio and subtitles as badges, an Intro/Credits bar with one word (Both, Intro, Outro, None) that opens the Intro/Credits dialog, a Monitored column, shown while the series is monitored, whose bookmark turns the episode on or off, with a Search button beside a monitored one; Previous/Next season steps under the table; a two-line phone layout); Delete (admin, an episode with a file) as the last menu entry, with a confirm; menu labels without "…". The strip also turns monitoring on or off. Open: more bulk actions (Manual Search). Gate: tests for the changed components, lint, typecheck; desktop check. Branch: kow/episode-list-multiselect-compact-view, worktree: .worktrees/kownip-server/t3-a448389f-2b445eefca41a1ca/kow
  - [ ] Episode row spec line ("1080p · HEVC · … · Transcodes to play") is missing until an episode is played: moss leaves `.kownip-stream` files unprobed until first play (investigating the cause).
- [ ] Home while metadata fills in (kow and moss): posters first, live updates over the event stream (kind `library`), better cards and hero without art, the Previous arrow off the text. Gate: moss tests for the event, the ETag and the art order; kow tests for the changed parts; a real fill-in seen in the browser at desktop and 390px with no reload. Branch: feat/live-home, worktree: /Users/littlerandom/development/kownip-worktrees/live-home/kownip
- [ ] **Home search pane has no accessible name.** (Found 2026-12-09 by `verify-kownip`.) `Glass` takes `role` as a material name, so
  the pane's `aria-label="Search"` is on an element with no role and is ignored. Give the pane a real role and name. Gate: a test that
  finds the pane by role and name; change `.hm-finder` to that role in `verify-kownip` (journey `search-pane`, map `search-pane.md`).
- [ ] Match the Home and phone navbar logos to the Admin logo. Gate: check the logo color in each navbar stylesheet.

## Title page

- [ ] Episode status control center: status pills tinted per state and clickable (open a status modal with a timeline and every action), no Details button or status card on the row, the title opens episode details, the "…" menu holds every row action, no empty bar on a lane with nothing moving. Gate: tests for changed components, lint and typecheck; desktop and 390px check. Branch: kow/episode-import-control-modal, worktree: /Users/littlerandom/.worktrees/kownip-server/t3-da302b36-4303ce17a9666d08

- [ ] Check the import-failed screens in a browser (client settings, title page Import failed with Retry import and Pick another release, admin queue row). Gate: desktop and 390px.


## Modern web platform pass

- [ ] Check the native dialog, popover and IME changes in Safari (Chrome is checked at desktop and 390px). Gate: in Safari, open a drawer, a drawer over a drawer, a page confirm, the keyboard shortcuts preview and a menu inside a drawer; Escape and the backdrop close only the top layer; the episode details panel opens from Details and Previous and Next step through the season; with a Japanese IME, Enter that picks a candidate in the room name field does not submit.

## Home progressive loading

Status (2026-12-08): the code for every item below is in place (see `kownip-server/docs/todo-check-2026-12-08.md`); the machine checks run in
`kownip-worktrees/home-cache/kow` on top of K-X5. Status (2026-12-09): machine checks done in Chromium and WebKit at 390, 1440 and
3440x1440 (evidence in the agent's report and `kownip-server/docs/kow-image-sizes.md`); two failures fixed: the wide Home page scrolled
sideways (`581f3e2`), and with reduced motion a card picture stayed under its skeleton (`057c773`). Owed: real Safari (K24, K26, the
Safari part of K25), the feel-check of the poster-to-hero opening (a person), a real ultrawide display; the hero's middle on a phone
does not open the title (check whether that is intended).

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

## 2. Browser checks owed

- [ ] **Pages after the one-app move** (Phase 4) and the **library page**
  (`apps/app/src/libraries/LibraryPage.tsx`, built 2026-11-13, never checked): look
  at them at desktop and 390px. Gate: checked, with defects fixed or listed here.

## 3. Library settings, expandable library rows, settings box

Design: mock-up in `design/admin-library-settings/` (option 4 for the rail and tab strip, option 5A for the expandable
rows). Take these in order; each step builds on the one before. moss has one `root_path` per library and no per-library
metadata provider; only `name`, `scan_interval_s` and `auto_metadata` can be patched.

Decided 2026-12-09 (night question 7): the centred Edit library modal replaces the Settings box; that item is gone.

- [ ] **Docs.** `GLOSSARY.md`: Library details, Healthy, Library settings. Update `PAGES.md` (Libraries
  page and the settings view), `TOKENS.md` and `MOTION.md` (gear, hover ring token) and `docs/decisions.md` (why the
  defaults live in Library settings). Gate: each doc matches the code that shipped in the steps above.

## 4. Acquisition follow-ups

- [ ] **Accept Sonarr and Radarr custom format JSON** in the format import dialog (`FormatTransfer.tsx`), as
  pasted from guides: `specifications` with `fields`. Wait for moss importer I6 (mapping table in `docs/importer.md` at the repo root 5.4). Gate: converter
  tests with real exports, a report of dropped conditions in the dialog, lint and typecheck.
- [ ] **Release profiles screen.** After moss importer I3: a Release profiles tab on Acquisition, as cards and a dialog
  (required and ignored terms, indexers, tags and excluded tags, an "Applies to" choice of movies, shows or both), with a test field. Gate: model and page tests, lint and
  typecheck, a browser check at desktop and 390px, `PAGES.md` and `TOKENS.md` updated.

- [ ] **Acquisition settings, delay profiles, profile language and rename switch.** Screens for moss importer I1
  (retention, minimum age, maximum size, propers, paused; rename episodes and rename movies on Naming), I2 (the
  language field on a quality profile) and I4 (delay profiles as an ordered, draggable list with tags). After each
  moss phase is committed and the types regenerated. Gate: model and page tests, lint and typecheck, a browser check at
  desktop and 390px.
- [ ] **U4b (kow). Download clients: delete warning for provider-free markers.** After moss U4b and regenerated types. In
  `ClientDependentsDialog.tsx` and `ClientModal.tsx`, warn about Usenet files only when no Usenet provider is left;
  deleting one of several, or changing the provider, gives no such warning. The torrent warning stays. Gate: tests
  for one of several, the last client and a provider change; lint and typecheck; a browser check at desktop and 390px.
- [ ] **Import wizard (Admin → Settings → Import).** After moss importer I8. Steps: add sources (URL and key, or a
  backup zip; several instances), type masked secrets, review the plan (matched indexers and clients to confirm,
  clashes to decide, dropped items with reasons), apply, then the report with the Switch over step (I10). Titles
  step after I9. Design: `docs/importer.md` at the repo root section 12. Gate: a test per step and its request body, error
  states, lint and typecheck, a browser check at desktop and 390px.

## Watch Together (synchronized group watching)

Plan: `../docs/watch-together.md` (local only). L1 to L13 and the phone, presence and room UI work are merged; their gates are met (L8 Safari: 2026-11-23, medians 35, 7 and 15 ms).

- [ ] **L14 (kow). Acknowledged Watch Together commands.** After moss L14 and regenerated types. The driver gives each
  command a `cid` and keeps it until moss answers. With no answer in time, or after a reconnect, it sends the command
  again, unless the room has moved past it (rev). The player stays as the user set it until the answer; a refusal or
  a command that cannot be delivered shows "Couldn't reach the room". Gate: unit tests (resend after a reconnect,
  no resend when the room moved on, a refusal returns the player to the room state); e2e: the guest's socket drops
  right after a pause, and the pause still reaches the room after the reconnect.
- [ ] **Safari refuses 4K HDR10 HEVC remux** (found 2026-11-21 in Watch Together runs in Safari; not Watch Together code). kow's
  capability probe (`apps/app/src/title/capabilities.ts`) asks for `hvc1.1.6.L93.B0` (Main, SDR, 1080p), so moss serves
  the 4K PQ Main 10 remux (`CODECS="hvc1.2.4.H150.90,ec-3"`, `VIDEO-RANGE=PQ`), and Safari 27 fails at the master
  playlist (`video.error` 3). The media playlist alone loads. Evidence: `/tmp/l8b`. Decided 2026-12-09 (night question 11):
  playback may change, limited to Safari with HDR10 files; nothing changes for Chrome or SDR. Safari is checked by hand by the owner
  (never drive Safari). Gate: find which part Safari refuses (10-bit, PQ, level 150, or the master); kow probes what it
  sends with `mediaCapabilities` (profile, `transferFunction: 'pq'`, size), or moss picks a variant Safari plays;
  "The Biggest Little Farm: The Return" plays in Safari 27 and still plays as remux in Chrome.
  Status (2026-12-09): **not reproduced on the current build.** A throwaway moss (optimization-high) serves a remux master
  `CODECS="hvc1.2.4.H150.90,ec-3",VIDEO-RANGE=PQ` that matches the stream (hvcC: Main 10, High tier, level 150; `hvc1` entry); system
  WebKit (WKWebView, not the Safari app), AVPlayer and Playwright WebKit all play it and seek; `canPlayType` and `decodingInfo` say
  yes. Error 3 was a decode error, probably from MKV segment bugs vod fixed after 11-21. No code changed. Waits: the owner plays the
  title in Safari 27 by hand on a current build (playback answer `"mode": "remux"`); if it plays, delete this item. Harness:
  `/private/tmp/claude-501/s/581655002082/scratchpad/hdr/`.
  Status (2026-12-14): **reproduced and fixed in branch `kownip/verify-on-demand-playback` (not committed).** Safari 27 on an SDR display
  (`dynamic-range: high` false) fails "Avengers: Endgame" (HDR10 MKV remux) with error 3. Two causes: (1) Safari's native HLS treats
  a variant with no `VIDEO-RANGE` as SDR and cannot decode PQ, and drops a `VIDEO-RANGE=PQ` variant on an SDR display, so an
  HDR-only master has nothing to play; (2) moss wrote no `VIDEO-RANGE` for an MKV without a Matroska Colour element (it did not read
  the HEVC parameter sets for MKV). Fix: vod `codec::track_transfer` reads the parameter sets when the MKV has no Colour transfer (probe
  `hdr`, transcode HDR check and master `VIDEO-RANGE`); kow `player/engine.ts`, in Safari on an SDR display only, reads the master and
  plays an HDR-only stream with hls.js (ManagedMediaSource); other streams keep native HLS. verify-kownip `watch-on-demand-4k`: WebKit
  now passes at 3840x2160 and seeks; Chrome unchanged (video remux). Waits: the owner plays it in Safari 27 by hand; if it plays,
  delete this item.

## Optimization report items (agreed 2026-12-08)

Spec: the section with the same id in `optimizations.md`, or in `optimizations-ext.md` for the `-X` ids (local files). Read
the decision line under its heading first. Take them in this order. "Common gate": app and shared tests, lint and typecheck; a
UI change also needs a browser check at 390px and desktop. Each item also gets its entry in `kownip-server/docs/`.

- [ ] **K-T1. A Home test that failed once** (found 2026-12-08). "keyboard navigation tracks the hero title in its source row" in
  `HomePage.test.tsx` failed in one full run. Not reproduced: 31 runs alone, 12 of the file and one full run under heavy load passed.
  Guess, not confirmed: the test waits for the marker only, then uses elements it read before the hero changed. If it fails again, keep
  the failure text first. Gate: the cause is known; no retry and no longer timeout.
  Status (2026-12-09): still not reproduced (30 runs alone, 20 of the file under load 100 to 200); no test change. Evidence in
  kownip-server/docs/kow-home-keyboard-and-hero.md. Stays open until it fails again with its text. Lead from K-T2: a timed-out earlier test in
  the same file makes later ones fail the same way; look for a slow test before it in `HomePage.test.tsx`. The checks done with it on perf/home-cache:
  K05, K08, K35 pass (Chromium and WebKit, 390 and 1440); K33 found two phone defects, fixed in `aa3b222`; the Home test mock answers
  unknown paths with 404 (`8417fbf`). Found, not fixed: sidebar count badges touch their label; Jobs shows "Nothing is running" above a
  failed-request error; a failing queue or jobs request shows "Loading…" for about 7 s before its error.
- [ ] **K-T2. PlayerHost tests failed 45 times in one full run** (found 2026-12-09, merging perf/spec-pin). All 45 failures were in
  `player/PlayerHost.test.tsx` in one full app run with 4 workers under load; the file passed 50 of 50 alone, and the next full run
  passed. The failure text was not kept. Not accepted as "load": 45 failures in one file means shared state or a setup that breaks.
  Next full run keeps the output in the scratchpad. Gate: the cause is known and fixed; no retry and no longer timeout.
  Status (2026-12-09): cause found and fixed in the test (`8814bdf`): `advance` ran one `act()` per fake ms, so one test did about
  10,000 acts; under load it passed vitest's 5 s timeout, vitest does not stop a timed-out body, and its acts overlapped the next
  tests' (5 passed, 1 timed out, 45 failed). Now one act per timer: slowest test 330 to 55 ms. Reproduced before and gone after with
  `--testTimeout=300` and `150`. Left: any test in any file that times out still breaks the tests after it (vitest behaviour);
  `PlayerHostWatchTogether.test.tsx` uses the same helper for 0 to 20 ms only. Merged into perf/optimization-high as `cb1eddc`; fixture typed against the spec in `a250c7d`.
  Found: `admin/testEmptyAnswer.ts` lacks the now-required `jobs.queued` and `paused`, so `npm test` exited 1 with an unhandled error
  from `Login.test.tsx` even with every test passing.
- [ ] **K-N2. Show `last_error_code` on indexer and client status** once moss M-N7 lands (follow-up of the quality-names work): map the code to kow's own text.
- [ ] **K-P3-5. Remove needless comments** (Sonnet). Last. Gate: common gate; a reviewer samples 20 removed comments.
