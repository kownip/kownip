# TODO

The queue of work that needs doing, in the order to take it. When an item is
done, verified (its gate passes), committed and merged, **delete it from this
file**. Nothing here is history; `git log` is. Not-yet-important work lives in
`docs/backlog.md`. An item needs its gate written before it starts.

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

Built on branch `feat/downloaders` (D1 to D6 with their gates; not merged yet). As built:
`docs/downloaders.md` sections 9 and 10. When merged, delete D1 to D6 and keep only:

- [ ] **D7. kow screens for acquisition.** Indexers, download clients (all kinds, Test,
  items), remote path mappings, release search with Grab, grabs, blocklist, requests (user
  "Request" button and admin approval). Refresh `kow/api/moss-openapi.yaml` with
  `api/sync.sh` first. Gate: kow build and tests; each screen shown against `./dev`.
- [ ] **D8. Follow-ups found while building.** Per-library default quality profile and an
  approval setting; store TVDB ids for guide titles so episode searches can use them;
  persist built-in Usenet jobs in flight; seeding and ratio rules for the built-in torrent
  engine. Gate: each with API tests; `make check`.

## Passkeys and OIDC provider (Pocket ID port)

Design, decisions and schema: `docs/passkeys-oidc.md` (read it first). Reference
source: `../reference/pocket-id` (v2.19.3, BSD-2-Clause, read only; keep its
notice where logic is ported). Items in order; kow screens follow in `kow/TODO.md`.

- [ ] **P1. Public URL and server flags.** `KOWNIP_SERVER_PUBLIC_URL`; RP ID and issuer derived from it;
  `/api/v1/server` gains `passkeys` and `oidc_provider`. Gate: config tests (unset, `http` LAN host, `http://localhost`,
  `https` with path and port), spec entry, `make check`.
- [ ] **P2. Passkey register, login and management.** Migration `passkeys`, `credentials.password_hash` nullable, the
  passkey routes and `DELETE /auth/password` in the design. Gate: API tests with the `webauthn-authenticator-rs` soft
  passkey for register and discoverable login, plus refusals (wrong origin, replayed challenge, unknown credential,
  disabled user, removing the last sign-in method); spec entries; `make check`.
- [ ] **P3. One-time login codes.** Migration `login_codes`, admin create route, `POST /auth/login-code`. Gate: tests for
  single use, expiry, disabled user, rate limit, only the hash stored; spec entries; `make check`.
- [ ] **P4. Signing keys, discovery, JWKS.** Key file under `<data_dir>/oidc/`, `oidc_signing_keys`, rotate route.
  Gate: tests that discovery matches the issuer, a signed token checks against the published JWKS, a retired key stays
  published for the longest token lifetime, the private key never enters the database; `make check`.
- [ ] **P5. Client admin.** `oidc_clients`, secrets, roles; `/api/v1/admin/oidc/clients` CRUD, secrets, claims preview;
  `users.email` and `email_verified`. Gate: API tests for every route and refusal, secret shown once and stored hashed;
  `make check`.
- [ ] **P6. Authorization code flow.** `/oidc/authorize`, interactions API, consent, `/oidc/token` (code grant), PKCE
  S256, ID and access tokens, `/oidc/userinfo`. Gate: end-to-end test with the `openidconnect` crate as relying party
  (confidential and public client), plus refusals: wrong redirect URI, code reuse, bad PKCE verifier, wrong secret,
  expired code, user outside the client's roles, `prompt=none` without a session; `make check`.
- [ ] **P7. Refresh, revoke, introspect, logout, connected apps.** Rotation with 30 s grace and family revocation,
  `/oidc/revoke`, `/oidc/introspect`, `/oidc/end-session`, `/api/v1/me/oidc/apps`, cleanup task, revocation on user
  disable or role removal. Gate: tests for each; `make check`.
- [ ] **P8. Real-world check.** Gate: Grafana or oauth2-proxy signs in against `./dev` behind HTTPS, and the OpenID
  conformance suite (Basic OP, Config OP) passes or each failure is written down with a reason.
