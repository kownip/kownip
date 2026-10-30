# Subtitle spike verdict

Tried 2026-10-30 in the in-app browser (Chromium), against 2-3 minute clips cut from real files.
Run it: `cd spikes/subtitles && npm install && npm run dev` (port 5190). Clips are symlinked
into `public/media/` and are not in the repo.

| Format | Renderer | Result |
| --- | --- | --- |
| ASS | `jassub` 2.5.23 (libass WASM) | Works. Ready in about 50-400 ms, in sync after seeks. Signs and typesetting render (`anime_ep`). |
| PGS | `libpgs` 0.9.0 (`PgsRenderer`) | Works from a Blob URL: image subtitles render at 1920x1080 and stay in sync at 25s, 60s, 100s and 150s after seeking. |

## Caveats

- **PGS `subUrl` streaming failed** against the Vite dev server with "Invalid magic number!"
  although the `.sup` is valid (826 segments, parsed by hand). Fetching the file first and
  passing `URL.createObjectURL(blob)` works. The client should fetch the whole `.sup` itself
  (about 3 MB per 3 minutes, so a full film is larger; measure) until the streaming fault is understood.
- **ASS fonts are the real risk.** `video.mkv` has no font attachments and uses Noto Serif,
  Aver and Masqualero Pro Stencil, which fall back to the default font. Files with attached
  fonts (`anime_ep`) work when the TTFs are passed through `fonts`. moss should serve the
  attachments (the vod-debug-player does this as `attachment-<n>`); a fallback font set
  (`availableFonts`) covers the rest.
- vod-debug-player renders ASS client-side with JASSUB but handles PGS only by burn-in
  (`burn` param), so PGS was not proven there; it is proven here.
- Not measured: CPU use during heavy typesetting, SharedArrayBuffer / cross-origin isolation,
  Safari and Firefox, subtitle tracks muxed into HLS.

## Verdict

Ship client-side rendering for both: JASSUB for ASS, libpgs for PGS. Keep burn-in as the
fallback for browsers or files where either fails (and for any other bitmap format).
Needs from moss: the extracted subtitle track (`.ass` / `.sup`) and font attachments as
fetchable side files.
