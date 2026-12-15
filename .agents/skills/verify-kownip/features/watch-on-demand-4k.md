# A new server gets a 4K film on demand and plays it

An admin of a new server requests a film in the Ultra-HD profile. moss searches the indexers, grabs the best
release, and imports it on demand: the library lists the film, but nothing is written to its folder (the file is a
`stream_sources` row and a post list in `<data>/usenet/layouts/`). A viewer then plays the film, and the picture
moves from the start and after a seek to the middle.

## Sub-features

- `add-request` the search card of a film that is not in a library: Request… → Request movie, Quality profile
  `Ultra-HD`, Library `Movies 4K`, Request. `POST /api/v1/requests` answers with the request.
- `add-import` the request's grab reaches `imported` (`GET /api/v1/admin/grabs?request=<id>`), and the library
  folder has no file.
- `watch-start` the viewer opens the film from search and presses Play. `POST /api/v1/items/<id>/playback` answers
  200, and the video plays past 2 s with no "Can't play this".
- `watch-seek` a click in the middle of the Seek slider moves the video to about half its length, and it plays on.

## How to get to it (user POV)

- Admin: search for the film, open its card under "Not in your library", Request…, choose the profile, Request.
- Viewer: search for the film, open it, Play. Seek with the Seek slider.

## Driving it with verify-kownip

Preconditions:

- A run from `launch --usenet` that `doctor` reports as ready. The seed has a Usenet client and indexers that find
  the film (`launch` sets `on_demand` on every copied client). The `Quality profile` field needs `request_advanced`,
  which the admin has.
- The default film is `Avengers: Endgame` (query `Avengers Endgame`). `VERIFY_MOVIE` and `VERIFY_MOVIE_QUERY` choose
  another one; it must have a 2160p release on the indexers.

Journey: `journeys/watch-on-demand-4k.mjs`. Run it per browser engine:

```sh
node --no-warnings $V launch --usenet && node --no-warnings $V doctor
node --no-warnings $V drive watch-on-demand-4k                         # Google Chrome
VERIFY_BROWSER=webkit node --no-warnings $V drive watch-on-demand-4k   # Safari's engine (an SDR display)
```

A second drive in the same run finds the film requested and imported: `add-request` then fails at the card (the
film is in the library). For another engine after the first drive, play the same title with a journey that starts
at `watch-start`, or `stop` and `launch --usenet` again.

Proof: `add-request.json` (the request), `add-import.grab.json` (state `imported`, the release),
`add-import.library-folder.json` (empty), `watch-start.playback.json` (mode and what is remuxed or converted),
`watch-start.video.json` (`videoWidth` x `videoHeight`, `currentTime`), `watch-seek.video.json`, and the
screenshots of each step. On a player error the journey saves `<step>-error.png` with the technical details open.

## Gotchas

- The import takes about a minute with `verify: header` (launch sets it). A grab that fails is reported with its
  state and message; the indexers' daily grab limits apply.
- Copy runs (`launch`) cannot play on-demand files: the copy has no download client and no `usenet/layouts/`.
- 2026-12-14 (run 2026-12-14T19-12-12): passes in Google Chrome at 3840x2160 (HEVC passed through, TrueHD
  converted to AAC), for the grabbed REMUX-Miles release and for the developer's own Avengers post list
  (from the seed's `usenet-layouts/`). `launch --usenet` copies no post lists (only clients, indexers, custom formats,
  profiles and sizes), so a run cannot repeat that part as it is. In Playwright's Chromium moss converts the video and it plays.
- 2026-12-14, Safari 27 on a Mac with an SDR display (`dynamic-range: high` is false): an HDR10 (PQ) film fails
  with "Can't play this", Media error 3. Headless WebKit (`VERIFY_BROWSER=webkit`) fails the same way. Cause,
  found in real Safari with ffmpeg's own HLS of the same film as a control:
  - kow uses Safari's native HLS. Through a master playlist, Safari treats a variant with no `VIDEO-RANGE` as SDR
    and fails to decode the PQ video; it drops a variant with `VIDEO-RANGE=PQ` on an SDR display and stalls (it
    never loads the media playlist). The media playlist alone plays. So an HDR-only stream has no playable variant.
  - hls.js (ManagedMediaSource) in the same Safari plays the same master at 3840x2160 and seeks to 1:30:45.
  - moss wrote no `VIDEO-RANGE` for this Avengers file (its probe stored `hdr: ""`, though the track is HDR10):
    the MKV has no Matroska Colour element, and moss did not read the HEVC parameter sets for MKV.
- Fixed the same day (runs 2026-12-14T20-28-10 and 20-30-26): moss reads the transfer from the parameter sets when
  the MKV has no Colour transfer, so the master has `VIDEO-RANGE=PQ`. In Safari on a display without HDR, kow reads
  the master first and plays an HDR-only stream with hls.js; other streams keep native HLS. WebKit now passes at
  3840x2160 and seeks; Chrome is unchanged (passes, video passed through). Headless WebKit reports no HDR display,
  so it matches Safari on an SDR display only. Safari itself is checked by hand.
