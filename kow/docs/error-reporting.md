# Error reporting (kow plan)

Status: plan, revised after a review against the code. Not started. The moss half is in
`moss/docs/error-reporting.md`. Depends on its step 1 (request id, `Error.request_id`) and
step 4 (report endpoint).

## Goal

Every error that kow shows can be turned into a report with one action. The report holds
the detail needed to troubleshoot, with no secrets. Admins can read the server log.

## Today (verified in code)

- `packages/shared/src/api/request.ts`: `ApiError { status, code, details, retryAfter }`.
  The code and details are kept but mostly not shown.
- 92 `catch` sites. `instanceof ApiError` appears 22 times in 20 files. About 33 "Couldn't"
  or "Could not" strings and 9 "server is reachable" strings.
- **Two places build `ApiError`:** `request.ts` and `sse.ts` (`sse.ts` has its own `fetch`).
  Both need the new fields.
- Most pages surface errors through react-query (`query.isError`, `refetch`; for example
  `TaskPage.tsx`, `Queue.tsx`), not through `catch`.
- A network failure and a moss error look the same to the user.
- `useToast` (`packages/shared/src/hooks/useToast.tsx`) holds one message, hides after
  3.8 s and has no action.
- `request()` receives a concrete path. There is no path template or operation name.
- Existing components to reuse: `LiveLog`, `ConfirmDialog`, `Pagination`, `DataTable`,
  `Toolbar`, `Surface`, `Menu`.

## Work

### 1. Error model (shared)
- `ApiError` gains `requestId` (from `error.request_id`, else the `X-Request-Id` header) and
  `at` (time of the response). Add them in `request.ts` and `sse.ts`.
- `NetworkError` for a failed `fetch` (no response). A non-JSON 502, 503 or 504 (a proxy or
  a server that is down) maps to "Can't reach the server", not `unknown`. A response body
  without `request_id` (router 404 and 405, `/video/`) is fine: use the header only.
- `describeError(err, fallback)`: returns `{ title, message, code?, requestId?,
  kind: 'api' | 'network' | 'unknown', retryAfter? }`. Text follows the `asd-ste100` skill.
- Use the generated `ErrorCode` union from the spec (moss generates the enum from its
  registry) so a `code === '...'` check is type-checked.
- Replace the fixed-text catches in batches by page. Keep the existing `code` branches
  (`unauthenticated`, `cannot_play`, profile errors).

### 2. Standard error display
- Extend `Toast`: an action slot, pause on hover and focus, `aria-live`. A "Details"
  button that disappears after 3.8 s fails accessibility. Then `ErrorToast` with "Details".
- `ErrorPanel` for a failed page load. It takes a react-query `error` (`query.error`) and
  `refetch`. Shows message, code, request id (monospace, click to copy), "Copy report" and
  "Retry".
- Client (non-admin) screens show code and request id only behind "Details". Admin shows
  them by default. Tokens only, no raw values (`TOKENS.md`). Phone width (390 px) and
  desktop must both work.

### 3. Send to admin (issues)
Every signed-in user, admins too, can send an error to the admin as an **issue**. moss builds
and stores the report (moss plan, step 5). kow sends only the request id, an optional note
and the client info.
- `ErrorToast` and `ErrorPanel` get a **Send to admin** action for everyone. For an admin
  the label is **Save as issue**, and it sits next to Copy and Download.
- Dialog (`ConfirmDialog`): a note field (1000 characters), the text "This sends the error
  details and your note to the server admin.", and a "What is sent" expander (error, request
  path, browser, note). Buttons: Send, Cancel.
- After sending: a toast "Sent to the admin." A 429 shows the `Retry-After` wait. A repeat
  send for the same request says it updated the issue.
- The button is disabled when the error has no `requestId` (router 404 and 405, `/video/`,
  network errors); for those the copy report is the only action.
- A non-admin has no way to read issues back in slice 1 (send only).

### 4. Report action
- "Copy report" builds the text in kow: error (code, message, status, details, request id,
  time), request (method, the concrete path, query keys only, no values or body; ids in a
  path are not secret), client (kow build, user agent, route, admin yes or no), server
  (from `/api/v1/server`, which is public).
- Admin only: calls `GET /api/v1/admin/diagnostics/report?request_id=...&job=...` and
  appends the log excerpt and the job log. moss already scrubbed it: kow does not scrub a
  second time. kow scrubs only the part it builds (query keys, user agent).
- Preview in `ConfirmDialog`: the user sees the text. Buttons: Copy, Download (a `.txt`
  file), Cancel.
- **Clipboard needs a secure context.** `navigator.clipboard` works on https or localhost
  only. moss on a LAN over http has none. Fallback: a selected textarea, or the download.
- Keep a list of the last ~20 failed requests in memory (method, path, status, code,
  request id). Never store bodies.

### 5. Admin pages
- **Issues** tab in the admin shell nav (routes are in `packages/admin/src/AdminRoutes.tsx`;
  find where the Jobs and Queue nav entries are defined and add it next to them).
  - A badge with the open count, from `GET /api/v1/admin/issues/summary`. Refresh on route
    change and about every minute while the portal is open. The badge is the only
    notification.
  - The page follows the Libraries recipe (`PAGES.md`, `TOKENS.md`): `DataTable`,
    `Pagination`, `Toolbar` icon-only. Columns: status, title (code and message), reporter,
    time, request id. Filter: open or resolved (default open).
  - Detail view: the stored report text (read-only, monospace), the reporter's note, and
    links "View in Logs" (by request id) and "Open job" (when there is one). Actions:
    Resolve, Reopen, Delete, Copy, Download.
  - The detail text is the stored snapshot: it still shows after the log lines are purged.
  - Reuse the badge style from `Outline` (`kow-outline-badge`) if it fits; otherwise extend
    the shared component. No one-off CSS.
- **Logs** page (`/admin/logs`), built like the Libraries page (read `PAGES.md`, `TOKENS.md`,
  `MOTION.md` first). `DataTable`, `Pagination`, `Toolbar` icon-only. Filters: level,
  time range, request id, job, text (the time range is required for text search). Refresh
  by polling with the cursor; reuse `LiveLog` for a live tail later.
- Logs page, "Files" tab: the list from `GET /api/v1/admin/logs/files` (name, size,
  modified) with a read-only view (tail) and a download button. It works when the database
  view is empty or fails.
- Logs page: a priority column and filter. A box "Find by request id".
- **Settings → Logs:** size cap, age per priority (low, normal, high), debug logging with a
  timer, stderr on or off. Show current disk use and the rows deleted by the last purge. A
  banner while debug logging is on, read from the admin endpoint (not `/api/v1/server`).
- `JobPage` and `TaskPage`: "Download job report" and "View in Logs" (filtered by job).
  Reading the job log stays as it is (`getJobLogs`).

### 6. API pin
After moss step 1, step 4 and step 5: re-copy the spec (`api/PIN.md`), run `npm run gen:api`.
Never edit `moss-openapi.yaml` in kow.

## Later
Admin pins (issues cover the "keep this" case), the critical quota and "keep critical rows"
(cut in the moss plan), email or webhook notification of new issues, a way for a reporter
to read their own issues and replies, the SSE log tail,
a zip report, an "Open issue" button with a prefilled URL (summary only).

## Tests
- `describeError`: api, network, 502 without JSON, unknown, missing request id, 429 retry.
- `request()` and `sse.ts`: header and body field both read; a failed fetch gives
  `NetworkError`.
- Report builder: no body, no query values; admin and non-admin shapes; the clipboard
  fallback.
- Components: `Toast` with an action (pause on hover and focus), `ErrorPanel` with
  `query.error`, preview dialog (copy and download).
- Send to admin: the button is off without a request id; 429 shows the wait; the admin label
  is "Save as issue"; the dialog shows what is sent.
- Issues page: list filter, detail view, resolve, delete, badge count and refresh.
- Logs page model tests (filter to query string), as for `formatModel.test.ts`.
- Browser check at 390 px and desktop before calling a page done.
- Run only the targeted checks while working. Full test and lint once, on commit.

## Open decisions
- Code and request id on every client toast, or behind "Details" (plan: behind "Details").
- Settled: issues include the concrete path with ids; only admins read them.
- Settled: the portal badge is the only notification. Email or a webhook is not planned.
- Direct upload of a report to a service we run: not planned. The user attaches the file to
  an issue.

## Order of work
1. Error model and `describeError`, with the first batch of pages (works before moss step 1;
   `request_id` is optional until then).
2. `Toast` action, `ErrorToast`, `ErrorPanel` and the report preview (client part).
3. After moss step 4: admin log excerpt, Logs page, settings, job buttons.
4. After moss step 5: Send to admin, the Issues tab and its badge.
