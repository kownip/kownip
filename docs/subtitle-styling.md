# Subtitle styling: plan

Status: draft, 2026-11-02. Agreed with the user in the KOW preferences work. The moss side is
`kow/MOSS-REQUESTS.md` request 19 and the pointer in `docs/BACKLOG.md` ("Per-user preferences").
This document is the whole plan, because KOW can build most of it before moss changes anything.

## Goal

Subtitles that look very good, and look the same on every client (web now, Apple TV later).
The look is **data**: one platform-neutral style stored per user in moss, drawn by each client's
own renderer. Presets are named styles; a user can start from one and change anything.

## Decisions already made

- Stored in moss, per user, as one versioned JSON document. moss stores it and does not read
  inside it (request 19, item 1). Until that exists KOW keeps it in `localStorage` behind a small
  get/put interface, so only the backend changes later.
- Optional per-device override on top of the account default; the default is "same everywhere".
- Clients draw the subtitles themselves where they can (preferred). Server-side burn-in is a user
  choice (`never`, `when_needed`, `always`), described in the setting as: identical look
  everywhere, at the cost of a transcode on the server. A client that can render the style
  exactly always does.
- A curated font set ships with every client (OFL licensed, bundled, same files everywhere).
- Image subtitles (PGS, VobSub) cannot be restyled; only scale and position apply.
- "Override Embedded Styling" decides whether ASS and SSA tracks use the user's style or their
  own. Other text formats carry almost no styling and always use the user's.

## What exists today (checked 2026-11-02)

- moss's playback response has a `subtitle` object: `format: ass` is the original `.ass`
  document for the client's libass; `format: pgs` is the raw `.sup`. Anything else is null.
- vod serves every other text track (SRT, WebVTT, and ASS/SSA too) as WebVTT and drops the
  styles. It keeps only italic, bold, underline and top or bottom alignment (`\an8`, `\an2`).
- Burn-in exists for image tracks only (`burn_subtitle`; `burn_in: ["pgs","vobsub"]`).
  **Burning in a text track in a style from the spec is new work.**
- The playback request already takes `preferences` (`subtitle_languages`, `subtitle_mode`).

## Build order

Parts 1 to 5 need no moss change and unblock the preview.

1. **Style spec** (`kow/packages/shared/src/subtitles/`). A versioned `SubtitleStyle` type:
   preset id, overrides, size (percent of video height), font id, text color, background
   (color, opacity, padding), edge (`none`, `outline`, `outline-shadow`, `shadow`, `raised`), position (percent of
   the safe area), override embedded styling. Defaults, preset-plus-overrides merge, and a
   normaliser that tolerates stored values from older versions.
2. **Curated fonts.** 4 to 6 OFL fonts that read well at subtitle sizes, bundled as woff2 in
   shared's assets with `@font-face`. The Apple TV app and libass need the same files later.
   Proposed coverage: clean sans, serif, rounded, mono, dyslexia-friendly. List is provisional
   until the user approves it.
3. **Renderer.** A pure function from spec to CSS (size as a share of the container height with
   `cqh`, colour, background box, edge, position) and a `SubtitleCue` component that draws one cue
   with line breaks and `<i> <b> <u>`. The player reuses it. Native ASS (a libass port such as
   JASSUB) is out of scope here.
4. **Store.** `useSubtitleStyle()` over a get/put interface, `localStorage` today, with the
   account-default and per-device split modelled from the start.
5. **Controls** in shared `Fields`: size slider, colour picker (swatches plus custom), opacity
   slider, font picker whose options render in their own face. They follow the tokens and motion
   rules (`kow/TOKENS.md`, `kow/MOTION.md`).
6. **Preview** (next job). A 16:9 frame pinned in the Subtitles tab, live as settings change.
   Sample scenes that test legibility (bright, dark, busy) with a toggle, and sample cues (one
   line, two lines, italics, top-aligned, a long wrapping line).
7. **Wire the Subtitles tab.** Replace the planned Style rows (`kow/apps/app/src/preferences/plan.tsx`)
   with live controls bound to the store. Choosing, Override Embedded Styling and Rendering stay
   "Coming soon" until moss and the player exist.
8. **Presets.** A shared data file, designed after the preview exists so they are tuned against
   real renders.
9. **moss.** Typed client function and the moss mock server for request 19, so the store can
   switch over when the real endpoint ships. Then the real work in request 19: the preferences
   endpoint, `override_embedded`, the device override, `subtitle_burn_in`, the capability report,
   and burn-in of text tracks styled through libass (ASS style fields; list what libass cannot match).
10. **Docs and tests.** `kow/TOKENS.md` and `kow/PAGES.md` for the new controls and the preview
    pattern; unit tests for the merge, the normaliser and the renderer.

## Open questions

1. The font list (needs approval).
2. Sample images for the preview: bundled free-licensed stills now, or a frame from the user's
   own library once the player exists. Leaning: bundled stills.
3. One generic `/me/preferences/{key}` store in moss or one endpoint per feature (request 19).
4. How `device_id` is issued; whether burn-in counts toward `MOSS_TRANSCODE_MAX_STREAMS`.
5. Whether "Use my style" on an ASS track restyles the original document or draws the WebVTT
   version. The WebVTT version has already lost the file's styling, so this is mostly a renderer
   question.

## Progress

| Part | State |
|---|---|
| Subtitles tab with planned rows, embedded-styling and burn-in descriptions | Done (KOW) |
| Request 19 and backlog pointer | Done |
| 1 to 4 (KOW: spec, fonts, renderer, store) | Built 2026-11-03 by subagent; not seen in a browser |
| 5 (KOW controls) | Built 2026-11-03 by subagent |
| 9, first half (moss: per-user store `/me/preferences/{key}`, mock server) | Done 2026-11-03, spec 0.26.0 (KOW's typed client and pin refresh not yet) |
| 9, rest (override embedded, burn-in, capability report, device override) | Parked in `BACKLOG.md` |
| 6, 7 (preview and wiring of the style rows) | Built 2026-11-03 (Design box in Playback → Subtitles) |
| 8 (presets) | Started: `Default` and `Fansub` (copied from a Crunchyroll ASS Default style); more to design |
| 10 | Partly: unit tests for presets and the edge; `TOKENS.md` / `PAGES.md` not yet |
