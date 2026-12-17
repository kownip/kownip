# Player controls

Every control of the full player does what it names, and so does every keyboard shortcut. In each Playback settings
tab, exactly one row is checked when it opens, and after each pick exactly the picked row is checked. The mini player's
buttons work too. A one-episode series shows Previous and Next episode turned off. A stream that cannot load shows an
error card whose buttons work. The transcoded stream plays to its end with no failed request.

## Sub-features

- `pc-open` the film opens in the full player. These are all there: Back, Back 10 seconds, Pause, Forward 10
  seconds, Seek (slider), Minimise to a small window, Playback speed, Mute, Playback settings, Fullscreen. The Volume
  slider opens when the pointer is on Mute (desktop). A phone has no Volume slider.
- `pc-remux-track` picks the French AAC track, so that the button and key checks play a remux (see `pc-play-end`).
- `pc-pause`, `pc-skip`, `pc-speed`, `pc-mute`, `pc-volume` (desktop), `pc-seek`, `pc-fullscreen`: each changes the
  `<video>` as it names:
  - `paused` toggles.
  - `currentTime` moves 10 s each way.
  - `playbackRate` steps 1.25, 1.5, 2, 0.75, then back to 1 (`pc-speed.json`).
  - `muted` toggles.
  - `volume` follows a click on the slider.
  - A click at 60 % of the seek bar moves `currentTime` past 45 % of the length.
  - `document.fullscreenElement` is set, then cleared.
- `pc-menu` the Playback settings tabs:
  - Video quality: one row, `360p Original`.
  - Audio: English E-AC-3 5.1, English AC-3 2.0 and French AAC 2.0.
  - Subtitles: Off, English, English · forced.

  Each row is picked once, and after each pick only that row is checked. A pick asks moss for a new playback:
  `pc-menu.<tab>.pick-<n>.playback.json` holds the request (`audio_track` is the track number since PR #78) and the
  tracks moss answered. `pc-menu.debug`: the Debug info switch in Other settings turns on, then off.
- `pc-keys` (desktop) are the keys:
  - Space and K: play or pause.
  - J, L, ← and →: 10 s back or forward.
  - ↑ and ↓: volume.
  - M: mute.
  - F: fullscreen.
  - ?: the Keyboard shortcuts dialog. It is checked against its own list.
  - A, S and V: Playback settings, opened on the Audio, Subtitles or Video quality tab. Escape closes it.
  - C: the "AirPlay / Cast is unavailable" toast.
  - Esc: "Close the player?". Cancel keeps the player.
  - I: the mini player. "Open player" brings back the full player.
- `pc-mini` is the mini player. It sits on top of the page under it (`pc-mini.on-top.json`). Its buttons:
  - The size button cycles Small, Medium and Large, and the width changes each time.
  - Pause and Play work.
  - Back 10 seconds works.
  - Open player opens the full player.
  - Close closes it.
- `pc-back` Back leaves the player for the title page.
- `pc-episode` Test Show S1·E1 (the only episode): Previous episode and Next episode are there, are turned off, and
  have the titles "First episode" and "Last episode".
- `pc-error` media requests are aborted (`page.route`), so the error card shows. Its buttons:
  - Technical details expands.
  - Report problem opens the report dialog.
  - Retry shows the card again.
  - Close leaves the player.
- `pc-play-end` the default English E-AC-3 track is transcoded. From the middle it plays to the end. While it plays,
  every media request gets an answer under 400 (`pc-play-end.bad-media.json`), and no error card shows.

## How to get to it (user POV)

Open a film's title page and press Play. Move the mouse (on a phone, tap) to bring up the controls. The gear button
opens Playback settings, and `?` lists the keys.

## Driving it with verify-kownip

Preconditions: a run from `launch --fresh`, with moss and kow at or after PR #78. Track Test: 16 s, 640x360. It has
three audio tracks and two English SRT tracks (`makeTracksMovie`).

Run `drive player-controls` and `drive player-controls --phone`. The film opens from its title page, so that Back and
the mini player have a page to go back to. A `/watch/` address opened directly has none, and minimising then goes to
`about:blank`. When a check fails, the journey notes it and goes on. When an error card is up, it opens the film
again. At the end, it fails on `pc-failures.json`.

Last result: 2026-12-17, runs `2026-12-17T21-23-52` (this branch) and `2026-12-17T21-28-58` (the same kow with
moss at `261c5252`, for comparison), branch kownip-server/transcode-segment-plan.
- Desktop: everything passes except `pc-menu.Audio.pick-2`.
- `--phone`: everything passes except `pc-menu.Audio.pick-2` and `pc-mini`.

Both are app bugs (Gotchas). `pc-play-end` passes on both since the transcode grid fix. With moss at `261c5252` it
failed: `seg-5-a1-qaac6r384.m4s` answered 502 four times.

## Gotchas

- App bug (2026-12-17, open): picking a second audio track in the same language does nothing.
  - kow keys the audio choice by language. `PlayerController.setAudio` calls `choose({ audio })`, and
    `sameChoice` stops it, so no playback request is sent. The request carries only `audio_languages`, never the
    track number.
  - After picking "English AC-3 2.0", "English E-AC-3 5.1" stays checked.
  - It also fails with moss at `261c5252`. Earlier runs hid it: the end-of-stream error card made the journey open
    the film again, and the pick then ran on a fresh player.
- Fixed (2026-12-17): the end of a transcoded stream failed. Its segment grid was measured on vod's served timeline
  (84 ms later than the source here, for the B-frame delay), so the `-qa` rendition listed a fifth segment that
  ffmpeg never wrote. `pc-play-end` still checks the media answers.
- App bug (2026-12-17, open): on a phone the mini player is under the title page sheet it went back to, and its
  buttons cannot be tapped.
  - `document.elementFromPoint` at the mini player's centre is `div.menu-wrap`, the title sheet's More menu.
  - The mini player's position is in `PlayerHost.css:12` and `PhoneChrome.css:15`.
- The keys are not driven on a phone (it has no keyboard).
- On a phone the controls come up with a tap in the centre, and only when they are down. A second tap would pause.
- The `<video>` is read directly for the effects (`paused`, `currentTime`, `playbackRate`, `muted`, `volume`). The
  mini player is `.pl[data-mode="mini"]`, which has no accessible name of its own.
- The saved audio pick stays in the run's data. A later drive opens with French selected. The checks do not depend
  on which row is checked first.
