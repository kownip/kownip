# The acquisition switch

kownip can find and download new media, or only serve the libraries it has. One switch, "Find and Download Media",
chooses. It is off on a fresh install and applies after a restart. While it is off, the server does not build the
acquisition code, its routes answer 404, and the app shows no page, button, menu item or status for it. A title or an episode that the server
does not have is not shown either.

## Sub-features

- `acq-default` a fresh install has acquisition off, and browsing and playback work.
- `acq-on` the switch saves, says `Restart needed`, changes nothing until the restart, and then everything shows.
- `acq-upgrade` with a download client and no choice made, the next start turns acquisition on and stores that choice.
- `acq-off` the switch turns it off, also with a download client saved, and it stays off at the next start.
- `acq-kept` turned on again, the download client is still there.

## How to get to it (user POV)

- As an admin: System, Settings, General, section `Acquisition`. Then restart kownip.
- The start-up variable `KOWNIP_ACQUISITION_ENABLED`.

## Driving it with verify-kownip

Preconditions:

- A run from `launch --fresh`. On a copy of the data the journey stops at once: a copy has acquisition on.
- `doctor` is all `ok`. Its download client line says `acquisition is off`.

Run `node --no-warnings $V drive acquisition`. It takes about 2 minutes and restarts moss six times. It opens the
desktop and phone pages itself, so it needs no `--phone`. It does the checks below in the states `acq-default` (off),
`acq-on` (on) and `acq-off` (off, with a client saved):

- **Server.** `GET /api/v1/server` gives the state. Twelve acquisition routes answer 404 (off) or 200 (on). The
  library routes answer 200. Online search is one of the routes that are off. The schedules of downloads, requests, Usenet and wanted titles exist only when on
  (`<id>.server.json`).
- **Admin portal.** `Requests`, `Releases` and `Download` are in the navigation only when on. Their addresses show
  `Not found` when off.
- **Title.** The menu of a movie and of a series has the search and monitoring items only when on. `Edit` has
  `Monitored` and `Quality profile` only when on, and the folder always.
- **Search.** For a viewer, and for an admin on a phone: when on, search lists titles that no library holds, and the card
  of one has a Request button. When off, it lists none, also the ones it found while on, and does not search online.
- **Episodes.** The page of Breaking Bad lists the episodes the server does not have only when on.
- **Playback.** The movie plays in both states.
- **Phone.** `More`, `System` lists the three pages only when on.
- **No calls.** While off, the app sends no request to an acquisition route or to online search (`<id>.asked.json` is empty).
- **Proof.** `acq-default.nav.png`, `acq-on.saved.png`, `acq-on.nav.png`, `acq-off.nav.png`, the `search`, `episodes`,
  `menu` and `edit` screenshots, the JSON files, and `PASS` in `steps.log`.

Not in the journey: the start-up variable, an upgrade of a database that an older moss wrote, on-demand Usenet and
torrent files, and open network connections. `src/app/acquisition_tests.rs` and `src/server/app_tests_acquisition.rs`
cover parts of the server side.

## Gotchas

- Passing runs end as they began (off). A failed run can leave acquisition on or a client saved. The next drive then
  stops at its first line: `stop`, then `launch --fresh`.
- The download client that the journey adds is at a closed local port. It reaches no account.
- The sections of Settings have no ARIA name. The journey finds `Acquisition` by its heading.
- The switch's accessible name is its state (`On` or `Off`), not the setting's name.
- The online titles and their missing posters come from `tmdb-stub`, not from TMDB.
- **App bug (2026-12-14), open.** moss registers the `usenet.layouts` schedule ("Usenet post list cleanup") also
  while acquisition is off (`src/app/upkeep.rs`, `register` and the schedule list; from `226c3130`). `acq-default` fails at
  `acquisition schedules`. Until it is fixed, the journey fails there.
