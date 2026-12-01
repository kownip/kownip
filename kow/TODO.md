# TODO

The queue of work that needs doing, in the order to take it. When an item is
done, verified (its gate passes), committed and merged, **delete it from this
file**. Nothing here is history; `git log` is. Not-yet-important work lives in
`docs/backlog.md`. An item needs its gate written before it starts.

- [ ] Mobile view work (scope set with the user as it goes). Also: the Home hero page that slides in is not inert (so nothing dims mid-swipe) and its heading is not remounted. First: the login form flickers on reload (the signed-out `getMe` 401 cleared the whole query cache, so server info and setup refetched). Gate: an auth test that a signed-out load keeps the login queries, tests for other changed components, lint and typecheck; check 390px on a real phone and desktop. Branch: feat/mobile-view, worktree: /Users/littlerandom/development/kownip-worktrees/mobile-view/kow
- [ ] Ask moss for sized images: `srcset`/`sizes` with moss `?w=` (320, 640, 960, 1280, 1920) on sign-in strips, Home hero and shelves, title backdrops, posters and episode stills. Waits for moss "Image sizes" in the pinned spec. Gate: tests that each image picks a `w` for its layout width; check the network panel at 390px and desktop.
- [ ] Match the Home and phone navbar logos to the Admin logo. Gate: check the logo color in each navbar stylesheet.

- [ ] **Clear messages for files that can't stream.** Follows moss "Say why a streamed file can't play, and warn
  before a client change orphans files", after it is in the pinned spec. (1) The player shows the moss reason for an
  unavailable source (e.g. "This episode streams from a Usenet provider that's no longer set up. An admin can add it
  back under Download clients, or download it again.") instead of "Failed to probe this file". (2) Deleting a download
  client, or saving an edit that changes its provider (host, port, user), shows how many episodes and films depend on
  it and offers "Keep them (unavailable until the provider is back)" or "Re-download them". Gate: player tests for
  each reason; client modal tests for the count and both choices (delete and key-changing edit); lint and typecheck;
  desktop and 390px in a browser. Branch: feat/other-apps, worktree:
  ../kownip-worktrees/other-apps/kow

## Other apps read the library

Follows moss "Other apps read the library" (X1 to X3), each after it is in the pinned spec.

- [ ] **Access keys page** (Admin → Settings): list (name, user, created, last used), create (pick a user; the secret
  shows once with a copy button), revoke with a confirm. Gate: tests for create, the one-time secret and revoke; lint
  and typecheck; desktop and 390px. Branch: feat/other-apps, worktree: ../kownip-worktrees/other-apps/kow
- [ ] **`.strm` export settings:** switch, folder, key, base URL (prefilled from the public URL), "Only on-demand
  files / All files" with a line on why on-demand is the default, last run (written, removed, errors), Rebuild now,
  and a note that the other app's probes and thumbnails read from the provider. Gate: tests for save, validation
  errors and Rebuild now; lint and typecheck; desktop and 390px. Branch: feat/other-apps, worktree: ../kownip-worktrees/other-apps/kow
- [ ] **WebDAV panel:** switch, the URL to paste into Infuse or Kodi, which key to use, a warning when the URL is not
  HTTPS. Gate: tests for the URL and the warning; lint and typecheck; desktop and 390px. Branch: feat/other-apps, worktree: ../kownip-worktrees/other-apps/kow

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
