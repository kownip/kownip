# Player debug info

In the player, Playback settings has a last tab, **Other settings** (gear icon), with the switch **Debug info**. On, a
panel at the top left of the picture shows three groups, measured again each second: Player (engine, player size, dropped
frames, buffer, download speed), Stream (what moss sends, and why it converts it) and Source file. The panel stays while
the controls hide. Its X turns the switch off. The choice is kept on this device (`kow.player.debugInfo`), not in moss.

## Sub-features

- `pd-off` Other settings is the last tab, and Debug info is off on a new device.
- `pd-on` the switch shows the panel and the menu stays open; the source and stream rows match the file.
- `pd-stays` the frame count goes up, the panel is above the bottom controls, and it stays when they hide.
- `pd-reload` a reload keeps the choice.
- `pd-close` the X turns the setting off, and the player's keys still work after it.
- Not in the journey: the mini player (no panel there), native HLS (Safari: the engine is `Browser`, with no download speed).

## How to get to it (user POV)

- Play a title → `Playback settings` (sliders icon) → `Other settings` → `Debug info`.

## Driving it with verify-kownip

Preconditions: a run from `launch --fresh` (its `Test Movie` is 640x360 H.264).

```sh
node --no-warnings $V drive player-debug-info
node --no-warnings $V drive player-debug-info --phone
```

## Gotchas

- The panel's `max-height` is `calc(100% - 210px)` (`PlayerHost.css`), a fixed 210px, while the panel and the foot
  both grow with `--pl-ui` (up to 1.9x in windows from 1440x900). In a large window the panel may reach the foot;
  `pd-stays` runs at 1280x800 and 390x844, where the scale is 1, so it does not see this.

- A value that is not known has no row. `Download speed` shows only after HLS.js has measured a download.
- On a phone the panel is limited to the space above the centre buttons, so its last rows need a scroll.
- The Video row of the Stream section reads `H.264 · Direct play`, `H.264 · Direct stream` (a remux) or
  `H.264 · Transcoding` (`kow/apps/app/src/player/trackNote.ts`). On 2026-12-17 the fresh film played as a remux
  (Direct stream), which the journey did not allow before.
