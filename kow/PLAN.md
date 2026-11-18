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
browser (moss task 10.9).

Status 2026-10-30: the pages use the new data. Size column, Queued state and the Settings
work dir were already wired. The dashboard now shows Library size and Queued jobs tiles,
Playing now (streams), Resources (memory, data disk) and Metadata providers panels, and
raises attention items for an unreadable library root, an unconfigured provider and a
section moss could not build. Only "Server load (CPU and bandwidth)" is still listed as
not available. Not checked in a browser (390px and desktop), and the metrics history
(`/api/v1/admin/metrics`) is not drawn yet.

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
- The page can be seen by running moss (`go run ./cmd/moss` in `../moss`) and `npm run dev`.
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

# Phase 3: split into client, admin and shared (npm workspaces)

Status: decisions confirmed 2026-10-29; steps not started, waiting for the user's
go. Drafted from `DISCUSSION.md` section H. Nothing is built. This phase changes no behaviour: the admin app must look and work as it
does today. The viewing screens (H4) and the player (H5) are a later phase.

## Goal

The repo root becomes an npm workspace with three packages, and the old `web/`
folder is dissolved, so the viewing client and the admin app are separate bundles
with a hard dependency boundary and one shared component library. Each app folder is
named after its URL prefix (`apps/app` is served at `/app/`, `apps/admin` at
`/admin/`):

```
kow/                      workspace root (commands run from here)
  package.json            "workspaces": ["apps/*", "packages/*"]
  apps/
    admin/                today's app, served at /admin/   (@kow/admin)
    app/                  the viewing app, served at /app/ (@kow/app)
  packages/
    shared/               components, api client, auth, tokens (@kow/shared)
  api/  design/  docs     stay where they are
  dist/                   app/ and admin/ side by side, embedded by moss
```

Both apps keep the hash router and `base: './'` (H3). The URLs are
`/app/#/…` and `/admin/#/…`, and `/` redirects to `/app/` (H2).

## Decisions (confirmed by the user 2026-10-29)

1. **Workspace root is the repo root** (changed 2026-10-29 from `web/`). The old
   `web/` source folder goes away (the client prefix was first `/web/`, now `/app/`,
   so the old folder name is no longer needed to avoid a clash), and `gen:api`
   reaches `api/moss-openapi.yaml` without `../../../`. Commands run from the repo root; `AGENTS.md` is updated in step 15.
2. **Package scope `@kow/*`** (`@kow/shared`, `@kow/admin`, `@kow/app`). Each app
   folder is named after its URL prefix.
3. **`tokens/` moves into `packages/shared`** (it is the design system, used by both
   apps), and `TOKENS.md` paths are updated. Alternative: leave it at the repo root and
   keep `fs.allow: ['..']`, which makes the shared package depend on a path outside
   itself.
4. **Shared is consumed as source**, with no build step: the package's `exports`
   points at `src/index.ts` and each app's Vite compiles it. This avoids a "build
   shared first" ordering. The cost is that every app typechecks the shared code it
   imports. (If this proves slow, add TypeScript project references.)
5. **`Login` is shared, `Setup` stays in admin.** Both apps need a sign-in screen;
   only the admin app sends someone to first-run setup (the client links to it).
6. **Generic primitives start in `shared`; the rest promote on second use.** `shared`
   starts with generic primitives (see the table) even though only admin uses them
   today, because the client is the reason for the library. Anything else (`DataTable`,
   `Toolbar`, `Pagination`, `Rows`, `PasswordDrawer`) moves there when the client
   actually needs it, not before.

## What goes where (proposed, verified in step 10)

Classified from file names only; step 10 checks each file's importers.

| Package | Contents |
|---|---|
| `shared` | `api/client.ts`, `api/auth.tsx`, `api/schema.d.ts`; `RequireAuth` (takes an `admin` option), `AuthCard`, `Login`; `Glass`, `Surface`, `Panel`, `Drawer`, `Fields`, `Menu`, `ConfirmDialog`, `Toast` and `useToast`, `Skeleton`, `ProgressBar`, `PosterGrid`, `Tile`, `Backdrop`, `Tabs`; all of `icons/`; `materials/`; `styles/base.css`; `tokens/`; fonts; `usePhone`, `useNow`, `useHideOnScroll`, `useMagnifier`; `prefs.ts`, `config.ts` |
| `admin` | `AdminShell`, `Sidebar`, `Header`, `navItems`, `Toolbar`, `DataTable`, `Pagination`, `Rows`, `ListPage`, `Outline`, `PasswordDrawer`, `tablePrefs`; every file in `pages/` (Dashboard, Libraries, Jobs, Settings, Users, ApiDocs, Setup, and so on); `api/dashboard.ts`, `api/users.ts`, `api/hooks.ts`, `api/openapi.json`; `useRowSelection`, `useScrollSpy`, `useSidebar`, `useNavPrimary`, `useGlobalSearch`; `scripts/gen-openapi.mjs` |
| `app` (client) | new: its own shell, routes and screens; `hls.js` and the subtitle renderers (later) |

`PasswordDrawer` is admin-only for now (the client's account screen will need it;
that is the first "second use" to promote).

## Steps

### 10. Inventory and baseline (no changes)

Owner: a `scout`, then you read the result.

- For every file in `web/src/components`, `hooks`, `icons`, `api`, `styles`,
  `materials`: list who imports it. Return a table, nothing else. Check it against the
  proposal above and fix the proposal, not the code.
- Run the four gates from `web/` (`typecheck`, `lint`, `test`, `build`). Record the
  pass counts and the size of `dist/`. This is the baseline every later step must match.
- Done when: the table exists, the baseline numbers are written in this file, and the
  decisions above are confirmed.

**Result (2026-10-29, done).** Run from `web/` on Node 22, nothing changed.

Baseline every later step must match:

| Gate | Result |
|---|---|
| `typecheck` | pass |
| `lint` | pass, 0 warnings, 0 errors |
| `test` | pass: 27 test files, 258 tests, 0 failed, 0 skipped (vitest 5.0.5) |
| `build` | pass, 279 modules; `index.html` 0.43 kB, CSS 88.82 kB, JS 552.62 kB (161.59 gzip, with the >500 kB chunk warning), one woff2 48.25 kB; `dist/` 684K, 3 files in `assets/` |

Findings that change the plan (checked by hand against the source):

- **`Drawer` imports `components/ListPage.css`**, which `Toolbar` (admin) and
  `pages/JobPage` also import. The file is 66 lines of list-page states, banners and
  drawer sections. `shared` cannot depend on an admin file, so step 12 splits it: the
  drawer rules move next to `Drawer`, and the rest stays with `Toolbar` in admin.
- **`useHideOnScroll` moves to admin.** Only `AdminShell` uses it.
- **`Glass` has no importer outside its test.** It is dead code today. Keep it in
  `shared` as a material primitive (the client's chrome will use it), and say so in the
  export surface rather than leaving it unexplained.
- **`api/hooks.ts` and `api/users.ts` (admin) import `useToast` and `prefs` (shared).**
  That direction is fine. No proposed-shared item imports `pages/`, `navItems`,
  `Sidebar`, `useSidebar`, `api/dashboard`, `api/users` or `api/hooks`.
- **`styles/index.css` imports `../../../tokens/kow.css` and `tokens/themes/glass.css`**
  (repo root), and `styles/base.css` references the fonts in `src/assets/fonts`. Step 12
  moves tokens and fonts into `shared`; each app keeps its own small `index.css` that
  imports them, so the entry stays per app.
- **`config.ts` fetches `./config.json`** (from `web/public/`) and is used by
  `api/client.ts` and `PosterGrid`. With two apps, each serves its own `config.json`
  (both `{ "apiBase": "" }`), or `shared` takes the URL as an argument. Decide in step 11.
- **No `import.meta.env` anywhere**, and no icon is imported by a hook, api, prefs or
  config file, so the icons move as one unit.

Tension with decision 6: every `shared` primitive (`Surface`, `Panel`, `Fields`, `Menu`,
`ConfirmDialog`, `Toast`, `Skeleton`, `ProgressBar`, `Tile`, `Tabs`, `usePhone`,
`useNow`, `PosterGrid`) is used only by admin pages today, so "promote on second use"
read literally would leave `shared` nearly empty. Reading used here: generic
primitives start in `shared` because the client is the stated reason for the library;
the second-use rule applies to everything else (`DataTable`, `Toolbar`, `Pagination`,
`Rows`, `PasswordDrawer`). Confirmed by the user 2026-10-29.

### 11. Workspace scaffold: everything moves to `apps/admin`, unchanged

- `git mv` the app (`src/`, `index.html`, `public/`, the configs) into `apps/admin/`,
  keeping history. `web/package.json` moves up to become the repo-root
  `package.json` and the workspace root, and the empty `web/` folder is removed:
  shared dev
  dependencies (typescript, eslint, vitest, testing-library, vite, openapi-typescript)
  stay at the root; runtime ones (react, react-router, react-query) go to the packages
  that use them.
- Root scripts run across workspaces: `typecheck`, `lint`, `test`, `build`, with
  `--workspaces --if-present`. `dev` takes a workspace
  (`npm run dev -w @kow/admin`). `gen:api` and `gen:docs` move with their owners.
- Settle the tooling details here: flat eslint config at the root, vitest `projects`,
  one `tsconfig.base.json`, TypeScript held at 6.0.x and eslint at 9.x as today.
- Admin builds to `dist/admin/` at the repo root; `.gitignore` changes from
  `web/dist` to `dist`.
- Done when: gates match the baseline exactly (same tests, same pass count), and the
  admin app behaves as before at `/admin/#/…`. Commit a checkpoint.

**Result (2026-10-30, done, not committed).** Branch `workspaces` in the main checkout
(no worktree). Moves were `git mv`, so history follows the files.

- Layout: `apps/admin/` holds `src/`, `index.html`, `public/`, `scripts/`,
  `vite.config.ts` and the four `tsconfig*.json`; the repo root holds `package.json`
  (workspace root, `apps/*` and `packages/*`), `package-lock.json` (regenerated by one
  `npm install`) and `eslint.config.js`. `web/` is gone. Shared dev tooling is in the
  root `devDependencies`; react, react-router and react-query are `@kow/admin`
  dependencies. Root scripts: `dev`, `build`, `preview`,
  `typecheck`, `lint`, `test`, `gen:api`, `gen:docs`; `lint` runs once at the root.
- Path fixes, all one line each: `vite.config.ts` (`fs.allow ['../..']`, `outDir`
  `../../dist/admin` with `emptyOutDir`), `styles/index.css` (tokens at
  `../../../../tokens/`), `materials.test.ts` (the same path to `tokens/themes`, found by
  the one failing test), `scripts/gen-openapi.mjs` (`../../../api/`), the `gen:api`
  script, the eslint ignores (`**/dist`), `tsconfig.node.json` (no longer includes the
  moved `eslint.config.js`), `.gitignore` (`dist`), and the untracked `.claude/launch.json`
  (`npm run dev -w @kow/admin`).
- Checked: `typecheck` and `lint` pass; `test` is 27 files and 258 tests, as in the
  baseline; `build` is 279 modules with the same sizes. Stronger than the sizes: every
  file in `dist/admin/` (`index.html`, `config.json`, the JS, CSS and font) is
  byte-identical to the old `web/dist`, so the admin app is unchanged. `gen:api`
  reproduces `schema.d.ts` exactly.
- Not checked: the app in a browser (the output is identical, so layout cannot have
  moved, but nothing was opened), and `dev` from the new location.
- Found, not changed: the committed `src/api/openapi.json` is stale against the pinned
  spec. The pin was refreshed in `8482e9d`, after the last `openapi.json` update in
  `8169ee3`, so `npm run gen:docs` rewrites it with a 1,376-line diff. I restored it so
  this step carries no unrelated change. Regenerate it in its own commit.
- Not yet updated, on purpose (step 15): `AGENTS.md`, `README.md`, `PAGES.md`,
  `AUTH.md` and `MOSS-REQUESTS.md` still say `web/…` and "run from `web/`".
- Left as is: the uncommitted `MOSS-REQUESTS.md` change that was there before.

### 12. Extract `packages/shared` (done as one move)

Planned as four areas; done in one pass instead, dependencies first, because the planned
order (api, auth and Login first) would have made shared import files still in admin.

**Result (2026-10-30, done, not committed).** Branch `workspaces`.

- Moved with `git mv` to `packages/shared/src`: `tokens/`, `materials/`, `icons/` (all of
  them, nav icons included), `assets/fonts`, `styles/base.css`, `config.ts`,
  `api/auth.tsx`, `api/schema.d.ts`, the components Backdrop, Surface, Panel, Fields, Menu,
  Skeleton, Glass, Tile, Toast, Tabs, ConfirmDialog, PosterGrid, Drawer, AuthCard,
  RequireAuth, Login (with their css and tests), and the hooks useMagnifier, useNow,
  usePhone, useToast.
- New in shared: `index.ts` (the one public surface), `styles.css` (tokens, theme, base,
  material recipe, controls; apps `@import '@kow/shared/styles.css'`),
  `styles/controls.css` (`.btn` taken from admin `pages.css`, `.icon-btn` from
  `Header.css`), `api/request.ts` (`ApiError`, `request`, `setUnauthenticatedHandler`,
  split out of admin `api/client.ts`, which keeps the endpoint functions).
- `RequireAuth` takes `admin` (admin passes it; the client will not). `Login` takes `home`
  and `setupPath` (admin passes `/dashboard` and `/setup`; the client has no setup page).
- `materials.test.ts` moved to shared and now scans shared and every `apps/*/src` for stray
  `backdrop-filter`. `gen:api` moved to `@kow/shared` (root script updated).
- Stayed in admin, on purpose: `ProgressBar` (its look lives in `ListPage.css`),
  `prefs.ts` (refresh interval is admin; split it when the client needs theme prefs),
  `Login.test.tsx` (it drives admin's `AuthRoutes` and `Setup`), `useHideOnScroll`.
  The drawer-content rules stay in `ListPage.css`; the four admin drawers that need them
  now import it themselves.
- Gates: typecheck, lint clean; 20 + 7 files, 218 + 40 = 258 tests (same as baseline);
  build 284 modules. Built CSS has the same rules as the baseline plus one: `.kow-glass`
  (Glass was unused, so it was tree-shaken; the barrel now keeps it). JS +237 bytes.
- Checked in the browser: the sign-in page renders with the glass card, font and `.btn`
  at 375px and desktop width. The signed-in pages need moss and were not opened.

### 13. Client skeleton

- `apps/app`: Vite and React, hash router, `base: './'`, builds to `dist/app/`.
- Screens: sign-in (the shared `Login`), a signed-in empty Home that shows the user and
  a link to `/admin/` for admins, and a "no access" state. Nothing else yet.
- The "Admins only" gate moves into `apps/admin`'s entry; `RequireAuth` takes the
  `admin` option. A non-admin who opens `/admin/` still sees "Admins only".
- Done when: a regular user can sign in at `/app/` and is refused at `/admin/`, an
  admin can reach both, one `moss_session` cookie covers both, and tests cover these
  three cases.

**Result (2026-10-30, done, not committed).** Branch `workspaces`.

- `apps/app` (`@kow/app`): Vite 8 and React 19, hash router, `base: './'`, builds to
  `dist/app/`; dev port 5174 (`npm run dev:app` at the root). Files: `main.tsx`, `App.tsx`
  (`/login` is the shared `Login`; everything else sits behind `RequireAuth` without
  `admin`), `pages/Home.tsx`.
- Home shows the brand, the user's name, an `Admin` link (`../admin/`, shown only to
  admins) and Sign out, over a panel saying nothing is there yet. The "no access" state
  became this empty state: any signed-in user may enter the client, and what they can see
  is moss's call per library, so there is nothing to refuse yet.
- The admin gate was already in place from step 12 (`RequireAuth admin`).
- Tests (4, in `apps/app/src/App.test.tsx`): signed out lands on sign-in; a regular user
  reaches Home with no admin link; an admin gets the link; sign out returns to sign-in.
  The "refused at `/admin/`" case stays covered by admin's `Login.test.tsx`.
- Gates: typecheck, lint clean; tests 218 + 4 + 40 = 262; both apps build.
- Checked in the browser against a stub `/api/v1/auth/me`: Home fits at 375px and desktop.
  Not checked: one cookie across `/app/` and `/admin/` (needs moss serving both).

### 14. Boundary and build

- `@kow/app` does not list `@kow/admin` as a dependency and the reverse. Add an eslint
  `no-restricted-imports` rule that bans deep imports into `@kow/shared/src/*`.
- Prove it once: add a bad import in each direction, see typecheck or lint fail, remove
  it.
- Root `build` produces `dist/` with `app/` and `admin/` inside it. Check that
  `dist/app/` contains no admin code and that the player libraries (later) will only
  appear there.
- Add the moss request to `MOSS-REQUESTS.md`: mount `dist/app/` at `/app/` and
  `dist/admin/` at `/admin/`, redirect `/` to `/app/`, redirect `/app` and `/admin` to
  the slashed form so relative asset paths resolve.
- Done when: both bundles build from a clean checkout and the moss request is written.

**Result (2026-10-30, done, not committed).** Branch `workspaces`.

- Boundary: neither app lists the other, and shared lists neither (`package.json` graph,
  checked). `eslint.config.js` adds `no-restricted-imports`: each app may not import the
  other (by `@kow/...` or by path), no app may import a file under `@kow/shared` (only the
  barrel and `@kow/shared/styles.css`), and shared may not import an app.
- Proved with throwaway files: each of the five bad imports (cross-app by name and by relative
  path, deep shared import by name and by relative path, shared importing an app) failed
  lint with the rule's message; the files were removed and lint is clean.
- Clean root build: `dist/app/` and `dist/admin/`, each with `index.html`, `assets/` and
  `config.json`. `dist/app` has no admin code (no libraries, jobs or admin config calls, no
  Dashboard). The player libraries will arrive in `apps/app` only.
- moss request written as item 17 in `MOSS-REQUESTS.md` (mounts, redirects for `/`, `/app`
  and `/admin`, one cookie, caching). That file also holds earlier uncommitted edits of
  items 15 and 16, so it is not part of this commit.

### 15. Documents

- `AGENTS.md`: replace the line "Whether any viewing belongs in KOW is undecided, so do
  not add playback features without asking" (viewing is now in scope, see A1 and H),
  update the layout and the commands, point to the new `PLAN.md` phase, and add the
  "promote on second use" rule and the import boundary.
- `AUTH.md`: the "Admins only" rule belongs to the admin app; `KOW specifics` is
  rewritten for two apps sharing one auth package; the "share no auth code" line changes.
- `TOKENS.md`, `PAGES.md`, `MATERIALS.md`, `README.md`: fix paths.
- Done when: a fresh agent reading `AGENTS.md` finds the right folders and commands.

**Result (2026-10-30, done, not committed).** Branch `workspaces`.

- `AGENTS.md`: the "viewing is undecided" paragraph is replaced by the two-app description;
  layout, commands (root, `dev:app`, `gen:api` target), the boundary rules and the shared-component
  paths are rewritten for `apps/admin`, `apps/app` and `packages/shared`.
- `README.md`: overview, status, install, commands and layout.
- `AUTH.md`: one sign-in shared by both apps, the client versus admin gate, code locations,
  hash-route `next`, setup page admin-only.
- `MATERIALS.md`, `TOKENS.md`, `MOTION.md`, `PAGES.md`: paths moved to `packages/shared/src/...` and
  `apps/admin/...`; `PAGES.md` says it is the admin page recipe.
- Left alone: `MOSS-REQUESTS.md` (uncommitted edits of the user's, plus item 17) still has some `web/src`
  paths from before the move; `DISCUSSION.md` keeps history as written.

## Order and parallelism

10, 11, 12, 13, 14, 15 run in sequence. Steps 11 and 12 touch nearly every file, so
they are not split across workers. Give the whole phase to one `implementer` in its own
worktree (`worktree: true`), with a checkpoint commit after each step so a failed step
resets cleanly. The `scout` runs the gates after each step and reports a verdict; a
`reviewer` is spawned for step 14 because it changes build config.

Do not mix the uncommitted `MOSS-REQUESTS.md` change that is in the working tree today
into this work; commit or stash it first.

## Out of scope

The viewing screens (H4), the player and subtitles (H5), moss changes themselves,
Turborepo or Nx, a History API router, a shared package built or published on its own,
and changing how any admin page looks or behaves.

## Risks

- **Import rewrite is wide.** Mitigation: mechanical, one area per commit, gates after
  each, and the baseline from step 10.
- **Test and lint config does not carry over.** `vitest`, jsdom setup, the flat eslint
  config and TypeScript's project settings are per-package; settled in step 11 before
  anything is extracted.
- **Shared grows without a rule.** Mitigation: promote on second use, and review the
  export surface of `index.ts` in every extraction.
- **Admin look regresses unnoticed.** Tests do not catch layout (see `AGENTS.md`), so
  after steps 11 and 12 check the Libraries page in a browser at 390px and desktop width.

# Phase 4: one app, the admin portal as a lazy-loaded package

Status: decided 2026-11-01 and built (not committed). It changes the layout Phase 3 produced; Phase 3
above describes the two-app layout as it was built and is left as the record.

## Goal

KOW is one web app at `/app/`. The admin portal moves out of `apps/admin` into `packages/admin`
(`@kow/admin`, consumed as source like shared) and is mounted by the app at `admin/*`, so its URLs
are `/app/#/admin/...`. The app loads it with a dynamic `import()`, so a viewer never downloads it.

## Why

One dev server and one origin instead of two (ports, cross-links, a second `index.html` and
`config.json`), while keeping the admin code in a separate package and a separate chunk. The package
boundary is still one-way: the app may load admin lazily, admin never imports the app.

## What changed

- `apps/admin` became `packages/admin`; its `index.html`, `main.tsx`, `vite.config.ts` and
  `public/config.json` were removed. It exports `AdminRoutes` (`src/index.ts`).
- `apps/app/src/App.tsx` mounts `admin/*` with `lazy(() => import('@kow/admin'))`; sign-in is the app's
  `/login` for everyone, and Home links admins to `/admin`.
- Admin pages keep naming routes without the mount point; `packages/admin/src/router.tsx` wraps `Link`,
  `NavLink`, `Navigate`, `useNavigate` and `useLocation` to add and strip `/admin`.
- Admin CSS is scoped by `html[data-app="admin"]`, which `useAdminRoot` sets while the portal is
  mounted (the CSS scoping itself was done the same week).
- eslint: the app may not statically import `@kow/admin`; admin may not import the app.
- Root scripts: `dev` and `preview` run the app. `gen:docs` is still admin's.
- moss request 17 is now one mount at `/app/` and a redirect from `/admin` to `/app/#/admin/`.

## Not done

- A look at the pages in a browser at phone and desktop width after the move.
- Admin's Home button still goes to the admin dashboard; it should go to the app's Home once the client
  has more than an empty Home.
- The client does not apply KOW's saved preferences (`applyPrefs`) itself; admin does when it mounts.

## Subtitle spike: done 2026-10-30
Verdict in `spikes/subtitles/VERDICT.md`: JASSUB (ASS) and libpgs (PGS) both render in the
browser; burn-in stays as the fallback. Fonts and PGS fetching are the caveats.

## Player controls: revisit the glass design when the player work starts (H5)
A prototype of the player controls was built and a look chosen (2026-10-30). It lives
outside this repo in `../liquid-glass-player/` (open `picked.html`, `picked-mobile.html`,
`tuner.html`, `tuner-mobile.html`). When the player starts, revisit it before building
the controls, and decide whether to adopt it as is, rebuild it on the kow tokens, or change it.

What was chosen: the original liquid-glass-js buttons, one circular glass pane per control
floating over the video (never glass on glass), sampling the live playing video. Values:
tint 0.2, blur 4.2, edge 0.02 / 0.15, rim 0.05 / 0.8, centre warp 0.01 / 0.1, corner 0.02,
ripple 0.1, shadow 0.25. Mobile layout: back, play, forward in the middle of the picture;
speed, mute, captions and fullscreen under the progress bar.

Points to settle then:
- **The library needs patches.** html2canvas cannot draw `<video>`, so `container-live.js`
  feeds each video frame into the glass texture; the fullscreen case needed the texture to
  grow and the blur and refraction to scale with the player size.
- **Performance is undecided, and weak devices matter.** The prototype re-uploads a
  page-sized texture to the GPU for each of the 7 buttons on every video frame (about
  1.5GB/s windowed, about 4GB/s in fullscreen), and its shader does around 770 texture
  reads per pixel (a 13x13 blur plus a 660-sample gradient loop). Measured 2026-10-30 on an
  Apple M1 Pro only: 75 fps, no dropped frames, windowed and fullscreen. That machine is
  far stronger than the devices to support, so it proves nothing about phones, integrated
  GPUs or battery. GPU time could not be measured from the browser, and nothing was tested
  on a low-end device.
  Options to decide between when the player starts:
  1. Keep the shader look but cut the cost: upload only a small video frame, share one WebGL
     context for all buttons, drop the 660-sample loop and cut the blur taps.
  2. Use the kow CSS recipe (`backdrop-filter`) as the baseline everywhere, and add the lens
     only where the device can afford it (CSS and SVG displacement, Chromium only).
  Whichever is picked, measure it on a real low-end phone before adopting it.
- **Chromium and WebGL only**, no CSS fallback written yet. kow already needs a reduced
  transparency fallback (`--glass-fallback`) for its glass.
- **Fit with the kow material rules:** the buttons are nav-layer glass over content, which
  `DESIGN.md` allows, but their look comes from the library, not `--glass` and `--glass-blur`.
  Choose one and record it in `TOKENS.md` and `MATERIALS.md`.
- Not built yet: button size scaling on a phone, keyboard and focus styles, reduced
  transparency.

## Preferences: planned settings to store in moss

Requested from moss as section 25 of `MOSS-REQUESTS.md` (`appearance` and `playback` documents). Until
moss stores them, each setting keeps its value in `localStorage`, through the one helper per document.
Build the controls now; move the storage when moss lands.

- Appearance → Theme → Text: **Font** and **Text size** (`font`, `text_size`).
- Appearance → Layout → Home → Rows: **Continue watching** (`rows.continue_watching`).
- Appearance → Layout → Home → Collections: **Just added** and **Top rated** (`collections.just_added`,
  `collections.top_rated`).
- Appearance → Layout → Home → Style: **Hero banner** (`style.hero_banner`), **Row scrolling**
  (`style.row_scrolling`), **Row length** (`style.row_length`).
- Appearance → Layout → Title → Page: **Prefer title logos** (`title.prefer_logos`).

Not planned for KOW yet (requested from moss only): Playback → Audio → Preferred language and Remember
volume; Playback → Subtitles → Choosing (show subtitles, preferred language).

## Playback defaults from the user's settings (planned 2026-11-04)

Goal: the person sets a preferred audio language, a subtitle mode and a subtitle language once, and
every way of starting playback uses them. Opening a title page preselects those tracks. The Play
button on a poster opens the player with them, with no choice asked. A track picked by hand on the
title page or in the player wins for that one play.

Decided:

- Storage is moss's `user_preferences` table: one row per user and key, `value` a JSON document
  (`PRIMARY KEY (user_id, key)`). The settings live as fields inside the `playback` document
  (`MOSS-REQUESTS.md` section 25), not as one row per setting.
- Fields in `playback`: `audio.language` (an ISO 639 code, or `original`), `audio.remember_volume`,
  `subtitles.mode` (`off`, `foreign_only`, `always`), `subtitles.language` (a code, or `original`),
  `autoplay_next_episode` (boolean). `my_language` in the controls is resolved by KOW to a code when it
  saves; moss never sees it. A missing field falls through to the server default (section 12).
- Order of precedence when moss picks tracks: the playback request's own `preferences`, then the
  user's `playback` document, then the server default.
- `foreign_only` replaces the working name `smart`/`foreign_audio`: show subtitles only when the
  chosen audio is not in the subtitle language.
- Autoplay is read by the player (KOW), not by moss. It is a user setting so every client reads the
  same value.

Steps:

1. **Moss** (branch `feat/kow-requests-batch`, spec 0.28.0): playback start reads the signed-in user's
   `playback` document; `autoplay_next_episode` and the other fields are in the user settings registry;
   `smart` becomes `foreign_only`; a public server info endpoint. Done by a Haiku agent, 2026-11-04.
2. **Pin**: after the moss branch merges, `api/sync.sh` and `npm run gen:api`.
3. **Settings → Playback** (app): controls for the five fields, saved through `/me/preferences/playback`
   behind one helper (as `saveScheme` does), `localStorage` until the pin lands.
4. **Title page**: read the document, preselect the audio and subtitle track, and let the person
   change them for this play.
5. **Poster Play button**: start playback with no `preferences` in the request, so moss applies the
   user's document.
6. **Player**: on episode end, if `autoplay_next_episode` is on, ask for the next episode and start it
   (series progress and next episode: `MOSS-REQUESTS.md` section 22).
7. **Header and sign-in**: show the server name from the server info endpoint.

Checks: a user with `audio.language: ja` and `subtitles.mode: foreign_only` plays an English film
with English audio and no subtitles, and a Japanese film with Japanese audio and English subtitles.

## Task scheduler admin UI (moss 16.8)

- [ ] Finish and verify the scheduler admin UI: job priorities, progress and controls; failed-task
  inspection and retry; queue and live logs; library unprobed/failed files and automatic metadata;
  per-title refresh and scheduler settings. Implementation and automated checks are in progress in
  the task-scheduler kow worktree; review and integrate that work rather than starting it again.
- [ ] Once the moss scheduler API is committed and available, re-pin its spec following `api/PIN.md`,
  regenerate API types, and run the kow build, tests, lint and typecheck.
- [ ] Check the changed admin pages at desktop and 390px phone width in a browser, including the job,
  queue, task detail and library failure flows. Fix any layout or interaction problems found.

Dependency: the moss scheduler work must be available before the final API pin and end-to-end checks.
Scheduler performance tuning and the playback-aware governor are tracked separately in
https://github.com/kownip/moss/issues/2.

## Library page, shortcut pages and collections (planned 2026-11-13)

The library page (`#/library/:id`, `apps/app/src/libraries/LibraryPage.tsx`) is only for working against the library
itself: a header and the titles grid with sort, genre and collection filters, a Find box and an A-Z jump. It briefly
had tabs (Overview, Titles, Collections) and a Home-style hero; both were dropped (2026-11-13). Built; not yet checked
in a browser.

- [ ] **Shortcut pages are the mini home pages.** A user creates and customises their own ("Anime", "Asian dramas"):
  a hero, Continue watching and shelves, narrowed by the shortcut's filters. `HomeBody` in `home/HomePage.tsx`
  (with `embedded` and `hero` props) was extracted for this and is the starting point; nothing uses the embedded
  mode yet. Design what a user can customise (rows, hero on/off, filters) before building.
- [ ] **Continue watching per library or filter.** moss's `GET /api/v1/continue-watching` has only `limit`, so a
  shortcut page would filter Home's list on the client and only show what is among the ten most recent items overall. A `library_id` (and a filter) parameter in moss would make it exact; ask for it before the
  shortcut pages need it.
- [ ] **Collections will be server-wide or cluster-wide, not per library.** An admin-made collection can be shown as
  a row on Home. This needs moss task 14.4 (admin-curated collections; today's collection endpoints are read-only
  and provider-made, per library, movies only). Decide the audience and library model there first. Until then the
  library page's Collection filter lists provider collections and hides when there are none.
- [ ] The library page's genre menu lists only genres on the first 50 titles and its Find box searches only loaded
  titles, because moss has no genre list and the filtered list has no text search. Ask moss for both if they matter.
