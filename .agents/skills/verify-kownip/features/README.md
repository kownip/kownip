# kownip verification map

This folder is the maintained list of what kownip does for a user and what proves that it works. Read this index,
then use the feature file as the recipe. The map covers search, the Home layout on wide windows, the ultrawide layout, the settings pages at every width, the Segments tab, the Reduce motion preference, player seeking, the Player settings page, the player subtitle size, the player's quality names and PGS subtitles, the player's debug info, the acquisition switch, what the app hides while acquisition is off, reporting problems to the admin (issues), signing in a device with a code, a 4K film from Usenet on demand on a new server, films downloaded from Usenet into a library on a real server
(kn-dev), and the admin Insights page. Add other features with the same shape.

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

| Feature | File | Journey | Status |
|---|---|---|---|
| Keyboard focus ring only after an arrow key or Tab | [keyboard-ring.md](./keyboard-ring.md) | `keyboard-ring` | passes (2026-12-16, `launch --fresh`) |
| Search pane on Home | [search-pane.md](./search-pane.md) | `search-pane` | passes (2026-12-14, after a reindex of the copied search index: see its Preconditions) |
| Search page | [search-page.md](./search-page.md) | `search-page` | passes (2026-12-14) |
| A title no library has: the request card | [search-request.md](./search-request.md) | `search-request` | passes (2026-12-14) |
| System results for an admin | [search-admin.md](./search-admin.md) | `search-admin` | passes (2026-12-14) |
| Search at phone width | [search-phone.md](./search-phone.md) | `search-phone --phone` | passes (2026-12-14) |
| Home on wide windows: margins, hero under the bar, scale with the window | [home-layout.md](./home-layout.md) | `home-layout` | passes (2026-12-14) |
| Reduce motion: only fades, desktop and phone | [reduce-motion.md](./reduce-motion.md) | `reduce-motion`, and `reduce-motion --phone` | passes (2026-12-14) |
| Player seek interval and all seek methods | [player-seek.md](./player-seek.md) | `player-seek` | passes on desktop; `--phone` fails at `seek-mini` (2026-12-11 app bug, still on 2026-12-14) |
| Player settings: Video and Audio rows that work, and the player following them | [player-settings.md](./player-settings.md) | `player-settings` | passes, desktop and `--phone` (2026-12-14) |
| Player subtitle size against the picture when the window changes shape | [player-subtitle-size.md](./player-subtitle-size.md) | `player-subtitle-size` | passes (2026-12-14, after the format tags) |
| Player quality names (4K, Original tag) and PGS subtitles drawn in the browser | [player-quality-pgs.md](./player-quality-pgs.md) | `player-quality-pgs` | passes (2026-12-14) |
| Player debug info: the Other settings tab and the panel, desktop and phone | [player-debug-info.md](./player-debug-info.md) | `player-debug-info`, and `player-debug-info --phone`, after `launch --fresh` | passes (2026-12-14) |
| Settings pages at ultrawide, desktop and phone: layout, width, no errors | [settings-pages.md](./settings-pages.md) | `settings-pages` | passes (2026-12-14) |
| Ultrawide: Home and title heroes as the page backdrop, 2560x1080 and 3440x1440 | [ultrawide.md](./ultrawide.md) | `ultrawide`, `ultrawide --webkit`, then the Safari pass in the file | passes in Chrome and WebKit; Safari pass done by hand (2026-12-14) |
| Segments tab of the Library settings, desktop and phone | [segments.md](./segments.md) | `segments`, and `segments --phone`, after `launch --fresh` | passes (2026-12-14) |
| The acquisition switch (off, on, off) | [acquisition.md](./acquisition.md) | `acquisition`, after `launch --fresh` | fails at `acq-default` on the `usenet.layouts` app bug (2026-12-14, Gotchas); passes past it |
| Nothing of acquisition while it is off, desktop and phone | [acquisition-hidden.md](./acquisition-hidden.md) | `acquisition-hidden`, and Bombadil `fuzz acquisition-off`, after `launch --fresh` | fails at `/admin/jobs` and in the admin fuzz on the `usenet.layouts` app bug (2026-12-14, see acquisition.md); passes past it, viewer fuzz passes |
| Admin Insights: a play is recorded and every tab lays out at three widths | [admin-insights.md](./admin-insights.md) | `admin-insights`, after `launch --fresh` | passes (2026-12-14) |
| Admin: one user's page, every tab at four widths, edit, disable | [admin-user.md](./admin-user.md) | `admin-user`, after `launch --fresh` | passes (2026-12-15) |
| Admin Libraries cards: a running job in the header, read-only details, desktop and phone | [library-cards.md](./library-cards.md) | `library-cards`, and `library-cards --phone` | passes (2026-12-15) |
| Issues: report a problem with a title or a playback error, and the admin reads it | [issues.md](./issues.md) | `issues`, and `issues --phone`, after `launch --fresh` | passes, desktop and `--phone` (2026-12-14) |
| Device sign-in: approve a TV with a code in Preferences, desktop and phone | [device-sign-in.md](./device-sign-in.md) | `device-sign-in`, and `device-sign-in --phone`, after `launch --fresh` | passes, desktop and `--phone` (2026-12-15) |
| Restart prompt: a setting that needs a restart shows a prompt on every admin page; Restart now restarts moss in place | [restart-prompt.md](./restart-prompt.md) | `restart-prompt`, and `restart-prompt --phone`, after `launch --fresh` (a fresh launch for each drive) | passes, desktop and `--phone` (2026-12-15) |
| Home waits for a title's first metadata lookup, then fills in live | [home-waits-for-lookup.md](./home-waits-for-lookup.md) | `home-waits-for-lookup`, after `launch --fresh` | passes (2026-12-15) |
| A new server gets a 4K film on demand and plays it (Chrome, WebKit) | [watch-on-demand-4k.md](./watch-on-demand-4k.md) | `watch-on-demand-4k`, after `launch --usenet`; `VERIFY_BROWSER=webkit` for Safari's engine | passes in Chrome and WebKit (2026-12-14, after the HDR10 fix in Gotchas); Safari is checked by hand |
| A server downloads requested films from Usenet into a library: grab, check, download, import, counts, Insights, search, play | [download-movie-usenet.md](./download-movie-usenet.md) | `server/download.py` (`baseline`, `request`, `watch`, `verify`) and `server/play.mjs`, against kn-dev (not a `launch` run) | passes on kn-dev (2026-12-17): verify 25/25, play 12/12 |

## Known drift (found 2026-12-17, not yet re-driven)

Since `8340a2bc` (2026-12-15, title information modal) a search hit opens a details dialog instead of the title page;
the page is behind the dialog's Open link. These journeys click a hit and expect `#/title/` at once, so they likely fail
at that step until they click Open: `player-quality-pgs`, `player-seek`, `player-settings`, `player-subtitle-size`,
`reduce-motion`, `search-page`, `search-pane`, `ultrawide`, `watch-on-demand-4k`. Their statuses above predate the
change. Fix and re-drive them in the next `/pstack:maintain-verification-skill` pass (the working locator is in
download-movie-usenet.md, Gotchas).
