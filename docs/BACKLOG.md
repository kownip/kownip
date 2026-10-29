# Backlog

Decisions that are still open, not scheduled work. Raised while building the
KOW admin requests (spec 0.6.0 to 0.13.0).

## API spec

- **License.** `info.license` is a placeholder (`Unlicensed (placeholder)`)
  because the license is undecided. Pick one, or decide the project is not
  free, then replace the placeholder in `api/openapi.yaml`.
- **Servers entry.** `servers` only lists `http://localhost:8080`. Add a real
  base URL, or document why there is none.
- **`/healthz` promise.** It is tagged `admin` and `ops` and needs no
  credentials today, but the spec does not promise it stays unauthenticated.
  Decide whether KOW and monitors may rely on that, and say so in the spec.
- **Minimum poll interval.** KOW polls the dashboard every 5 seconds. Decide
  the minimum interval moss expects and state it in the `getDashboard`
  description.

## Filesystem browsing

- **Scope of the library-root browser (KOW item 10, task 10.9).** `GET
  /api/v1/admin/fs?path=` lets KOW's Add library drawer pick a directory. Decide
  whether it may browse the whole filesystem or only directories under
  configured roots. On a localhost-only moss the difference is small (browsing is
  already equivalent to shell access), but an allowlist is the safer default
  before the portal can be reached from other machines. Decide the env var name
  and default if an allowlist wins.
