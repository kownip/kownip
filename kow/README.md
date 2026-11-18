# KOW

**K**ownip **O**perations **W**ebportal. A web app for managing the moss media
server and its server-side data (library, formats, metadata), in the style of
sonarr, radarr and seerr. It is one web app served at `/app/`: the viewing screens
(browse, title detail, player) and, under `/app/#/admin/`, the admin portal for the
person running the server. The portal is its own package, loaded only when someone
opens an admin route.

## Status

Early. The admin portal has an app shell, a typed moss API client, and the Dashboard,
Libraries (with library items), Jobs (with job detail), Settings, Users and API docs pages.
Inspector, Policy, Acquisition and Logs are placeholders. The client has sign-in, Home, library and
title pages, search, preferences and the player. Open work: `TODO.md` and `docs/backlog.md`.

## Getting started

### Prerequisites

React, TypeScript and Vite with plain CSS. Node 22 and npm.

### Install

From the repo root: `npm install` (one install covers every workspace).

### Build, test, run

<!-- Exact commands. These must match the ones in AGENTS.md. -->

- Build: `npm run build` (output in `dist/app/`)
- Test: `npm test`
- Run: `npm run dev` (port 5174; the client is at `/`, the admin portal at `/#/admin`)

All from the repo root. Lint is `npm run lint`; regenerate API types with `npm run gen:api`.

## Project layout

- `apps/app/`: the web app, served at `/app/`; it mounts the admin portal at `/app/#/admin/`
- `packages/admin/`: the admin portal, loaded by the app as a separate chunk
- `packages/shared/`: components, tokens, styles and sign-in shared by the app and the portal
- `api/`: the pinned moss OpenAPI spec
- `design/`: approved prototypes

## Contributing

Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/)
(`type(scope): subject`), checked by commitlint. See AGENTS.md for the allowed
types and the rules for worktrees and subagents.

## Agent notes

Coding agents working in this repo read [AGENTS.md](AGENTS.md). CLAUDE.md imports
it, so Claude Code picks up the same rules.

### Playback transport

Supported non-Safari browsers, including Chrome and Firefox, use HLS.js through
Media Source Extensions. Safari and iOS browsers keep native HLS; browsers without HLS.js
support also use the native path. Codec capabilities sent to moss are probed
against the selected transport (MP4/MSE for HLS.js, native HLS otherwise).
Non-HLS demo clips play directly in the video element. Subtitle documents are
still drawn by Kow with the viewer's Preferences styles.
