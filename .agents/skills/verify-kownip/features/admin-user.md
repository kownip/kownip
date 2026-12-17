# Admin: one user's page

A row of the admin's Users table opens the page of that account (`/admin/users/<id>`): a header with actions, then the
tabs Overview, Profiles, Access & limits, Sign-in, Activity, Downloads and Preferences. It replaces the edit dialog.
Code: `kow/apps/app/src/admin/pages/user/`.

## Sub-features

- `usr-data` the viewer saves a playback preference and a recent search, and plays `Test Movie`. The admin API has the
  session and the preference, and never the recent search.
- `usr-tabs` at 2560x1080, 1440x900, 900x1000 and 390x844: the row opens the page, and each tab has no script error, no
  4xx or 5xx from the admin API, no error panel, nothing that runs out of the page, no text cut without an ellipsis, no
  glass in the content (the `control` material of a segmented control is allowed), no target under 24 px, and equal gaps in the card grids.
- `usr-reload` the tab is in the address.
- `usr-edit` a draft survives a look at another tab, and Save changes the account.
- `usr-disable` Disable asks first, then Enable brings the account back.
- `usr-missing` an unknown id says "No such user".

## How to get to it (user POV)

Admin: Users in the side rail, then a row. Also a name in the Dashboard's Users widget, a user in the admin search, and
Account in a person's sheet on Insights.

## Driving it with verify-kownip

```sh
node --no-warnings $V launch --fresh
node --no-warnings $V drive admin-user   # about 2 minutes
```

- **Proof:** `PASS` in `steps.log`, and `[]` in `usr-tabs.problems.json`.

## Gotchas

- A play shows within one recorder pass (30 s), so `usr-data` waits for it.
- The journey puts the viewer's name back at the end. After a failure between `usr-edit` and the end, `launch` again.
- Since #77 (2026-12-17) the page is zoomed by `--hero-scale` above the phone layout. The crumb's chevron hangs 4 page
  pixels left of the page by design, so the out-of-the-page check allows 4 times the zoom. An empty loading skeleton
  line (`span.sk`) is not text that is cut, so the ellipsis check skips elements with no text.
