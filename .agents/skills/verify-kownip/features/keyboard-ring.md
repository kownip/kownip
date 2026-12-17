# Keyboard focus ring

The focus ring (and the other keyboard-only styling, such as tooltips on focus) shows only in keyboard mode. Keyboard
mode starts when the user presses an arrow key or Tab, and ends on a pointer press or sustained mouse movement. Esc,
Enter, Space and typed keys do not start it. So a pointer user who closes a popup with Esc, and gets focus back on the
trigger by script, sees no ring. `installInputModality()` (`kow/packages/shared/src/hooks/inputModality.ts`) sets
`data-input-mode="keyboard"` on `<html>`. Text fields keep the browser's own ring, because they show a caret.

## Sub-features

- `kr-account-menu` open `Account menu` with the mouse, press Esc: focus returns to the button, no ring.
- `kr-shortcuts` the same for `Keyboard shortcuts` (dialog).
- `kr-title-dialog` the same for the title heading button on a title page (details dialog).
- `kr-more-actions` the same for `More actions` on a title page (menu).
- `kr-controls` ArrowDown sets `data-input-mode="keyboard"`; a pointer press clears it.
- `kr-sweep` every popup-style control on 8 viewer routes and 20 admin routes, then on each page a click reaches (titles, the player, libraries, users, jobs, preferences and admin sub-pages, a Watch Together room), is opened with the mouse and closed with Esc: no ring, no keyboard mode (`keyboard-ring-sweep`). Run with `KOWNIP_ACQUISITION_ENABLED=true` on `launch --fresh` so the acquisition pages exist.
- Result (2026-12-17): 230 popups on 57 pages, 0 violations; the Watch Together room page: 4 popups, 0 violations. `SWEEP_ONLY=/watch-together` limits the seed routes for a quick run.
- Not driven: controls named sign out, delete, remove, reset, stop and the like.

## How to get to it (user POV)

Click a trigger with the mouse, then press Esc. Press an arrow key to start keyboard mode.

## Driving it with verify-kownip

Preconditions: a `launch --fresh` run (Home has a hero with `Details`, and a title page with `More actions`).

`drive keyboard-ring` (four named popups) and `drive keyboard-ring-sweep` (about 20 minutes). After Esc the journey reads the focused element, then blurs it and compares its computed
outline and box-shadow (and its `::before`, `::after`). Only what focus adds counts as a ring.

## Gotchas

- A glass edge is a box-shadow too. Do not test the shadow alone: compare with and without focus.
- Hero `Details` on Home opens the title page, not a dialog.
- Control (2026-12-16): with the old handler (any key starts keyboard mode) the journey fails at `kr-account-menu`.
- Control (2026-12-17): the sweep on the old handler reports 115 of 115 popups with a ring; with the fix, 0 of 115.
