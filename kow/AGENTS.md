# Notes for agents working in this repo

Also read `../AGENTS.md` first: it holds the rules shared by all kownip projects (subagents, orchestrators, delegation, commits).

## Project overview

KOW (Kownip Operations Webportal) is a web app for managing the moss media server
and its server-side data: library, formats and metadata, in the style of sonarr,
radarr and seerr. It is for the person running the server. Playback clients are
planned as separate `nip-*` projects. Whether any viewing belongs in KOW is
undecided, so do not add playback features without asking. See README.md.

## Layout

- `web/`: the KOW web client (React, TypeScript, Vite, plain CSS). `web/src/api/`
  holds the typed client and the generated `schema.d.ts`; `web/public/config.json`
  is the runtime config (`apiBase`, default `""` for same origin).
- `tokens/`: design tokens (`kow.css`), imported by `web/src/styles/index.css`.
- `api/`: the pinned moss OpenAPI spec (`moss-openapi.yaml`, never edit, see `PIN.md`).
- `design/`: approved prototypes. The Inter font in `web/src/assets/fonts` is a copy
  of the one under `design/library-glass/fonts`.

## Build, test, run

Run all of these from `web/` (Node 22, npm; run `npm install` first).

- Build: `npm run build` (`tsc -b && vite build`, output `web/dist/`)
- Test: `npm test` (`vitest run`)
- Lint: `npm run lint`
- Typecheck: `npm run typecheck`
- Dev server: `npm run dev`
- Regenerate API types from the pinned spec: `npm run gen:api`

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

<!-- Conventions, things not to touch, gotchas, and decisions already made. -->
