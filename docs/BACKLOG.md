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

- **Scope of the library-root browser (KOW item 10, task 10.9): decided 2026-10-29.** `GET
  /api/v1/admin/fs?path=` browses the whole filesystem, with no allowlist. In
  Docker the container's mounts are the allowlist. The endpoint is loopback-only
  until auth exists. Revisit (for example `MOSS_MEDIA_ROOTS`) only if moss is
  exposed off-host without a container boundary.
