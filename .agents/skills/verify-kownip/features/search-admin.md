# System results for an admin

An admin sees one more filter in the Home search pane, `System`. It lists admin pages, settings, users, roles,
files and jobs that match the query, from `GET /api/v1/admin/search`. Each result opens its admin page. A viewer
never sees this filter or these results.

## Sub-features

- `sys-chip` the `System` filter shows for an admin and not for a viewer.
- `sys-hits` a query lists a `System` group with a count, at most 3 results under All and 5 under System.
- `sys-open` a result opens its admin page (for example a user opens `#/admin/users`, a job opens
  `#/admin/jobs/<id>`).
- `sys-down` when the admin search fails, the group says `unavailable`.

## How to get to it (user POV)

- Open the Home search pane (search-pane.md) as an admin and type.

## Driving it with verify-kownip

Preconditions:

- `doctor` is all `ok`. The admin is `admin`.

No journey yet. Write `journeys/search-admin.mjs` with these steps:

- **Viewer has no System.** With the default viewer `page`, open the pane. Group `Filter results` has no button
  `System`.
- **Admin chip.** `const admin = await open('admin')`. Open the pane there. Group `Filter results` has a button
  `System`.
- **Hits.** Fill `users`. Save the answer of `GET /api/v1/admin/search?q=users`. The label `System <n>` shows
  (`.hm-lab`), and `<n>` is the number of items in the answer.
- **Open.** Choose the first `System` result. The URL is the admin route that the answer's kind gives (a page
  `admin.pages.users` opens `#/admin/users`).
- **Proof.** Both panes (viewer and admin), the JSON answer and the admin page.

## Gotchas

- The admin portal is a separate chunk. The first visit compiles it in Vite and takes some seconds. Wait for its
  page, not for a fixed time.
- The pane has no ARIA role (see search-pane.md).
- `roles` and `activity` hits open other pages than their names (`#/admin/users`, `#/admin/dashboard`).
