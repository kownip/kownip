# Client Home prototypes

Two skins, three layouts, one renderer. Served from the repo root:

- `design/home/tokens.html` : strictly kow tokens + materials (TOKENS.md / DESIGN.md).
- The liquid-glass-js skin was built, found slow, and removed (2026-11-02). The tokens skin is the chosen one and now lives in `apps/app/src/home/`.
- `?layout=a|b|c` picks the layout, `?gaps=1` outlines everything moss cannot provide today.

## Layouts

| | Name | Question it answers | Shape |
|---|---|---|---|
| A | Billboard | "What was I watching?" | Full-bleed resume hero, then rows. Closest to Netflix/Hulu. |
| B | Spaces | "What do I feel like?" | Library cards first (Plex-like), continue list beside a grid of recent. |
| C | Lean back | "Just play something." | One focused title, a single poster rail, arrow-key driven. TV-first; rail becomes a bottom bar on phone. |

## Priority hierarchy (size follows importance)

1. Resume / Play: the only large, filled control.
2. Details: secondary pill. Opens the sheet with file info, cluster and availability.
3. Library switching: header tabs (A, B) or rail (C).
4. Search and Request: header icon, expands to a finder. Request is offered inside no-results, so it is never a separate trip.
5. Watch together, add to list, mark watched: behind the `...` menu. One line of presence ("Mika is watching ... Join") is the only always-visible social item.
6. File metadata (codec, audio, subtitles, container, size, direct play or not): sheet only, with one-line badges on C. Cluster name shows on library cards and in the sheet; offline titles are marked, never hidden.

## Gaps in moss (outlined with `?gaps=1`)

Cluster per title/library, availability/offline status, request catalogue and request action, title-level media info (today only per file via getMovie), watch-together presence, user list and mark-watched. Everything else follows `Title`, `ContinueItem` and `Track`. All titles, art and people are invented placeholders; counts are computed from the rows.

## Glass library (rejected)

liquid-glass-js: one frozen page snapshot, redraws only on scroll, one WebGL context per pane, html2canvas fails on `color-mix()`. Slow in the real app; not used.

## Per-client direction

Web: header tabs, hover. Mobile: bottom bar, bottom sheet, icon-only actions. TV: layout C, focus ring, no hover, large type. Same data and priority order everywhere; the chrome changes.

## Navigation, search and smart feeds (second pass)

Terms are fixed in `GLOSSARY.md` at the repo root.

- Nav: Home, Browse (a menu of the user's pinned libraries, with "Show all" for the rest and a pin toggle on each), then the user's pinned smart feeds inline. Search and Watch party are icons on the right. Smart feeds are created and managed in Settings (avatar menu, "Smart feeds and pins"), not from the nav.
- Settings > Smart feeds (later): needs an animation or picture that shows what is being built (the filters narrowing a set of posters, for example). Also still to design: the filter picker and "New smart feed" flow. Kept for when the front page is implemented.
- Terms: a **smart feed** is a pinned page filled by **filters** (a kind plus tags that must all match). **Collections** will be hand-picked rows (later); tags stay off the viewer's screen. Naming settled 2026-11-02; nothing in the repos uses "hub".
- Personal libraries (home videos) sit under "Personal" in the Libraries menu and show only as a quiet "new clips" line on Home.
- Search is one list of titles, libraries and settings with filter chips. Every title row has an inline status line, a status icon (play, offline, queued, searching, downloading, preparing, no source, request) and a quick-actions menu. `?states=1` (or the chip in the panel) shows every title state at once.
- Needs moss: smart feeds (per user), tags, library `personal` flag and "new since last visit", request progress.

## Third pass

- Search icon sits right after the nav pill, not on the right.
- Search results end the Titles section with "Search online for “…”" when there is no exact match. It opens a separate online search page (not built); that page is the only one that makes moss query the metadata servers. The old request button and the "Not here?" card on Just added are gone.
- Collections: admin-curated, ordered rows on Home, shown after Just added (layout A). Which ones a user sees differs per user. Needs moss: plan 14.4.
- Rows no longer have an always-visible "See all". A row shows at most `MAX_ROW` (`max_horizontal_display_count`, 8 here) titles, then ends in a "Browse all from X" card you reach by scrolling. Libraries open the library page; collections need a collection page (not designed).
