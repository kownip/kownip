# KOW backlog

Ideas parked for later. Nothing here is scheduled or agreed. Order is not
priority.

## Adding multiple themes

Let KOW switch between looks, starting with the glass base and the flat-black
theme, and possibly the original (data terminal) look. A theme would be a set of
values behind `data-theme`, covering colour roles, surface treatment (blur, radius,
edge, backdrop) and control shape. The glass theme could fall back to the flat
surface when `backdrop-filter` or transparency is unavailable.

Concepts, prototype folders, tokens and open questions: `design/THEMES.md`.

Blocked on: the stack decision (F3 in `DISCUSSION.md`) and a tokens document that
holds values per theme.

## Backdrop colour per theme

Let a theme choose the colour mixture of the glass backdrop, not only the moss
green and teal of the current base. For example a blue and violet mixture, or a
warm one. The three blurred fields in `design/library-glass/glass.css`
(`.backdrop i`) would take their colours from theme tokens. Each mixture needs
its own worst-case contrast check, since the text sits on the brightest field.

Relates to "Adding multiple themes". Same blockers.

## Library size from moss

moss needs to support a per-library size aggregate (total bytes of the files in a
library), so the Libraries screen can show a Size column. Today the Size column
shows a dash. Blocked on: moss adding the field to
`Library` or to the counts object. See "Requests to moss" in `API.md`.

## Search in moss

Ask moss to provide search, so the header search in KOW can do more than filter
the libraries table. First thought: moss indexes things worth finding, such as
settings, library items and other useful things, and KOW shows the results.
What it indexes, how it ranks and what a result opens are not decided and need a
discussion first.

Unblocked 2026-11-03: moss built search (spec 0.27.0, `MOSS-REQUESTS.md` §16 reply).
KOW now uses it in the client search pane, the online search, discovery, title and
library pages, and under the admin header field. The 0.27.0 spec is pinned and the
search types are generated. Still open: a real player (the title page uses the
browser's own video element, which plays moss's HLS only in Safari and on iOS).
