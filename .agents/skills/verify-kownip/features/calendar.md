# Calendar

Each user keeps a list of series and sees the days their episodes air. A wide window shows a month, a week or a list,
with "Up next" beside the month and the week where there is room. A phone shows a small month with the list under it.
The feature has a switch and its settings in Preferences → Calendar, saved per user on the server.

## Sub-features

- `cal-nav` the `Calendar` button is right of `Search` in the bar, and opens the page in one click.
- `cal-empty` with no series, the page offers what airs soon in the library; one click adds a series.
- `cal-add`, `cal-add-search` the Add shows dialog searches the library and stays open for the next series.
- `cal-month`, `cal-day`, `cal-week`, `cal-list` the three views, and the popover of a day with more than fits.
- `cal-pick`, `cal-foot` (phone) a tap on a day moves the list to it; the last row clears the tab bar.
- `cal-open` an episode opens its title page at that season. On a phone the season chips stop below the close button.
- `cal-title`, `cal-title-added` the title page adds and removes the series.
- `cal-prefs`, `cal-off` the settings; off hides the button, and the page says how to turn it on.
- `cal-wide` 1024, 1920 and 3440 px in every view: the body is centred and at most 2200 px wide.

## How to get to it (user POV)

- Desktop: the `Calendar` button in the bar, or the keys `g` then `c`.
- Phone: the `Calendar` tab.
- A typed address: `#/calendar`. Settings: `#/preferences/calendar`.
- A series page: `Add to calendar`.

## Driving it with verify-kownip

Preconditions:

- `doctor` is all `ok`, on a run from `launch` (a copy of the data).
- The copy has the series that `journeys/calendar.mjs` names at its top.

Run `node --no-warnings $V drive calendar`, then `node --no-warnings $V drive calendar --phone`. Both must end with
`PASS` in `steps.log`.

Before the drive, the journey gives those series air dates around 2027-03-10 in the run's own database, and each page
has its clock fixed at that day. At each picture it looks for text that is cut without an ellipsis, text on text,
elements outside the window, and a page that scrolls sideways. Look at the pictures too: the checker cannot see
bad spacing.

## Gotchas

- Run desktop and phone one after the other. They use the same viewer, so at the same time each changes the other's list.
- The checker skips 1 px boxes (text for screen readers) and strips that scroll sideways (season chips).
- Episodes that have no file are in the database only while `metadata_episodes_without_files` is on. With it off, the
  calendar has no future episodes to show.
- With acquisition off, an episode with no file is not in the title page's list, so its link opens the title with no
  row selected.
- 2026-12-19: passes on desktop and `--phone`.
