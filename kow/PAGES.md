# Building a page in KOW

The Libraries page is the reference. Read it (`web/src/pages/Libraries.tsx`) and
`TOKENS.md` before starting a page. The rules below are what carried over from it.

## Shape of a page

1. **Title row**: `<div className="title-row"><h1>…</h1></div>`. The page root takes
   `page-head` so the phone layout puts the toolbar's icons beside the title.
2. **Toolbar** (`components/Toolbar`): the count and a one-line note as the lead; icon-only
   tools at the right. Order of tool groups: actions on a selection (count first, then the
   actions, then clear), select all, create, then view tools (filter, table settings) and
   the page's `⋯` menu. A divider sits between two groups only when both have content.
3. **Table** (`components/DataTable`): the content sits on the page, not in a card.
   Sortable and resizable columns, column visibility through `useTablePrefs`, rows select
   with click, shift and cmd/ctrl. The last column is the pinned **action column**: a row `⋯`
   menu, no fill, the other cells fade out behind it.
4. **Panels** (`Panel`, `Surface`) for anything below the table. Content is a quiet surface,
   never glass.

## Reuse, do not rebuild

- Menus: `Menu`. The row menu on a multi-selection offers only what applies to every
  selected row, with the selection count as its heading.
- Tooltips: `Tip` inside an `icon-btn`.
- Icons: `components/icons.tsx` (20px viewBox, stroke 1.5, round caps and joins, no fill).
  Add new icons there, in that style; a new icon next to the select-all or scan icons should
  look like it was drawn by the same hand (same corner radius, same weight).
- Pills, progress, rows, tiles: the components in `components/`.
- Drawers and confirmations: `Drawer`, `ConfirmDialog`.

## Tokens, not values

Colours, radii, font sizes, glass recipes and the control height come from
`tokens/kow.css`. No raw hex colours, no new radii, no new font sizes. If a page needs a
value that is not a token, add the token and document it in `TOKENS.md`.

## Behaviour that must match

- Phone (≤860px): the table becomes cards, the toolbar's tools join the title row, tooltips
  and dividers are gone, every label stays in the accessible name.
- Wide (≥1321px): columns can outgrow the table, which scrolls sideways inside itself.
- Menus open in a portal and flip upward near the bottom edge.
- Keyboard: toolbar buttons, menus (arrows, Home, End, Escape) and rows all work.
- Every icon-only control has an accessible name.

## Checking a page

1. Tests next to the page (`*.test.tsx`): toolbar order and dividers, selection and bulk
   actions, row menu, empty, loading and error states. `Libraries.test.tsx` is the template.
2. `npm run typecheck`, `npm run lint`, `npm test`.
3. Look at it in a browser at desktop width (about 1400px) and phone width (390px): no
   clipped menus, no overflow, the action column over the page, the phone header on one row.
