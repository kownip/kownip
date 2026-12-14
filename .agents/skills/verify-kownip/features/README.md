# kownip verification map

This folder is the maintained list of what kownip does for a user and what proves that it works. Read this index,
then use the feature file as the recipe. The map covers search, the settings pages at every width, the Reduce motion preference, player seeking, the Player settings page, the player subtitle size, the acquisition switch, what the app hides while acquisition is off, and a 4K film from Usenet on demand on a new server. Add other features with the
same shape.

## Baseline preconditions

These are for a run on a copy of the data. A run from `launch --fresh` or `launch --usenet` has its own data (SKILL.md, Launch).

- A run from `launch` that `doctor` reports as ready. Never drive the developer's own servers (8080, 5174, 4174).
- The copied data has the libraries `Anime`, `Documentaries` and `Silver Screen`, the series
  `Frieren: Beyond Journey's End` (in `Anime`) and the movie `The Biggest Little Farm: The Return` (in
  `Documentaries`). If `.data` changes and one of these is gone, the journey fails at the first step that needs it.
  Then choose a new title and change the journey and this list together. These names are for the search journeys:
  `reduce-motion` needs no title by name, only a Home hero with two titles and a shelf of posters.
- The viewer from `launch` can see every library. The admin is `admin`.
- The real TMDB key is in `~/.config/moss-tmdb-key` for online search.

## Driving conventions

- Start each journey from a fresh signed-in page (`drive` gives one). Use `open('admin')` for admin-only parts.
- kow uses the hash router: a route is after `#` (`/app/#/search?q=...`). Use `app(route)`.
- Prefer roles and accessible names. Each feature file names the handles that are not accessible.
- Wait for the element or the API answer, never for a fixed time. Search waits 180 ms after typing.

## Proof and failure reporting

- Each step saves its evidence with the sub-feature id as the label prefix.
- Record the run id, the journey and the viewport with the result.
- A step that cannot run (no TMDB key, no admin) is reported as not verified, with the reason. It is never
  reported as verified through another entry point.
- A journey that fails on an app bug stays failing. The bug goes in Gotchas with its date and cause.

## Feature entry contract

Each feature file starts with an H1 and one paragraph on what the user sees. Then four H2 sections in this order:
`Sub-features`, `How to get to it (user POV)`, `Driving it with verify-kownip` (starts with `Preconditions:`), and
`Gotchas`.

## Features

| Feature | File | Journey | Status (2026-12-09) |
|---|---|---|---|
| Search pane on Home | [search-pane.md](./search-pane.md) | `search-pane` | passes |
| Search page | [search-page.md](./search-page.md) | `search-page` | passes |
| A title no library has: the request card | [search-request.md](./search-request.md) | none yet | not driven |
| System results for an admin | [search-admin.md](./search-admin.md) | none yet | not driven |
| Search at phone width | [search-phone.md](./search-phone.md) | none yet | not driven |
| Reduce motion: only fades, desktop and phone | [reduce-motion.md](./reduce-motion.md) | `reduce-motion`, and `reduce-motion --phone` | passes (2026-12-11) |
| Player seek interval and all seek methods | [player-seek.md](./player-seek.md) | `player-seek` | passes on desktop; `--phone` fails at `seek-mini` (2026-12-11 app bug) |
| Player settings: Video and Audio rows that work, and the player following them | [player-settings.md](./player-settings.md) | `player-settings` | passes, desktop and `--phone` (2026-12-14) |
| Player subtitle size against the picture when the window changes shape | [player-subtitle-size.md](./player-subtitle-size.md) | `player-subtitle-size` | passes (2026-12-14) |
| Settings pages at ultrawide, desktop and phone: layout, width, no errors | [settings-pages.md](./settings-pages.md) | `settings-pages` | passes (2026-12-14) |
| The acquisition switch (off, on, off) | [acquisition.md](./acquisition.md) | `acquisition`, after `launch --fresh` | passes (2026-12-10) |
| Nothing of acquisition while it is off, desktop and phone | [acquisition-hidden.md](./acquisition-hidden.md) | `acquisition-hidden`, and Bombadil `fuzz acquisition-off`, after `launch --fresh` | passes (2026-12-11) |
| A new server gets a 4K film on demand and plays it (Chrome, WebKit) | [watch-on-demand-4k.md](./watch-on-demand-4k.md) | `watch-on-demand-4k`, after `launch --usenet`; `VERIFY_BROWSER=webkit` for Safari's engine | passes in Chrome and WebKit (2026-12-14, after the HDR10 fix in Gotchas); Safari is checked by hand |
