# A server downloads requested films from Usenet into a library

An admin requests films that no library has. moss searches the indexers, grabs one release per film, and the
built-in Usenet engine downloads it in download mode (`on_demand: false`): it checks every article first
(`verify: full`), writes only the playable files, and the import moves them into the library folder under the naming
scheme. The request becomes available, the library counts and Insights grow by the films, they can be found and
played by a viewer, and nothing is left behind (no queue entry, no partial file, no job folder).

This feature runs against a real server, not a private `launch`: by default **kn-dev**
(`https://kn-dev.kownip.com`, CT 220 on roku, `kownip/.agents/notes/test-host-kn-dev.md`), with the tools in
`server/`. It uses the real indexers and the real Usenet account and downloads whole films.

## Sub-features

- `dl-request` a film from online search is requested into the library (`POST /api/v1/requests`): an admin's request
  is `wanted` at once, approved by that admin, with `search` on.
- `dl-duplicate` a second request for a film whose request is still open answers 409 `request_exists` and makes no
  second grab.
- `dl-grab` within seconds each request is `grabbed`: one grab per request, `protocol: usenet`, a quality the
  library's profile allows (`GET /api/v1/admin/grabs`).
- `dl-check` the queue shows `checking` / "Checking articles" with `step_percent`, then `downloading` with
  `remaining_bytes` falling (`GET /api/v1/admin/download-queue`, the admin Download page).
- `dl-cap` the server never holds more Usenet sockets than its client's `connections` (counted in the container's
  network namespace on the host).
- `dl-import` each grab reaches `imported` ("imported 1 file(s)") and its request `available`; the queue and the
  blocklist are empty.
- `dl-files` the library folder has one file per film, `<Title> (<Year>)/<Title> (<Year>) <Quality Full>.mkv`
  (`GET /api/v1/admin/naming`), owned by the server's user; no `*.kownip-partial`; the engine's job folder is gone
  (`remove_completed`). `ffprobe` finds video and audio and a duration that matches the film.
- `dl-library` `GET /api/v1/libraries` counts the films and files (`unprobed` 0, `unmatched` 0); `size_bytes`
  equals the files on disk. It is smaller than the grab sizes: PAR2 files and archive overhead are never downloaded.
- `dl-history` each film's history (`GET /api/v1/admin/movies/<id>/history`) has `grabbed` and `imported`, and no
  `download_failed`. `imported` is written by the library scan after the import, so it can lag by a few seconds.
- `dl-indexers` the indexers' `grabs_used` goes up by the number of grabs and `queries_used` goes up.
- `dl-insights` Admin › Insights › Library `added.movies` goes up by the number of films, and `added.bytes` by the
  library size. Insights has no download, grab or byte-rate figures (moss records none).
- `dl-dashboard` Admin › Dashboard `library_counts` matches the library.
- `dl-search` each film is a library hit in `GET /api/v1/search?q=<title>`, for the admin and for a viewer granted the
  library.
- `dl-play` a viewer granted the library sees the films in it, opens each from search (hit → details dialog →
  Open), presses Play, and the picture moves; a seek to the middle plays on. Admin › Playback then has the viewer's
  rows for each film.

## How to get to it (user POV)

- Admin: Library settings → add a movie library on a writable folder, set its quality profile. Search for a film,
  open its card under "Not in your library", Request…, Request. Watch Admin › Download, then Admin › Download ›
  History, Requests, Libraries, Insights.
- Viewer: Browse libraries → the library; or Search → the film → Open → Play.

## Driving it with verify-kownip

Preconditions:

- The server runs the image under test and answers at `KOWNIP_URL`. Its admin is the seed admin
  (`VERIFY_SEED_DIR/users.json`; on kn-dev the five seed users exist).
- A built-in Usenet client (`kind: usenet`) with `on_demand: false`, `verify: full`, and `connections` inside this
  host's budget: Newshosting allows 100 connections over every client, starr's nzbdav holds 50, and the rest is split
  between the developer's moss and kn-dev (25 each since 2026-12-17). Count them before you start.
- An empty movie library named `VERIFY_LIBRARY` (default `Movies`) whose root the server can write, with a quality
  profile that does not upgrade (kn-dev: `/mnt/chubby/movies` on the NAS, profile `HD - 720p/1080p`). The checks of
  Insights bytes and library size assume the library was empty at the baseline.
- Room for the downloads where the engine writes: `<data_dir>/usenet/<category>/<release>/` (not configurable;
  `completed_folder` is for blackhole clients only). On kn-dev `/config/usenet` is a symlink to
  `/mnt/chubby/movies/.kownip-usenet` (the scanner skips dot folders), so a 20 GB film does not fill the 24 GB data
  disk and the import is a hardlink on the same mount.
- The viewer (`VERIFY_VIEWER`, default `family`) is granted the library (`PUT /api/v1/admin/users/<id>/libraries`): a
  new library is granted to nobody.
- `ssh` to the container's host (`VERIFY_SSH`) for the socket, disk and file checks; `npm install` in `kow/` and
  Google Chrome for `play.mjs`.

```sh
D=.agents/skills/verify-kownip/server
python3 -I $D/download.py baseline
python3 -I $D/download.py request "shawshank redemption" "schindlers list" "12 angry men"
python3 -I $D/download.py watch      # until every request is available; logs sockets against VERIFY_USENET_CAP
python3 -I $D/download.py verify     # dl-grab .. dl-search, one PASS/FAIL line each
node $D/play.mjs "12 Angry Men" "The Shawshank Redemption" "Schindler's List"   # dl-search (viewer), dl-play
```

`dl-duplicate`: while a request is still `grabbed`, `POST /api/v1/requests` with the same `metadata_id` and library
must answer 409 `request_exists`.

Proof: the evidence folder (`VERIFY_EVIDENCE`, default `kow/e2e/.state/verify-kownip/evidence/server-download-<date>`)
holds `00-baseline/`, `01-request/`, `watch.log`, `10-verify/` (every API answer, `filesystem.txt`, `ffprobe.txt`,
`checks.json`) and `11-play/` (screenshots, ARIA snapshots, playback answers, video facts, `checks.json`).

## Gotchas

- 2026-12-17 on kn-dev (`sha-dc2fc41`): three films (12 Angry Men 7.1 GB, The Shawshank Redemption 10.5 GB,
  Schindler's List 18.2 GB, all `bluray-1080p` x265) went from request to `available` in 2 to 12 minutes at about
  100 MB/s with 25 connections (peak 25). `verify` 25/25, `play.mjs` 12/12. Evidence:
  `kow/e2e/.state/verify-kownip/evidence/server-download-2026-12-17/` and `kownip/.agents/reports/kn-dev-usenet-2026-12-17/`.
- `repair: on` does nothing in download mode: PAR2 repair is only used by health checks of on-demand files, and a
  download with missing articles fails and is blocklisted (then searched again when `redownload_failed`).
- Compressed or encrypted archives are refused and blocklisted; only stored (store-mode) archive members are read.
- The admin Download page shows no download rate or time left for the built-in engine (it reports neither): TODO DR.
- Since `8340a2bc` (2026-12-15) a search hit opens a details dialog; the title page is behind its Open link
  (`getByRole('dialog').getByRole('link', { name: 'Open' })`). The search must also be scoped to the "In your
  library" region: the online results load first, and a click on them opens a request card.
- `page.waitForURL` waits for a load event that a hash route never fires: poll `page.url()` or use
  `expect(page).toHaveURL`.
- A Usenet socket count taken in the CT (or any Docker host) without `nsenter` into the container's network
  namespace reads 0.
- Admin › History is the Playback history (plays), not import history; imports are in Admin › Download › History.
