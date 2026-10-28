# Work spec for moss: dashboard and libraries

Status: draft, for the moss side. Written against the pinned spec
(`api/moss-openapi.yaml`, `info.version` 0.2.0, see `api/PIN.md`). Nothing here is
built. KOW shows mock data for every item until it lands (`/libraries?mock`, see
step 8 in `PLAN.md`). Reasons and the longer list are in `API.md`, "Requests to
moss".

Rules for all of it: additive changes only, so the current KOW dashboard and
Libraries page keep working. New fields are optional until moss can always fill
them. Update `info.version`, keep the spec test (spec against registered routes)
green, and tell KOW to refresh the pin.

## 1. Per-library counts and size

What KOW needs: the Libraries table shows, per library, how much is in it.

Add an optional `counts` object to `Library` (so `listLibraries`, `getLibrary` and
the dashboard `libraries` items all carry it), and `size_bytes`:

```yaml
counts:
  items: integer        # movies libraries
  series: integer       # shows libraries
  seasons: integer      # shows libraries
  episodes: integer     # shows libraries
  files: integer
  not_probed: integer   # files with no probe result yet
  unmatched: integer    # items with no metadata match
size_bytes: integer     # total bytes of the library's files
```

- Fields that do not apply to a kind are omitted.
- The store has no count queries today; they need adding. Counts and size may be
  cached and refreshed at the end of a scan, but say so in the description.
- Why: "is my library there" is the first thing an admin checks. Size is on the
  backlog in `BACKLOG.md` ("Library size from moss").

## 2. A queued job state

Add `queued` to `Job.state` (today: running, succeeded, failed, canceled).

- A scan or refresh that has been accepted but is waiting for a free runner is
  `queued`. `started_at` is required today; for a queued job make it optional, or
  add `created_at` and keep `started_at` for when it began running.
- `scanLibrary` and the metadata refresh return the queued job, so the caller can
  show it at once.
- Why: with several libraries, "Scan all" must not look like nothing happened.

## 3. Progress as x of y for every phase

Today `ScanProgress` is `{phase, found, to_probe, probed}` with phases walking,
indexing, probing and cleaning. There is no total while files are being walked.

- Say for each phase what the total is, or add `phase_done` and `phase_total`
  (both optional) to `ScanProgress` and `MetadataProgress`.
- While walking, the total is unknown; omit `phase_total`. KOW then shows
  "Walking files · N found" with no bar. Say that in the description.
- Why: the Progress column shows "x of y" and a bar. Without a total KOW would be
  guessing.

## 4. Library writes KOW will call

The spec already has `LibraryCreate` and `LibraryPatch`. Confirm the intended
scope:

- `LibraryPatch` takes only `name` and `scan_interval_s`. The KOW edit form also
  shows kind and root path. Either allow them in the patch, or KOW makes them
  read-only on an existing library. Tell us which.
- Remove: say what deleting a library does to its items and jobs. The KOW
  confirmation says "files on disk stay where they are"; confirm that is true.
- Scan and refresh: return the created job (see 2) and reject a second request
  for a library that already has an active job of the same kind, with an
  `error.code` KOW can branch on.

## 5. Dashboard (`GET /api/v1/admin/dashboard`)

It exists (see `getDashboard` in the pinned spec). Changes:

- `libraries` items pick up 1 and 2 through the shared `Library` schema, with no
  other change.
- Add `jobs.queued` (integer) beside `jobs.running`.
- Add optional sections, each listed in `unavailable` when it cannot be built:
  - `server`: `version`, `spec_version`, `started_at` (so the screen can say
    history was cleared on restart, since jobs and activity are in memory).
  - `resources`: process memory, data directory free and total bytes, and
    whether each library root is readable. Say if CPU is not available.
  - `metadata_providers[]`: `name`, `configured`, `last_success_at`, `last_error`.
  - `streams`: `active` count and a list of open playback sessions, or a
    statement that moss cannot know.
- Widen `unavailable` from `enum: [libraries]` to the new section names.
- Cap `ScanResult.failed` (say 100) and add `failed_total`, so a bad scan of a
  big library cannot make the response large.
- Say the minimum poll interval moss expects; KOW polls every 5 seconds.

## 6. Spec fixes

- `ActivityEvent.time`: declare `format: date-time` if it is RFC 3339.
- `/healthz` is tagged `admin` and `ops`: say whether `ops` is a surface and
  whether KOW may rely on `/healthz` staying unauthenticated.
- Add `license` and a non-localhost `servers` entry, or document why not.
- Persist jobs across restarts, or expose `started_at` of moss (5) so the client
  can tell.
- A scan that finishes with every file failed reports `succeeded`. Say whether
  that is intended; KOW currently shows failed files from the result.

## 7. Library settings (not requested yet)

The settings drawer in the mock lists ten invented settings, all marked "Not
supported by moss yet": default scan interval, scan on startup, periodic
metadata refresh, metadata language, probe concurrency, image cache size, delete
missing files after, unmatched items, notify on failed files, specials under
seasons. They are placeholders to discuss, not a request. Which of them moss
should own, and the endpoint shape (for example `GET` and `PATCH
/api/v1/admin/settings`), is open.

## Order

1 and 3 unblock the real Libraries table. 2 and 4 unblock the write actions.
5 can follow in any order. 7 waits for a decision on which settings are real.
