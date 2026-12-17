# Admin Insights

The admin's Insights page (`/admin/insights`) shows what people watched and how the server delivered it over a range:
Live (the open sessions; the page opens on it), Playback, Titles, Library, People, Devices, Bandwidth and Problems
tabs. moss writes one playback history row per
session (`playback_history`) and a daily record of peaks (`playback_daily`); the page reads
`GET /api/v1/admin/insights/<tab>`.

## Sub-features

- `ins-record` the viewer plays `Test Movie` (20 s) to the end in the player. Within one recorder pass (30 s) the
  admin API counts one completed movie play with at least 15 s of watch time, and `range.history_since` is set.
- `ins-live` the page opens with the Live tab selected (`GET /api/v1/admin/insights/live`).
- `ins-tabs` each tab at 2560x1080, 1440x900 and 390x844: no script error, no 4xx or 5xx from the insights API, no
  error panel, no sideways scroll, no tab left loading. At desktop width the Playback tab has a chart, Titles names
  `Test Movie`, and People names the viewer.

## How to get to it (user POV)

Admin: the side rail's Insights, under Dashboard (the More list on a phone). The tabs are under the header; the range,
library, user and time zone filters change every tab.

## Driving it with verify-kownip

Preconditions:

- A run from `launch --fresh`. A copy of `.data` from before the `playback_history` table was added has an older
  baseline, and moss refuses it (AGENTS.md, Migrations). `doctor` is all `ok`.
- The fresh run's `Test Movie` (20 s, library `Films`).

```sh
node --no-warnings $V launch --fresh
node --no-warnings $V drive admin-insights   # about 1 minute
```

- Each tab is shot as `ins-tabs.<device>.<tab>.png` with its `.aria.txt`; the seven API answers after the play are
  `ins-record.<tab>.json`; `ins-tabs.<device>.problems.json` lists what each width found.
- **Proof:** `PASS` in `steps.log`, `ins-record.playback.json` with `summary.plays` ≥ 1 and `summary.watch_ms` ≥ 15000,
  and every `problems.json` is `[]`.

## Gotchas

- 2026-12-14: the player reads the whole 20 s film in its first 100 ms, so the last media request is not the end of
  the session. moss also counts the player's progress saves as activity (`history::logic::measure`); before that the
  play counted 99 ms of watch time.
- A play shows within one recorder pass (30 s, `history::recorder::INTERVAL`): the pass measures open sessions too.
- `peak_streams` stays 0 until the daily record is written (about once a minute); the journey does not wait for it.
- The page area scrolls inside the shell, so a `fullPage` shot is the viewport height.
