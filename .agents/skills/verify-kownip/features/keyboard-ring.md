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
- Not in the journey yet: admin modals and confirm dialogs, the player's menus, the Lounge room dialogs, the search
  pane. They share the same flag, so the unit test in `inputModality.test.ts` covers the rule for them.

## How to get to it (user POV)

Click a trigger with the mouse, then press Esc. Press an arrow key to start keyboard mode.

## Driving it with verify-kownip

Preconditions: a `launch --fresh` run (Home has a hero with `Details`, and a title page with `More actions`).

`drive keyboard-ring`. After Esc the journey reads the focused element, then blurs it and compares its computed
outline and box-shadow (and its `::before`, `::after`). Only what focus adds counts as a ring.

## Gotchas

- A glass edge is a box-shadow too. Do not test the shadow alone: compare with and without focus.
- Hero `Details` on Home opens the title page, not a dialog.
- Control (2026-12-16): with the old handler (any key starts keyboard mode) the journey fails at `kr-account-menu`.
