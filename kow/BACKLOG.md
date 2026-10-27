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

## Search in moss

Ask moss to provide search, so the header search in KOW can do more than filter
the libraries table. First thought: moss indexes things worth finding, such as
settings, library items and other useful things, and KOW shows the results.
What it indexes, how it ranks and what a result opens are not decided and need a
discussion first.

Until then the header search in `design/library-glass/` only filters libraries by
name and path. Blocked on: an API contract for search (`API.md` has none).

## Requests to moss for the dashboard

Items the dashboard needs that the pinned spec cannot provide. Each one is a
request to the moss repo; KOW does not invent the data. Full wording and the
reasons are in `API.md`, section "Requests to moss".

- Item counts per library (movies or series, episodes, files, files not yet
  probed, items with no metadata match).
- Version and uptime: the moss version, the spec version it serves, uptime.
- Resource figures: process memory, data directory disk free and total, whether
  library roots are visible (and say if CPU is not available).
- Metadata provider state: configured, last success, last error.
- Active streams: a count and list of open playback sessions, or a statement that
  moss cannot know.
- Spec fixes: declare `ActivityEvent.time` as `date-time`; say whether `ops` is
  a surface and whether `/healthz` stays unauthenticated; add `license` and a
  non-localhost `servers` entry; persist jobs across restarts or expose moss's
  start time so the screen can say history was cleared.

Blocked on: the moss owner. Until each lands, the dashboard leaves that item out.
