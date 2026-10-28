# KOW design tokens (draft)

## Current base: glass chrome, quiet content, dark

Source of truth in code form: `tokens/kow.css`. Values come from the approved
prototype `design/library-glass/glass.css`. The sections below this one are the
earlier Linear-based draft, kept for the original theme (see `design/THEMES.md`).
Nothing here is final until the real build passes the inspector.

Roles: `ground #000`, `surface #111`, `raised #2a2a2a`, text `#fff` / muted
`#cdcdcd` / faint `#bcbcbc`, one data hue (moss `#9fd35c`), failure `#e5566f`,
warning `#e5a93b`. The navigation layer is glass: white 9% over the backdrop, a
1px top edge at 36%, a 1px outline at 16%, `blur(36px) saturate(1.5)`. The header
is a darker glass (black 55%), menus are near opaque (97%), nested wells are
black 40%.

Content is a quiet surface instead: a white 5% fill over a black 50% base, a 1px
`--surface-line` border at 12%, and a crisp 1px top edge at 26% that fades toward
the corners. No blur, no vignette, no dim gradient over the fill. Apple's Liquid
Glass guidance reserves the material for the navigation layer that floats above
the content, and content (a table view) stays out of it so the hierarchy does not
compete (WWDC25 session 219). `DESIGN.md` has the quote.

Contrast, WCAG 2.x, computed here against the flat colours:

| Pair | Ratio |
|---|---|
| `text` on `ground` | 21.0 |
| `muted` on `ground` | 13.2 |
| `faint` on `ground` | 11.1 |
| `faint` on `surface` | 9.9 |
| `faint` on `raised` | 7.6 |
| moss on `ground` | 11.9 |
| failure red on `ground` | 5.9 |
| failure red on its pill (`#2c1a20`) | 4.6 |
| moss on its pill, warning on its pill | 9.0, 7.4 |
| `text` on neutral pill | 15.9 |

The content surface sits on the backdrop without blur, so its worst case is the
brightest point of the backdrop, not a blurred average. The three backdrop
fields composited in DOM order over `ground` peak at `#30623b` (relative
luminance 0.0968): that is the value used below.

The surface is the black base at 50% over that backdrop, then the white fill at
5%. WCAG 2.x relative luminance, computed with a small script:

| Pair | Surface over brightest backdrop |
|---|---|
| composite colour | `#1d3522` (L 0.0292) |
| `text` | 13.3 |
| `muted` | 8.3 |
| `faint` | 7.0 |
| moss | 7.5 |

That is better than the prototype's glass measurement for content: white 10.7,
muted 6.7, faint 5.6, moss 6.1 (measured by a subagent over ten viewport sizes;
I checked it only as far as reading the report). Those glass figures still hold
for the chrome, where the blur and the darker fill remain.

The base is load-bearing: dropping it to 40% gives muted 7.2 and faint 6.1,
30% gives 6.2 and 5.2 (faint worse than the prototype), and removing it gives
4.0 and 3.3, both failing AA on the brightest backdrop. Keep the base when
changing the fill.

Open:
- `control` `#444` on `ground` is 2.2:1. Controls and focus states need 3:1 for
  non-text contrast (WCAG 1.4.11); outlines on glass are not measured at all.
- The failure red on bare glass is 3.0:1. It is only used on its own dark pill or
  as a graphic, never as text on glass. Keep that rule.
- The type sizes carry half pixels (`14.5`, `15.5`, `16.5`, ...) because the whole
  prototype was scaled up 10% mechanically. Round to a clean scale in the build.
- Backdrop field sizes and the blur radii live in the prototype CSS, not in the
  tokens file, since they depend on viewport width. Decide where they belong.
- The `data-theme` switch and a second backdrop colour mixture are backlog items.

## Glass for chrome, Surface for content

Two materials, split by layer, following Apple's Liquid Glass guidance: the
material belongs to the navigation layer that floats above the content, and
content (tables, panels, rows) stays off it. Both are defined in
`tokens/kow.css` and shared components under `web/src/components/`.

**Chrome: `Glass`** (`Glass.tsx`), kept for the navigation layer only: the
header, rail, menus, drawers and toasts. Variants `panel`, `tile`, `pending`; a
dark dim layer (`--glass-dim`) under the `--glass` fill,
`backdrop-filter: var(--glass-blur)`, an inset 1px outline (`--glass-line`) plus
a brighter inset top edge (`--glass-edge`). Fallbacks for no `backdrop-filter`
and `prefers-reduced-transparency` live in `Glass.css` once. Never put one glass
element on another.

**Content: `Surface`** (`Surface.tsx`), the quiet surface for everything on the
page:

- `panel` — 16px radius (`--radius-panel`), used by `Panel` for dashboard and
  table panels.
- `tile` — 12px radius (`--radius-tile`), used by `Tile` for stat tiles.
- `pending` — the "Not available yet" look: dashed `--surface-line`, transparent,
  no top edge.

A surface is a white 5% fill (`--surface-fill`) over a black 50% base
(`--surface-base`, kept for contrast on the brightest backdrop), a 1px
`--surface-line` border at 12%, and a crisp 1px `--surface-edge` top edge at 26%
that fades toward the corners. Ghost gridlines use `--surface-faint` (white 6%),
one step quieter than a border. No blur, no vignette, no dim gradient over the
fill: it is lit, not pillowy.

Components on top:

- **`Panel`** (`Panel.tsx`) — a `Surface` panel with an optional `title` (an h2,
  also the region name). The old `header` vignette and fading divider are gone;
  a table panel draws one plain hairline under its header row instead.
- **`Tile`** / **`PendingTile`** (`Tile.tsx`) — a `tile` / `pending` surface with
  a label, value and optional note.
- **`Rows`** (`Rows.tsx`) — a hairline-separated list of `<li>` inside a panel.
  It adds no material of its own (no surface inside a surface); the separators
  use `--surface-line`.

The old vignette recipe (radial header gradient plus a divider fading at both
ends, `--glass-vignette`, `--glass-vignette-soft`, `--glass-divider`) is
superseded and its tokens are removed. The older flat rules below are also
superseded (see "Space, shape, density").

---

Status: leaning, nothing agreed. Values only, no stack, no class names (F3). The
process and the reasons are in `DESIGN.md`. Base: StyleKit's Linear Style, with
changes listed at the end. Contrast ratios were computed (WCAG 2.x relative
luminance), not estimated.

Naming: `DESIGN.md` says a token document would take that name and the plan move
to `DESIGN-PLAN.md`. Not decided, so this file is `TOKENS.md` for now.

## Colour roles

Dark is the first theme. Light uses the same roles. Colour means status or
action, never decoration. Status is always paired with text or an icon.

| Role | Dark | Light | Use |
|---|---|---|---|
| `bg` | `#0a0a0b` | `#fafafa` | Page |
| `surface` | `#111112` (white 3%) | `#ffffff` | Panels, table, inputs |
| `surface-hover` | `#19191a` (white 6%) | `#f1f1f3` | Row and button hover |
| `border` | white 10%, 1px | black 10%, 1px | All dividers and outlines |
| `text` | `#ffffff` | `#09090b` | Primary |
| `text-2` | `#a1a1aa` | `#52525b` | Secondary |
| `text-3` | `#8a8a93` | `#6b6b74` | Muted, labels |
| `accent` | `#5e6ad2` | `#4f5bc4` | Fills: primary button, selection |
| `accent-text` | `#7c87e8` | `#4450b8` | Accent used as text or link |
| `on-accent` | `#ffffff` | `#ffffff` | Text on an accent fill |
| `success` | `#3fb67a` | `#15803d` | Healthy, succeeded |
| `warning` | `#e5a53a` | `#8a5a00` | Stale, degraded, needs a look |
| `danger` | `#f26d6d` | `#c62828` | Failed, unreachable |
| `info` | `#5aa9e6` | `#1d5fa8` | Running, neutral notice |
| `focus` | `#7c87e8` | `#4450b8` | 2px outline, 2px offset |

Contrast against `bg` (dark) and `bg` (light), AA needs 4.5 for text:

| Pair | Dark | Light |
|---|---|---|
| `text` | 19.8 | 19.1 |
| `text-2` | 7.7 | 7.4 |
| `text-3` | 5.8 | 5.1 |
| `accent-text` | 6.1 | 6.5 |
| `on-accent` on `accent` | 4.7 | 5.8 |
| `success` | 7.7 | 4.8 |
| `warning` | 9.2 | 5.7 |
| `danger` | 6.8 | 5.4 |
| `info` | 7.8 | 6.2 |

Rules:
- One accent. Status colours are not used for buttons or branding.
- A status never relies on colour alone: badge text says the state ("Failed",
  "Running"), and an icon shape differs per state.
- Not yet checked: text on `surface-hover` in both themes, and the focus ring
  against both themes. The table above is against `bg`; against `surface` the
  dark ratios drop by about 0.3 to 0.4 (`text-3` is 5.5) and the light ones rise.

## Type

- Sans: Inter, one family. Tracking slightly tight on headings only.
- Mono: one monospace face, for data only (paths, ids, codecs, log lines,
  durations). Never for labels or buttons. Face not chosen; use the system
  monospace stack until it is.
- Numbers in tables use tabular figures.

| Role | Size / line | Weight |
|---|---|---|
| Page title | 20 / 28 | 600 |
| Section title | 16 / 24 | 600 |
| Body | 14 / 20 | 400 |
| Table cell, dense | 13 / 20 | 400 |
| Label, caption | 12 / 16 | 500 |
| Data (mono) | 13 / 20 | 400 |

- No hero size. KOW has no marketing page.
- Labels are sentence case, not uppercase, and are not put above every section.
- Line length of running text: 65 to 75 characters.

## Space, shape, density

Superseded by the surfaces above: content panels are now 16px-radius quiet
surfaces with a hairline and a lit top edge, and chrome is glass, not 8px flat
"no shadows". Kept here for the original theme only.

- Grid: 4px. Scale: 4, 8, 12, 16, 24, 32.
- Radius: 6px for controls and badges, 8px for panels. Nothing rounder, no pills
  (status badges are 6px rectangles).
- Border: 1px `border`. Hierarchy comes from borders and `surface`, not shadow.
  No shadows.
- Panels: padding 16px. No panel inside a panel.
- Density levels (between Grafana and Sonarr): table row 32px by default, 28px
  compact. Controls 32px tall. Page padding 16px on narrow screens, 24px above.
- Content width: tables use the full width; forms and prose cap at 720px.

## Motion

- 150ms, opacity and background colour only. No scale, no bounce.
- Motion marks change: a value updating, a job moving state. Nothing animates at
  rest.
- `prefers-reduced-motion`: no transitions except instant colour change.

## States (every screen)

Defined from the checklist in `DESIGN.md`, with the roles above:

| State | Treatment |
|---|---|
| Loading | Skeleton rows at real row height; no spinner over content |
| Empty | One sentence of what is missing and the one action that fixes it |
| Error | `danger` badge, the `error.code` in mono, what to do, a retry |
| Stale | `warning` badge with the age of the data ("updated 2 min ago") |
| Unreachable | Banner: moss address, last success time, retry; data kept, marked stale |
| Partial | Section-level error for the failed part; the rest shows (see `unavailable` in `API.md`) |

## Personality

Linear is restrained, so personality cannot come from decoration. Suggested, not
agreed: the accent, a wordmark for "KOW", and plain wording with a little voice
in empty states and the first-run text. No mascot. Open: a name treatment and
whether the accent stays `#5e6ad2`.

## Changes from the Linear Style kit, and why

- **Light theme added.** The kit forbids light backgrounds. You asked for both.
  The light values here are new and have not been compared with a reference.
- **`text-3` is `#8a8a93`, not the kit's zinc-500 `#71717a`.** The kit's value
  is 4.1:1 on `bg`, which fails AA for text.
- **`accent-text` added.** `#5e6ad2` as text on the dark `bg` is 4.2:1 and
  fails. It stays valid as a fill with white text (4.7).
- **Flat accent button, no gradient.** The kit's indigo-to-violet gradient is on
  the slop list in `DESIGN.md`.
- **Mono face allowed for data.** The kit bans it; paths and ids need alignment.
- **Status colours added.** The kit defines none and bans pink, green and orange
  utility colours. The four here are muted and contrast-checked.
- **Smaller type, no hero.** Body 14px and 13px dense cells; the kit's 36px hero
  is dropped. Uppercase tracked labels dropped (the kit's own checklist warns
  about them).
- **Radius 6 and 8, not 8 only.** Smaller controls read denser.
- **Dropped:** the kit's navigation, hero, card-grid and footer templates, the
  Tailwind class names, and its "refuse" wording, which is written for code
  generators.
- **Kept:** near-black base, 1px translucent borders, no shadows, one accent
  used sparingly, 150ms transitions, Inter, `lg` radius at most.

## Not yet done

- Icon set: one set, not chosen.
- Mono face and the Inter delivery (self-hosted, since KOW may run offline).
- Contrast of the focus ring and of text on `surface-hover`.
- Screenshots of the dashboard against the slop list (review gate in
  `DESIGN.md`).
