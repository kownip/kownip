# KOW

**K**ownip **O**perations **W**ebportal. A web app for managing the moss media
server and its server-side data (library, formats, metadata), in the style of
sonarr, radarr and seerr. It has two apps in one repo: the viewing client at
`/app/` (browse, title detail, player) and the admin portal at `/admin/` for the
person running the server.

## Status

Early. The admin portal has an app shell, a typed moss API client, and the Dashboard,
Libraries (with library items), Jobs (with job detail), Settings, Users and API docs pages.
Inspector, Policy, Acquisition and Logs are placeholders. The client has sign-in and an
empty Home; browse and the player are next (see PLAN.md, Phase 3).

## Getting started

### Prerequisites

React, TypeScript and Vite with plain CSS. Node 22 and npm.

### Install

From the repo root: `npm install` (one install covers every workspace).

### Build, test, run

<!-- Exact commands. These must match the ones in AGENTS.md. -->

- Build: `npm run build` (output in `dist/app/` and `dist/admin/`)
- Test: `npm test`
- Run: `npm run dev` (admin) or `npm run dev:app` (client)

All from the repo root. Lint is `npm run lint`; regenerate API types with `npm run gen:api`.

## Project layout

- `apps/admin/`: the admin portal, served at `/admin/`
- `apps/app/`: the viewing client, served at `/app/`
- `packages/shared/`: components, tokens, styles and sign-in shared by both apps
- `api/`: the pinned moss OpenAPI spec
- `design/`: approved prototypes

## Contributing

Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/)
(`type(scope): subject`), checked by commitlint. See AGENTS.md for the allowed
types and the rules for worktrees and subagents.

## Agent notes

Coding agents working in this repo read [AGENTS.md](AGENTS.md). CLAUDE.md imports
it, so Claude Code picks up the same rules.
