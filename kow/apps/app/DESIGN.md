# Viewing app design (draft)

Status: proposal for `apps/app` (served at `/app/`), nothing agreed. The root
`DESIGN.md` covers the admin; `TOKENS.md`, `MATERIALS.md` and `MOTION.md` apply to
both apps through `@kow/shared`. This file only says where the viewing app differs.

## Mood

kow admin is a dense operations tool. This is something you sit back and watch in.
Same tokens, type and motion, so the Admin link feels continuous, but:

- **Artwork leads.** Posters and backdrops are the content. Chrome recedes.
- **Fewer words, more space.** Looser spacing than admin, one primary action per
  screen (Play).
- **Glass stays on the navigation layer only** (header, menus, drawers, toasts).
  Posters, rows and detail text sit on quiet surfaces, never on glass.
- Dark first. Text over artwork always sits on a scrim that meets AA.

## Screens (first slice, in build order)

1. **Sign-in** (exists, shared `Login`).
2. **Home**: continue watching, then recently added per library the user can see.
3. **Library grid**: poster cards, cursor paging, per-library search (`q`).
4. **Title detail**: movie (backdrop, facts, files, Play) and series (seasons,
   episode list, next up).
5. **Player** (separate phase, after the subtitle spike verdict).
6. **Account**: change password, sign out.

Layouts: desktop and tablet first. Every page must also work at 390px: grids drop
columns, the detail backdrop becomes a banner, nothing is hover-only.

## What the API gives, and what it does not

Truthful screens only. From the OpenAPI contract:

| Screen element | Source | Gap |
| --- | --- | --- |
| Poster grid | `GET /libraries/{id}/titles` (`poster_url`, `title`, `year`, `genres`, `playable`, `added_at`) | Sort and genre/year filter beyond `q` are unconfirmed; ask moss before designing filter UI. |
| Home rails | `GET /continue-watching`, `GET /libraries`, titles per library | `ContinueItem` has no `poster_url`; Home needs it or a second lookup. No cross-library "recently added" call. |
| Global search | none yet (`MOSS-REQUESTS.md` item 16) | Per-library `q` only. Search lives inside a library until moss adds it. |
| Collections | `Movie.collection_name` only (a string, no id, no members) | Needs moss (`MOSS-REQUESTS.md` item 18). Mock-ups show it; the build waits. |
| Movie detail | `GET /movies/{id}`: overview, tagline, genres, runtime, content rating, ratings, `files` | No cast or crew. Do not draw them. |
| Series detail | `GET /series/{id}` with `seasons`, `GET /series/{id}/episodes` (every season and episode, owned or listed by the guide, with `availability`) | No per-episode watched state in the list; use `Progress` once wired. |
| Resume | `PlaybackResponse.resume_position_ms`, `next_episode` | Fine for Player and "Continue" labels. |

## States

Every screen defines loading (skeletons shaped like the content), empty, error,
and unreachable. Specific cases:

- User with no libraries: an explicit empty state saying an admin grants access.
- Title with `playable: false` or no files: poster dimmed, Play disabled, reason shown.
- Missing artwork (`match_status` unmatched): a typographic placeholder with the
  title, never a stock image. Home shows such a title only once its metadata lookup
  has ended without a match (`looked_up`, see `kow/docs/decisions.md`).
- Expired session: handled by the shared 401 handler, then sign-in with `next`.

## Components

Reuse from `@kow/shared`: `PosterGrid`, `Tile`, `Skeleton`, `Surface`, `Tabs`, `Drawer`,
`Menu`, `Toast`. App-only (stay in `apps/app`): header with library switcher,
rail (horizontal scroller), detail hero, episode row, resume bar.

## Decisions (user, 2026-10-30)

- **Navigation: a floating side rail on the left of the page**, not a full-height sidebar.
  Same idea as the Settings tabs in admin, turned vertical: a glass capsule that holds
  Home, one entry per library, Search and Account, and sits inside the page margin, so
  artwork can run under and past it. Below 768px it becomes the bottom tab bar.
- **Title detail: a backdrop hero with text over a scrim**, in the manner of Netflix and
  Plex: full-bleed backdrop, title, facts, Play and resume, overview, then rows below.
- **Collections are rows.** A collection ("Top rated shows", "Orchard Cycle") is one
  full-width, horizontally scrolling row of posters with its name and See all, on Home
  (one row per collection, after continue watching) and at the top of a library. On a
  movie's detail the same row shows the other members. Collections can hold movies and
  series. Needs moss: `MOSS-REQUESTS.md` item 18.

## Open

- Ask moss for: sort and filter on titles, `poster_url` on continue-watching, a
  recently-added feed. None blocks the first slice.

## Process

This file, then mock-ups under `design/app/` (Home, library grid, movie detail,
series detail, empty states; desktop and 390px; flat and glass chrome as in admin),
using fixtures shaped like the API, then pick one variant, then build.
