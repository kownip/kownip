# KOW

**K**ownip **O**perations **W**ebportal. A web app for managing the moss media
server and its server-side data (library, formats, metadata), in the style of
sonarr, radarr and seerr. It is for the person running the server. Playback
clients are planned as separate `nip-*` projects (**N**etwork **I**nterface for
**P**layback), though whether any viewing lives here is not yet decided.

## Status

Early. The scope is still being decided. The web client has an app shell, a typed moss
API client, and the Dashboard, Libraries (with library items), Jobs (with job detail),
Settings and API docs pages. Inspector, Policy, Acquisition, Users and Logs are
placeholders.

## Getting started

### Prerequisites

React, TypeScript and Vite with plain CSS. Node 22 and npm.

### Install

From `web/`: `npm install`.

### Build, test, run

<!-- Exact commands. These must match the ones in AGENTS.md. -->

- Build: `npm run build` (output in `web/dist/`)
- Test: `npm test`
- Run: `npm run dev`

All from `web/`. Lint is `npm run lint`; regenerate API types with `npm run gen:api`.

## Project layout

- `web/`: the KOW web client (React, TypeScript, Vite, plain CSS)
- `tokens/`: design tokens
- `api/`: the pinned moss OpenAPI spec
- `design/`: approved prototypes

## Contributing

Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/)
(`type(scope): subject`), checked by commitlint. See AGENTS.md for the allowed
types and the rules for worktrees and subagents.

## Agent notes

Coding agents working in this repo read [AGENTS.md](AGENTS.md). CLAUDE.md imports
it, so Claude Code picks up the same rules.
