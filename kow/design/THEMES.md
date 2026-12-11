# KOW theme concepts (saved for the "multiple themes" backlog item)

Status: concepts only, nothing agreed. The glass variant is the current base
(`design/library-glass/`). These are the two other looks that were tried on the
Libraries screen, kept so a theme switcher can be built later. Sample data in all
prototypes is invented (`data.js`).

## Where the prototypes are

| Concept | Folder | Style (from the taste skill) | Sheet seed |
|---|---|---|---|
| Original | `design/library/` | `data-terminal`, brand tokens kept (`--keep palette,type`) | 462905490 |
| Flat black | `design/library-flat/` | `true-black-flat`, own palette | 905765488 |
| Glass (current base) | `design/library-glass/` | `true-black-flat` plus glass, built by a Haiku subagent | n/a |

Run any of them with `python3 -I -m http.server <port> --directory design/<folder>`.
`?state=loading|empty|error|offline|jobs-error` shows the defined states.

## Concept A: Original (data terminal)

- **Idea.** A monitoring screen read in long sessions. Cards one tone step above
  the ground, 1px borders, every selection a 1px accent line as wide as its label.
- **Layout.** 56px icon rail on the left (tooltips, 1px accent line on the active
  item, bottom bar of five labelled icons on a phone). Table on the ground with no
  card, 40px rows, Failed files (7/12) and Jobs (5/12) panels below.
- **Colour.** From `TOKENS.md`, dark: ground `#0a0a0b`, surface `#111112`, border
  `#252527`, text `#fff` / `#a1a1aa` / `#8a8a93`, accent `#5e6ad2` (indigo, only as
  the 1px selection line and link text, `accent-text` `#7c87e8`), success
  `#3fb67a`, warning `#e5a53a`, danger `#f26d6d`, info `#5aa9e6`.
- **Components.** 6px radius controls and status badges (rectangles with a shape per
  state), 8px panels, outlined Refresh button, no filled primary.
- **Status.** Coloured pale pairs on every state (green Scanned, blue Scanning,
  red Failed files).
- **Open.** Indigo is the brand accent but the skill bans it by default; the
  accent question in `DESIGN.md` is still open.

## Concept B: Flat black

- **Idea.** Elevation by lightness alone. Colour only on data and on the failing
  state.
- **Layout.** Top bar and a centred 1208px column (no sidebar). The user preferred
  the original's icon rail, so the glass base uses that instead.
- **Colour.** Ground `#000`, card `#111`, nested `#2a2a2a`, border `#1a1a1a`, rule
  `#161616`, text `#fff` / `#b4b4b4` / `#949494`. One data hue, moss green
  `#9fd35c` (the server is called moss). Failed `#e5566f`, warning `#e5a93b`.
- **Components.** Pill controls (999px). One primary: a white Refresh pill with
  black text. Pill search on `#111` with no border. Tabs with a 2px white line as
  wide as the label, nothing in the accent. Cards 20px radius, nested rows 14px.
- **Status.** Neutral pills with a distinct shape per state; colour only on
  "Failed files".
- **Signature element.** A "scans today" strip in each table row: 00:00 to 12:00,
  one bar per job from its real start and finish, a white line at now. Scan green,
  scan with failed files red, metadata white.
- **Contrast.** This is the strongest of the three. The user liked the colours,
  component design and contrast of this theme.

## What a theme would be

A theme is a set of values behind `data-theme` on `<html>`. Markup and layout stay
shared. A theme holds:

1. **Colour roles:** ground, surface, nested, text levels, the data hue, failed,
   warning, status pairs.
2. **Surface treatment:** card fill, blur (`0` for flat), top-edge highlight, card
   and control radius, backdrop glow. This is what separates glass from flat, not
   colour alone.
3. **Control shape:** pill or 6px rectangle, filled or outlined primary.

Fallback idea: the glass theme's opaque fallback (no `backdrop-filter`, or
`prefers-reduced-transparency`) is the flat theme's surface. One theme is then the
fallback of the other.

## Costs and open questions

- **Contrast per theme.** Glass needed `#a8a8a8` for the faint text instead of
  flat's `#949494` to reach 4.5:1 on the worst backdrop. Each theme needs its own
  checked values. `TOKENS.md` still lists the focus ring and text on hover as
  unchecked.
- **Inspector per theme.** Run the taste skill's `inspect.mjs --app` on each theme.
  Glass and gradients need `--allow` for the specific rules, each recorded with a
  reason. `DESIGN.md` already notes glass conflicts with the slop list and
  `TOKENS.md`; a deliberate exception has to be written down.
- **Light theme.** `DESIGN.md` plans light and dark from the start. No light
  concept has been designed or compared with a reference.
- **Accent.** Original keeps indigo, Flat uses moss green. A shared accent role must
  allow each theme to set its own.
- **Where the choice lives.** Per user setting, system preference, or both: not
  decided. It also depends on the stack (F3 in `DISCUSSION.md`).
- **Tokens file.** Values should move into a stack-independent tokens document
  (`TOKENS.md` today holds only the original palette) once the stack is chosen.
