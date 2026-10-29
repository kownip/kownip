# KOW implementation plan (phase 1: contract and documents)

Status: phase 1 is historical. The stack was decided (F3: React, TypeScript, Vite,
plain CSS) and the web client in `web/` is scaffolded, so the "no application
code" limits below no longer apply. The spec is pinned in `api/` (see `api/PIN.md`).
Original status: proposal, approved to start by the user. Nothing here picks a stack or
adds application code. `DISCUSSION.md` stays the record of topics; this file
lists the work.

## Goal

Get from "moss has no API contract" to a pinned contract and KOW documents that
describe a read-only admin dashboard as the first slice, ready for a stack
recommendation. First slice per E4 (revised): the dashboard. Moss has no users
or auth yet, so the dashboard is read-only and open, for localhost or a trusted
network only.

## Out of scope for this phase

- Application code and any framework or stack choice (F3, stays open).
- Multi-server work (group G, parked), on-demand reading (A7, parked), forage
  internals.
- Auth, setup wizard, user management (wait for moss).
- Commits and pushes, unless the user asks.

## Steps

### 1. Close out the moss OpenAPI work

Owner: the moss agent `b7124656-ad1c-4dca-9aa9-16cb1b204236` (workspace
`wks_8c37ab79d7ef55a2`, repo `/Users/littlerandom/development/kownip/moss`).
Its turn ended while a validation subagent was still running.

- Ask it to finish, and to report: its written plan (format, location, hand
  written or generated, how spec and code are kept in step, how a mock is run,
  how admin and user are tagged), the validation result, and the exact commands.
- Files it has so far: `api/openapi.yaml` (34 operations, includes a proposed
  `/api/v1/admin/dashboard`), `docs/api.md`, `internal/server/openapi_test.go`,
  `go.mod` (adds `gopkg.in/yaml.v3`). Nothing committed.
- Verify (subagent): build, full test suite, spec lint, mock starts. Return a
  verdict and failing test names only.
- Verify (you, by reading): the dashboard operation, and two or three other
  schemas, against their handlers in moss. A subagent's report is a claim.
- Done when: tests pass, the spec lints, the route-parity test fails when a
  route or spec entry is removed (try once, then undo), and the report exists.

### 2. Decide how KOW pins the contract (C2)

- Options: a copied spec file with a recorded version; a git submodule; a fetch
  script that downloads a tagged version. Read how moss versions the file first
  (`info.version`, tags, a breaking-change check).
- Produce a short recommendation with the reason. Do not implement it. Record it
  in `DISCUSSION.md` under C2 as `leaning`.

### 3. Map the dashboard to the contract

- List what a first dashboard shows, from what the spec offers: server health,
  library counts and last scan, jobs, current activity, resource figures. Mark
  each item as: in the spec now, in the proposed dashboard endpoint, or missing.
- For each missing item, write a request to moss (what field, why). Do not
  invent data moss cannot provide.
- Check the proposed dashboard endpoint for: partial failure (one source down),
  no auth, and size of the response.

### 4. Write the KOW documents

- `API.md` (new): the dashboard screens mapped to endpoints with the pinned spec
  version, the gaps from step 3, and the rules (read-only, no auth, admin tag).
- `DISCUSSION.md`: record the findings under C2, A6, E4 and B4. New ideas go
  into the Ideas parking lot; new conflicts into the Conflicts log. Do not
  rewrite existing topics. Do not mark anything `agreed`.
- `SPEC.md`: add the first-version scope (dashboard, read-only, no auth) only
  after the user confirms it. Keep it out until then.
- `README.md` and `AGENTS.md`: leave the `TODO` entries as they are.

### 5. Stack recommendation (stop here and report)

- From the dashboard needs, write a short recommendation for F3: what the UI
  needs (polling or streaming updates, charts, tables), how it is served in the
  two packagings (D1), and how it reads the API URL at runtime (D2).
- Give one recommendation with reasons and one alternative. Do not start
  building. The user decides.

## Order and dependencies

1 then 2 and 3 (can overlap) then 4 then 5. Step 4's `SPEC.md` change waits for
the user. After step 5, the next phase (mock, then the dashboard slice) starts
only on the user's go.

## Verification summary

| Step | Verified by | Evidence kept |
|---|---|---|
| 1 | subagent runs tests and lint; you read the schemas | verdict, failing names |
| 2 | you | recommendation in `DISCUSSION.md` |
| 3 | you, against the spec file | table in `API.md` |
| 4 | you | docs read through once |
| 5 | the user | recommendation message |

# Phase 2: dashboard slice

Status: started. Read-only and no auth, as in phase 1. Full wording of the moss
requests and the reasons are in `API.md`, section "Requests to moss".

## Steps

### 6. Dashboard from the existing endpoints (built, checked live)

- Done: `/dashboard` reads health, libraries, jobs and activity through
  `getDashboard()` (`web/src/api/dashboard.ts`). One failing source does not hide
  the others. Tests use stubbed `fetch`.
- Checked against a running moss (dev proxy: `KOW_API_TARGET`) with one test
  library, at desktop and phone width. That caught one bug: a finished job showed
  its last progress instead of its result, hiding failed files. Fixed.
- Not checked: failure states in the browser (moss down, a source erroring), and
  a long job or activity list.

### 7. Requests to moss for the missing items

Owner: the moss repo. KOW does not invent this data; until each lands, the
dashboard leaves that item out.

- Item counts per library (movies or series, episodes, files, files not yet
  probed, items with no metadata match).
- Version and uptime: the moss version, the spec version it serves, uptime.
- Resource figures: process memory, data directory disk free and total, whether
  library roots are visible (say if CPU is not available).
- Metadata provider state: configured, last success, last error.
- Active streams: a count and list of open playback sessions, or a statement that
  moss cannot know.
- Queued job state: add `queued` to `Job.state`, so a scan or refresh that waits
  for a free runner can show as Queued instead of being missing from the list.
- Progress as x of y: report a total for every phase, so the screen can show
  "x of y" and a bar. Today `ScanProgress` has no total while files are being
  walked (only `found`), so the screen shows "Walking files · N found" with no bar
  until probing starts (`to_probe`, `probed`).
- Spec fixes: declare `ActivityEvent.time` as `date-time`; say whether `ops` is a
  surface and whether `/healthz` stays unauthenticated; add `license` and a
  non-localhost `servers` entry; persist jobs across restarts or expose moss's
  start time so the screen can say history was cleared.
- A directory browser for the library root (`GET /api/v1/admin/fs?path=`), so the
  Add library drawer can pick a server-side directory instead of typing one.
  See `MOSS-REQUESTS.md`, section 10.
- Make the existing `MOSS_TRANSCODE_WORK_DIR` settings item writable (it is a `path`
  row today, deliberately read-only), so an admin can move vod's scratch files
  without editing env and restarting moss. See `MOSS-REQUESTS.md`, section 11.

Status 2026-10-29: pin moved to moss spec 0.23.0. Landed in moss: counts and size,
`queued`, progress totals, `resources`, `metadata_providers`, spec fixes, streams,
metrics history, writable `MOSS_TRANSCODE_WORK_DIR`. Still open: the directory
browser (moss task 10.9). The pages do not use the new data yet; that is the next
slice (dashboard placeholders, Size column, queued state, Settings work dir).

Done when: each request is sent to moss, and the pinned spec is refreshed
(`api/PIN.md`) as items land.

### 8. Libraries redesign (merged into the live page)

- Built, then merged and simplified: `/libraries` now has one flat table for
  every library, movie or show, with a Kind column. The stacked/tabs layouts and
  the View menu were dropped. Column headers sort (ascending on the first click,
  then reversed; missing values stay last). A filter icon at the right of the
  toolbar opens a single-select menu: All libraries, Movies, Shows, Running,
  Failed files, Not scanned, Scanned, each with a count. Saved or combined
  filters are future work. Counts are joined from the dashboard; Items is movies
  for a movie library and series for a show library, Episodes is shows only, and
  Size and Seasons come from the dashboard counts (`size_bytes`, `seasons`) since the pin moved to 0.23.0; Seasons is shows only. The row menu and side
  drawer are live: scan, refresh metadata, cancel, edit name/scan interval,
  remove (kind and root path are read-only, per moss). The bottom Failed files
  and Jobs sections lost their glass cards and sit flat on the page.
- The page can be seen without a real library by running moss's mock server
  (`go run ./cmd/moss-mock` in `../moss`) and `npm run dev:mock` in `web/`.
- The Add library drawer is live (`POST /api/v1/libraries`), with a typed root
  path until moss's directory browser (step 7) lands.
- Still from moss: the directory browser (step 7). Sorting is header-only, so the mobile card list
  has no sort control yet.

### 9. Decisions that wait for the user

- Decided: write actions (scan, refresh metadata, edit, remove) are in scope.
  They are mocked first. Calls to moss follow once the user agrees which
  operations to wire up.
- Decided 2026-10-28: adding a library is a primary button in the Libraries title
  row (and in the empty state) opening a side drawer (name, kind, root path, scan
  interval) that calls `POST /api/v1/libraries`. The root path is typed for now;
  a moss directory browser (step 7) will replace the field. `kind` and
  `root_path` are immutable after creation, per moss.
- The first-version scope in `SPEC.md`.
