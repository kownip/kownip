# The admin Libraries cards

Each library is a card on the admin Library page. While a job runs, the card's header shows it: the counts under the
library's name, the percentage in the status pill, and a 2px line on the header's lower edge. The unfolded details (the
bottom sheet on a phone) show the library's numbers, what needs attention and its facts. They hold no setting: the Edit
library window changes the schedule and the metadata lookup.

## Sub-features

- `lc-idle` the page lists the libraries.
- `lc-running` after a scan and a metadata refresh of every library, a card has a progress line. The line is 2px high and
  as wide as the card.
- `lc-open` the details show `Scan schedule` and `Metadata lookup` as text, with no switch and no select. On a phone they
  are on the sheet's Schedule tab.

## How to get to it (user POV)

Admin: the side rail's Library. Click a card to unfold it. On a phone, tap a row to open its sheet.

## Driving it with verify-kownip

Preconditions:

- A run from `launch` (a copy of the data). `doctor` is all `ok`.

```sh
node --no-warnings $V drive library-cards
node --no-warnings $V drive library-cards --phone
```

- **Proof:** `PASS` in `steps.log`. `lc-running.folded.png` shows the subtitle, the pill with its percentage and the line
  that follows the card's rounded corners. `lc-open.details.png` (desktop) and `lc-open.sheet-*.png` (phone) show the
  details.

## Gotchas

- The journey starts real jobs on the copy. They are short, so `lc-running` takes its picture as soon as a line shows.
- The phone row's toggle has no box of its own (its `::after` covers the row). The journey taps the row by position.
- The "Needs attention" list shows only for a library with a problem (in the copied data: `Edge Cases`, with titles that
  have no metadata match). The journey does not assert it; the component tests do.
