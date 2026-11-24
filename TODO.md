# TODO

The queue of work that needs doing, in the order to take it. When an item is
done, verified (its gate passes), committed and merged, **delete it from this
file**. Nothing here is history; `git log` is. Not-yet-important work lives in
`docs/backlog.md`. An item needs its gate written before it starts.

- [ ] **Fix the server-info tests broken by the passkeys switch** (found 2026-11-23, after `4f527ba`
  "feat(signin): apply the public URL at once and add a passkeys switch"). `GET /api/v1/server` no longer returns
  `passkeys` (it is null), so `server::tests::server_info_needs_no_sign_in` and
  `server_info_reports_public_url_features` fail (`src/server/tests.rs` 1243, 1269). Decide whether the field moved
  (then update the tests and the spec) or was dropped by mistake (then restore it). Gate: `make check` passes on main.

- [ ] **L14 (moss). Acknowledged Lounge commands.** Every client command (`play`, `pause`, `seek`, `set_item`,
  `next_now`, `set_settings`, ...) carries `cid`, a counter per device. moss answers each one: `ack {cid, rev}`, also
  when the command changes nothing, or `error {code, cid}`. moss drops a repeated `cid` from the same device, so a
  resent command applies once. Plan: add a section to `docs/lounge-rooms.md` (4.1) before code. Gate: room tests (ack
  for an applied command, ack for a no-op, error with cid, a duplicate cid applied once, also after a reconnect);
  spec and `src/lounge/wire_examples.json`; `make check`.

## Release choice and automation (Sonarr and Radarr style)

Design and reasons: `docs/release-choice.md` (read it first). Sonarr, Radarr and
Prowlarr source for reference: `../reference/` (read only). All three are GPL-3.0
and moss has no license yet: learn the rules from them, but copy no regex, code
or test file. Items 1 to 5 (the release name parser, the quality list, profile and upgrade rules, custom formats with per-profile scores, the decision engine with release profile terms and ranking, and the numbering of anime releases, in `src/release/`, with the admin API of items 2 and 3 in `src/admin/quality/`) are done. Request flow and indexer client come last.

- [ ] **6. Request record, search and grab:** moved to "Indexers and download clients" (D3a to D3d).

- [ ] **8. File naming: left over.** The engine, the settings API (`/admin/naming`, `/admin/naming/test`), the rename preview and apply, and the kow screens (Acquisition → Naming, a library's Rename files) are done. Still to do by hand on a copy of `.content`: `PUT /admin/naming`, `POST /admin/naming/test`, a read-only folder (403 `files_not_writable`), a busy library (409 `library_busy`), and the `too_long` and `missing_metadata` plan statuses. Gate: each shown on the copy.
- [ ] **9. Release profiles: storage, admin API and test route.** (Does not wait for item 6.) `src/release/terms.rs` has the matching
  (must contain, must not contain; no preferred terms); nothing stores or serves it. Before building,
  read the release profile code of both apps in `../reference/` and keep only what they still have (both have
  required and ignored terms, an indexer and tags; Sonarr v5 has an indexer list and excluded tags).
  Each profile has `applies_to`: `movies`, `shows` or `both` (default `both`); a profile applies only to a candidate of that kind (`docs/acquisition-single-set.md` section 3.3). Add a table, CRUD routes under `/api/v1/admin/release-profiles`, a spec entry, and a way to test a release
  name against a profile. Gate: API tests for create, read, change, delete and every refusal reason; a test that a `shows` profile ignores a film and a `both` profile applies to both; tests that a film release meets a `release_type` condition as false and a negated one as true (absent field);
  `make check`. The kow screen follows in `kow/TODO.md`.
- [ ] **10. Importer from Radarr and Sonarr: design first.** Write `docs/importer.md` after item 9 (item 7, per-profile sizes, is done); no code
  in this item. Rules already decided are in `docs/acquisition-single-set.md` section 4 (one pool, sizes become
  per-profile overrides, suffix or merge on a name clash, unknown qualities and look-around patterns reported).
  Also needed: a mapping table for sources, modifiers, languages and indexer flags, and a rule for each setting
  that would clash in one pool (section 4), and the default runtime for an episode with none (110 minutes today).
  Still open: the source API versions, how an API key is read and kept, a dry run before any write, and what to
  do with a second import. Gate: the design is written and read by the owner; it lists a test for each rule.

## Indexers and download clients

Design: `docs/downloaders.md` (read it first). Decided 2026-11-22: indexers are
Newznab and Torznab feeds (Prowlarr feeds included, Prowlarr not embedded);
download clients are outside clients (Sonarr-style adapters) plus two built-in
engines (Usenet on InfiniDysk crates, torrent on librqbit), each with a download
mode and an on-demand mode served through vod's `Source`. SABnzbd, NZBGet and the
torrent clients are GPL: learn from their docs and API, copy no code.

All of D1 to D9 is built and committed, not merged: moss branch `feat/downloaders` (D1 to D6, D8,
D9) and kow branch `feat/acquisition-screens` (D7: the Acquisition tabs Indexers, Download clients,
Search, Activity and Requests, and Request on the Discover page; D9 screens). D9 is per-indexer
limits, back-off, result cache, pages and download client. As built: `docs/downloaders.md`
sections 9 to 11.

D10 (moss and kow branches `feat/request-pages`, on top of the two above): the Acquisition page is split into
Requests, Releases and Download, each with a Settings view, and Naming moves to Library settings. moss adds
`GET /admin/download-queue`, paging and state filters on `GET /admin/grabs`, `DELETE /admin/grabs/{id}`,
`GET /admin/library-profiles`, and title and requester names on requests. Gate: `make check`, kow typecheck, lint,
tests and build, and a browser look at 390px and desktop width (not done by the agent). To merge: look at the kow screens in a browser at 390px and desktop width (not
done by the agent), merge both branches, then delete this section.

## Sign in with an outside provider (Google, Apple, any OIDC)

moss as an OIDC client: a person signs in to kownip with an account from a provider
the server admin sets up. Each admin brings their own credentials (their own Google
Cloud or Apple developer app). There is no shared kownip.com relay. This is the
reverse of the OIDC provider that is already built. Needs `KOWNIP_SERVER_PUBLIC_URL`,
because each provider must know the callback address before sign-in.

- [ ] **E1. Design note.** Write `docs/external-sign-in.md` before code. Cover: the
  provider record (preset, issuer, client ID, secret or Apple key, button label, on
  or off); the callback path; state, PKCE and nonce; the ID-token checks; the table
  that links an outside account (issuer + `sub`) to a user; the rules per provider
  (create unknown users or refuse them, link by verified email or not, the role for
  a new user); how a signed-in user links and unlinks an account; how secrets are
  stored and never returned by the API; what happens when the public URL is unset.
  Use the `openidconnect` crate unless the note gives a reason not to. Gate: the
  owner reads the note; it lists a test for each rule.
- [ ] **E2. Generic OIDC client.** Provider storage, admin CRUD under
  `/api/v1/admin/sign-in-providers`, the public list of on providers for the
  sign-in page, the start and callback routes, account links, and spec entries.
  Gate: an end-to-end test that signs in through moss's own OIDC provider (or a
  second moss); tests against a mock provider for a wrong nonce, a wrong issuer,
  an expired token, an unverified email, a refused unknown user and a replayed
  state; API tests for every admin refusal; `make check`.
- [ ] **E3. Google preset.** Fills in the issuer `https://accounts.google.com` and
  shows the redirect URI to copy. Gate: preset tests; a sign-in with a real Google
  Cloud app on `http://localhost` (free; the owner does it when ready).
- [ ] **E4. Apple preset (experimental).** Apple is not standard OIDC: the callback
  is a POST (`response_mode=form_post`); the client secret is a JWT that moss signs
  from the `.p8` key, Team ID and Key ID and renews by itself (6 months at most);
  the name comes only on the first sign-in, as a form field; there is no userinfo
  endpoint; the email can be a relay address, so link by `sub` only. Gate: tests
  against a mock that acts like Apple for each of these points. Mark it
  experimental in the UI until someone with an Apple developer account signs in
  with it.
