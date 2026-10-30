# Notes for agents working in this repo

Also read `../AGENTS.md` first: it holds the rules shared by all kownip projects (subagents, orchestrators, delegation, commits).

## Project overview

KOW (Kownip Operations Webportal) is the web front end for the moss media server. It has two
apps. The **client** (`/app/`) is where people watch: browse, title detail, player. The **admin
portal** (`/admin/`) manages the server and its data (library, formats, metadata, users), in the
style of sonarr, radarr and seerr, and is for the person running the server. Both are thin
clients of moss and share components, tokens and sign-in through `packages/shared`. Only the
admin portal exists beyond a skeleton today; the client has sign-in and an empty Home. See
README.md and PLAN.md (Phase 3).

## Layout

An npm workspace rooted here. Install and run from the repo root (Node 22, npm).

- `apps/admin/`: the admin portal, `@kow/admin` (React, TypeScript, Vite, plain CSS), served at
  `/admin/`, builds to `dist/admin/`. Everything admin-only lives here: pages, `DataTable`,
  `Toolbar`, `Pagination`, `Rows`, `PasswordDrawer`, the typed endpoint functions in
  `src/api/client.ts`. `public/config.json` is the runtime config (`apiBase`, default `""` for
  same origin).
- `apps/app/`: the viewing client, `@kow/app`, served at `/app/`, builds to `dist/app/`. Home
  is the landing screen. Browse, title detail and the player are built here, never in admin.
- `packages/shared/`: `@kow/shared`, consumed as source (no build step). `src/index.ts` is the
  only public surface. It holds the tokens (`src/tokens/`, `kow.css` and `themes/`), the
  material recipe (`src/materials/`), icons, fonts, base styles (`styles.css`, which apps
  import), the primitive components (`Surface`, `Panel`, `Drawer`, `Menu`, `Fields`, ...), the
  hooks, the sign-in pieces (`Login`, `RequireAuth`, `AuthCard`, `api/auth.tsx`) and the moss
  request base and generated `schema.d.ts`.
- `api/`: the pinned moss OpenAPI spec (`moss-openapi.yaml`, never edit, see `PIN.md`).
- `design/`: approved prototypes. The Inter font in `packages/shared/src/assets/fonts` is a
  copy of the one under `design/library-glass/fonts`.
- `dist/`: build output, not committed.

Both apps use the hash router and `base: './'`, so a route lives after the `#`
(`/app/#/title/123`, `/admin/#/jobs/7`) and moss serves each bundle as static files.

Boundaries, enforced by eslint (`no-restricted-imports`) and the package graph: an app never
imports the other app; an app imports shared only through `@kow/shared` (and
`@kow/shared/styles.css`), never a file under it; shared never imports an app. Put a component
in shared when a second app needs it, and until then keep it in the app that uses it.

## Build, test, run

Run all of these from the repo root (Node 22, npm; run `npm install` first). Each fans out to
every workspace that has the script; `-w @kow/admin` (or `@kow/app`, `@kow/shared`) picks one.

- Build: `npm run build` (`tsc -b && vite build` per app, output `dist/app/` and `dist/admin/`)
- Test: `npm test` (`vitest run`)
- Lint: `npm run lint`
- Typecheck: `npm run typecheck`
- Dev server: `npm run dev` (admin, port 5173); `npm run dev:app` (client, port 5174)
- Regenerate API types from the pinned spec: `npm run gen:api` (writes `packages/shared/src/api/schema.d.ts`)

TypeScript is held at 6.0.x and eslint at 9.x because typescript-eslint and
eslint-plugin-jsx-a11y do not yet support TypeScript 7 or eslint 10. The router is a
hash router and Vite `base` is `./`, so `dist/` works under any path.

## Git worktrees

Create worktrees under `~/.paseo/worktrees/`, not inside the repo and not as
sibling directories. Worktrees inside the repo show up as untracked files, and
`git add -A` would commit them.

If paseo offers `create_workspace`, prefer it over `git worktree add` by hand,
and check where it puts the worktree before relying on that location.

Do not edit paths in build files (such as `go.mod` replace directives or
relative `../` dependencies) to make a worktree resolve. If a worktree cannot
build because of a relative path, tell the user.

Untracked files such as local notes do not exist in a new worktree. Keep the
conventions that subagents need in their brief, or commit them.

### Closing a worktree

Close a worktree only once its task is done. A task is done when its branch has
been merged into the branch the Orchestrator is working in, or pushed to main,
whichever the task targets. Closing does not come earlier, so a worktree stays
open while its work is still being verified or reviewed.

1. Verify the change (see Noisy work in `../AGENTS.md`: verification runs in a subagent).
2. Commit the change, then merge the branch into the target branch. Push to main
   only when the project has a review process.
3. Archive the worktree's workspace with paseo's `archive_workspace`.
4. Archive the agent session that did the work with `archive_agent`.

Do not archive a worktree whose merge failed or whose verification did not pass.

## Project-specific rules

The Libraries page defines how KOW pages look and behave. Before building or changing a
page, read `PAGES.md` (the page recipe) and `TOKENS.md` (the design tokens and
components), and open `apps/admin/src/pages/Libraries.tsx` as the reference.

- Animation: read `MOTION.md` before writing any `transition`, `animation` or `@keyframes`.
  Timing functions and durations are the `--ease-*` and `--dur-*` tokens, never `ease`,
  `linear`, a raw `cubic-bezier()` or a raw ms value. Every new animation should feel smooth
  and slightly elastic; pick the curve from the table in `MOTION.md`. New curves are designed at
  easingwizard.com and added as tokens.
- Reuse the shared components in `packages/shared/src/components/` (`Menu`, `Panel`, `Surface`,
  `Drawer`, the icons in `packages/shared/src/icons/`) and, in admin, `apps/admin/src/components/`
  (`Toolbar`, `DataTable`). Do not write a one-off version of
  something that exists. If a page needs a variation, extend the shared component.
- Style with the tokens in `packages/shared/src/tokens/kow.css` only: no raw colours, radii or font sizes. A new
  value becomes a token, documented in `TOKENS.md`. A fill, blur, border or shadow on a surface
  is a material role (`MATERIALS.md`), never a rule in a component: `Glass` for chrome,
  `Surface` for content, or `data-material="<role>"` on a plain element.
- Page CSS styles the page's own content. A pattern that a second page will need (a toolbar,
  a pill, a table treatment) belongs in `components/` next to its component, not in a page
  file. Do not copy rules out of `Libraries.css`.
- Toolbars are icon-only, grouped by `ToolGroup` and divided by `ToolDivider`, in the order
  given in `PAGES.md`. Selection and bulk actions work as on Libraries.
- Every page works at phone width (390px) and desktop width. Check both in a browser before
  calling a page done; a passing test suite is not enough for layout.
- New icons live in `packages/shared/src/icons/`, one file per icon re-exported from `icons/index.ts` and drawn
  in the shared `Icon` frame: 20px viewBox, stroke 1.5, round caps and joins, no fill,
  drawn to match the neighbours.
- Keep `TOKENS.md` and `PAGES.md` current: when a page changes a shared pattern, update the
  doc in the same commit.

<!-- Conventions, things not to touch, gotchas, and decisions already made. -->
