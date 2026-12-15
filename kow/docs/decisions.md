# Decisions that outlive the plans

Kept from the old `PLAN.md` (full copy: `../../../.dev/archive/kow-PLAN.md`). Code wins over this file.

- Shared is consumed as source, no build step: `exports` points at `src/index.ts` and each app's Vite compiles it.
  Admin is consumed the same way and loaded by the app with a dynamic `import()`, so a viewer never downloads it.
- eslint: the app may not statically import `@kow/admin`; admin may not import the app; shared imports neither.
- Move a component into shared on its second use (confirmed 2026-10-29). Shared cannot depend on an admin file; `Glass`
  stays in shared as a material primitive.
- moss request 17: one mount at `/app/` and a redirect from `/admin` to `/app/#/admin/`.
- Subtitles: JASSUB (ASS) and libpgs (PGS) both render in the browser; burn-in stays the fallback
  (`spikes/subtitles/VERDICT.md`).
- Preferences live in moss's `user_preferences` (one row per user and key, JSON document, `PRIMARY KEY (user_id, key)`).
  `my_language` is resolved to a code by KOW when it saves; moss never sees it.
- Collections are server-wide or cluster-wide, not per library. The library page briefly had tabs and a Home-style
  hero; both were dropped (2026-11-13).
- Scheduler tuning and the playback-aware governor are tracked in https://github.com/kownip/moss/issues/2.
- Focus rings are gated on our own input modality, not the browser's `:focus-visible` alone (2026-12-03). For script focus
  (`.focus()` when a drawer opens, a menu focuses its first item, a dialog returns to its opener) the browser guesses
  `:focus-visible` from the previously focused element, and Chromium and WebKit guess differently (WebKit does not focus
  buttons on click, so it almost always says yes). A click then showed a ring. `installInputModality` tracks keyboard
  against pointer reliably and styles use `:focus-visible:where([data-input-mode="keyboard"] *)`; text fields keep the plain
  rule. `focusRing.test.ts` guards it.
- Home waits for a title's first metadata lookup (2026-12-15; this replaces the 2026-12-11 choice to show a title
  right after the scan and fill it in live). Home's shelves ask moss for `looked_up=true`: an unmatched title is left
  out until a lookup has ended, matched or not (moss stamps `match_tried_at`, migration 0002; a provider outage or a
  cancel does not count), and a library with `auto_metadata` off never waits. Library pages still list every title at once.
