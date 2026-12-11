# KOW spec (draft)

Status: draft. Everything here is a proposal until the user confirms it. Items
marked **open** are undecided.

## Purpose

KOW (Kownip Operations Webportal) is the admin interface for the moss media
server. It is for the people who run the server. It lets them configure how
moss behaves, and inspect and debug what moss is doing.

## Principles

1. **KOW has no server logic.** It is a front end over the moss admin API.
   Request processing, auth, download clients, metadata matching and
   aggregation all live in moss or a service beside it.
2. **KOW edits policy, it does not process work.** For example, KOW sets how a
   request is handled. It does not handle requests itself.
3. **Features go through the contract.** A feature may start from the UI, but
   its endpoint must be written into the API spec and mocked before KOW builds
   against it. Do not invent data shapes in KOW.
4. **Not a viewing client.** Playback is limited to admin tools (see Media
   inspector). Watching content happens in `nip-*` clients.
5. **Debug tools are opt-in.** Most operators will never need them.

## Audiences

| Audience | Uses | Where |
|---|---|---|
| Server admin | Configure, inspect, debug the server | KOW |
| Viewer / requester | Browse, request, watch | `nip-*` clients |
| Contributor | Developer diagnostics | KOW, opt-in |

## Relationship to other projects

- **moss** is the engine. It owns all logic, state and auth. KOW calls its
  admin API.
- **nip-\*** are playback clients (`nip-web`, `nip-appletv`, `nip-roku`). They
  call the user API: browse, discover, submit requests, stream. KOW sets the
  policy that decides what happens to a submitted request.
- **KOW links to `nip-web`** when an admin wants to watch content.
- The admin API and the user API are separate surfaces with separate
  authorization. A `nip` user token must never reach an admin endpoint.

## Feature areas

Each area is a candidate. Each needs an API contract before it is built.

### Request policy

How requests are processed. Whether a request is allowed, per user or role.
Which release is chosen: codec, quality, version, source. Approval rules.

### Acquisition configuration

Quality profiles, indexers and sources, and download protocols and clients
(what moss uses to fetch content). Modeled on the settings of sonarr and radarr.

### Library and metadata

Library roots and scanning. Format and version management. Metadata sources
(TMDB, TVDB, others) and how items are matched. Metadata scrubbing and
correction when matches are wrong.

### Users and auth

Manage users, roles and permissions. KOW is the UI. Moss owns the
authentication itself.

### Dashboard

Server status and metrics aggregated from several sources: library stats,
downloads, transcodes, health. Aggregation happens in moss, which exposes one
dashboard endpoint. KOW only renders it.

### Media inspector

Always available to admins. Shows detailed information about one video file:
container, streams, codecs, bitrate, subtitles, matched metadata. Includes a
debug playback tool for checking a file. This is a preview aimed at admins, not a
viewing experience.

### Developer tools

Opt-in, aimed at contributors. May draw on `moss-debug-client` and
`vod-debug-player`. Hidden unless enabled. **open**: how it is enabled (build
flag, config setting, role).

## Out of scope

- A full watch client: browse-as-viewer, resume, watchlists, profiles.
- Any logic that belongs in moss.
- Direct access to download clients, metadata services or the database from the
  browser.

## Workflow

1. Find a feature wanted on a KOW screen.
2. Write the endpoint (request and response shapes) into the API spec.
3. Build the screen against a mock of that endpoint.
4. Implement the endpoint in moss, then replace the mock.

## Open questions

- Where does the acquisition engine live: inside moss, or a service beside it?
  This decides what the admin API fronts.
- Where does the admin API spec live (moss repo, or its own), and in what format
  (OpenAPI or other)?
- Stack for KOW: decided, React, TypeScript and Vite with plain CSS (see F3 in
  `DISCUSSION.md`).
- Does KOW need to run without JavaScript tooling at deploy time, such as a
  static bundle served by moss, or can it be its own server?
- Licensing of anything ported from the starr projects. Verify before copying.
- Whether Developer tools live in KOW or in a separate contributor-only build.
