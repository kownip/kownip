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

## Per-user preferences and subtitle styling

Built 2026-11-03 (plan item 15.1, spec 0.26.0): `GET`/`PUT`/`DELETE /api/v1/me/preferences/{key}`, one JSON
document per user and key, migration 0007. The only key is `subtitle-style`. moss checks the key, an 8 KiB limit
and a whole-number `version` of at least 1, and does not read inside the document. Plan and rationale:
`docs/subtitle-styling.md`; request text: `kow/MOSS-REQUESTS.md` section 19.

Not built yet, parked here (the first two were deferred by the user on 2026-11-03):

- **Override Embedded Styling (request 19, `override_embedded`).** Whether an ASS or SSA track is drawn in the
  user's style or its own. Today moss already hands the client the original `.ass` (`subtitle.format: ass`), so
  "the file's own look" works client-side with a libass renderer. To check: that a WebVTT rendition is still
  offered when the `.ass` reference is, so "your style" has something to draw. The field lives inside the
  `subtitle-style` document, so moss needs no change to store it.
- **Burn-in with the user's style (request 19 items 3 and 5).** `subtitle_burn_in` (`never`, `when_needed`,
  `always`) and burning a text track into the picture with libass, styled from the spec (ASS style fields; list
  what libass cannot match). Burn-in covers only PGS and VobSub today (`burn_subtitle`, `burn_in` in the transcode
  capabilities). Needs: vod to burn text tracks through libass with the curated fonts available to FFmpeg
  (`fontsdir`); a startup check that FFmpeg has libass; the capability report below; and a decision on whether
  burn-in counts toward `MOSS_TRANSCODE_MAX_STREAMS`.
- **Capability report (request 19 item 4).** A way for a client to say which style fields it can draw, so moss
  can decide when "when needed" burns in. Decide whether the per-request `burn_subtitle` stays as the override.
- **Per-device override (request 19 item 2).** A style for one device on top of the account default. Needs a
  stable `device_id`: how it is issued, and whether a user can list and delete their devices.
- **Stored Choosing preferences.** Saved `subtitle_mode` and `subtitle_languages` per user, applied when a
  playback request leaves them out, plus a "foreign audio" mode. Relates to the server defaults in request 12.
- **One more decision.** Whether a user's value should beat the server default or the other way round.
- **Several saved styles per user (decided 2026-11-03).** Kept inside the one `subtitle-style` document (a list of
  styles plus the active id, within the 8 KiB limit), so moss needs no change. A real collection
  (`/me/subtitle-styles/{id}`: its own table, list and per-style endpoints, cap, client-chosen ids) was costed as
  about the size of the preferences store and parked. Revisit if two devices overwriting each other's saves becomes a
  problem, or when styles need to be listed or edited on their own.
- **Shared presets (idea, 2026-11-03).** A user publishes a style they made so other users on the server can
  install it. This needs storage that is not per user (author, name, description, the style, published time), a
  browse endpoint, publish and unpublish, and admin removal. A shared style should only name fonts from the
  curated set and use plain values, so moss can validate more of it than it does for a private document.
  Cheaper first step with no moss change: export a style as a text code and import one from a code.
