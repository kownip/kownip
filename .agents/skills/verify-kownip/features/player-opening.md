# Player opening

When a film opens in the player, the loading ring closes, the big Play button rises, and when the picture plays the
same button turns into Pause. The controls do not leave and come back in between. The skip buttons and the seek bar
fade in once the opening ends, stay until the idle hide, and then stay hidden until the mouse moves. Since 2026-12-17
there is no "Resuming at" toast, and the centre buttons come up together.

## Sub-features

- `po-moving` the film opens while the mouse moves over the player. Every animation frame is sampled from before the
  page loads until after the idle hide. Checks:
  - the Play button rises (opacity at least 0.95)
  - there is no bounce-out phase (`data-opening` is only `true`)
  - the button never dims and keeps its size (width ratio above 0.85) until the idle hide
  - the label changes once, Play to Pause
  - the skip buttons and the seek bar do not drop out once they are in
  - nothing comes back after the idle hide
- `po-still` the same with the mouse still.

## How to get to it (user POV)

Open a film's title page and press Play, or open `#/watch/<id>`.

## Driving it with verify-kownip

Preconditions: a run from `launch --fresh` (the film `Test Movie` in `Films`).

Run `drive player-opening` (journeys/player-opening.mjs). It opens `#/watch/<id>?title=Test%20Movie` directly, so
it does not depend on search or the title page. Evidence: `po-<mouse>-samples.json` (every frame: `data-up`,
`data-opening`, `data-boot`, the big button's opacity, width and label, and the skip buttons' and foot's opacity),
`po-<mouse>-playing.png`.

## Gotchas

- The samples read classes (`.pl[data-mode="full"]`, `.pl-mid > .pl-big`, `.pl-foot`): the frame-by-frame opacity has
  no accessible handle.
- The journey does not check that the controls hide while paused (since 2026-12-17); player-settings.md and
  player-controls.md do.
