# Decisions that outlive the plans

Kept from the old `PLAN.md` (full copy: `../../.dev/archive/kow-PLAN.md`). Code wins over this file.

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
