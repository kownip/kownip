# Player subtitle size against the picture

With **Override embedded styling** on (the default), kow draws ASS and WebVTT cues in the viewer's saved subtitle design.
The video is `object-fit: contain`, so a window of another shape than the picture adds bars around it. The cue layer
(`.pl-subs`) sits on the picture's own box, so the cue's size and position stay the same share of the picture when the
window changes shape. A resize does not change the cue's size against the picture, and the cue does not go into the
bars. libass (override off) draws on the same box.

## Sub-features

- `sub-size-play` the series opens from search (details dialog, Open) and plays from its title page.
- `sub-size-track` Playback settings → Subtitles lists the file's ASS tracks; the English one is picked.
- `sub-size-cue` a cue shows in the viewer's style (`.kow-subtitle`).
- `sub-size-window` at 1280x720, 700x1100, 1500x500 and 1280x720 again, the cue layer's box is the picture's box (±1 px),
  and the cue's font size over the picture's height stays the same (spread ≤ 2 %).
- Not in the journey yet: libass (override off), WebVTT tracks, the mini player, phone width, and fullscreen.

## How to get to it (user POV)

- Open a title with ASS subtitles, Play, then the `Playback settings` button → tab `Subtitles` → a track.
- Resize the browser window, or turn a phone or tablet.

## Driving it with verify-kownip

Preconditions:

- `doctor` is all `ok`.
- The copied data has `JUJUTSU KAISEN (2020)` in `Anime`, with S01E01 as a local file. Its tracks include
  `English` with the tag `ASS`. The witch series (`Hello, I Am a Witch…`) has ASS too, but it streams from Usenet and a run has no
  download clients, so it does not play.
- The viewer's subtitle design keeps **Override embedded styling** on (the default for a new viewer).

Run: `drive player-subtitle-size` (desktop; the journey sets its own window sizes).

## Gotchas

- **App bug (fixed 2026-12-14, `8918096f`).** `.pl-subs` filled the whole player, so the cue's `cqh` size followed the
  window's height, not the picture's. In the 700x1100 window the cue was 2.8 times its size against the picture. The
  journey fails on the code before that commit.
- Do not press Escape to close the Playback settings menu after a pick: picking already closes it, and Escape in the
  player then opens the `Close the player?` dialog.
- The cue layer and the cue have no accessible handle (`aria-hidden`): the journey reads `.pl-subs`, `.kow-subtitle`
  and `.pl-video`.
- The cue must stay on screen across the resizes: the journey pauses the video on the first cue.
- The menu shows the format as a tag (`.pm-opt-badge`), not in brackets, since 2026-12-14 (`bffb193b`, #32): the journey picks the row by
  `.pm-opt-label` `English` and `.pm-opt-badge` `ASS`.
