# Auth in KOW

moss is the only authority. KOW and the `nip-*` web client are thin clients of three moss endpoints and share
no auth code. They ship on one origin, so they share the `moss_session` cookie.

## The contract (what nip can rely on)

- **Credential.** The web UI uses the HttpOnly `moss_session` cookie that `POST /api/v1/auth/login` sets. The
  token in the login response is ignored and nothing is kept in JS storage. (Native clients use the bearer token.)
- **Boot.** Call `GET /api/v1/auth/me`. 200 is the user (`id`, `username`, `display_name`, `is_admin`); 401
  `unauthenticated` means signed out.
- **Gate.** Signed out: go to `/login?next=<path>`. `next` is a path inside the app; the login page accepts a
  value only if it starts with a single `/` and is not `/login`, otherwise it goes home.
- **Mid-use 401.** Any API call answered 401 `unauthenticated` drops the app back to the login page and clears
  cached data, so the next person never sees the previous session's data.
- **Sign out.** `POST /api/v1/auth/logout` (204, also when there was no session), then the same drop.
- **Errors.** `login` answers every failure with 401 `invalid_credentials` (unknown user, wrong password and
  disabled account alike), so the page says one line and never which part was wrong. 429 `too_many_attempts`
  carries `Retry-After` seconds, shown in the message.

## KOW specifics

- Admins only. `is_admin: false` shows "Admins only" with a sign-out button instead of the app.
- KOW has no signup, forgot-password or invite flow. An admin creates and resets accounts on the Users page.
- Code: `web/src/api/auth.tsx` (client and `AuthProvider`), `components/RequireAuth.tsx` (the gate),
  `components/AuthCard.tsx` and `pages/Login.tsx` (the screens), `App.tsx` (`AuthRoutes`).
- The cookie is `SameSite=Lax`, so it is not sent if `apiBase` in `config.json` points at another site.

## Open with moss

- moss does not enforce auth yet (requests with no session are the user `local`). Until it does, `me` may
  answer 401 on a server with no accounts, and KOW then shows the login page.
- First-run: how the first admin is created is not in the spec. Assumed to be seeded by moss config.
