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
  `components/AuthCard.tsx`, `pages/Login.tsx` and `pages/Setup.tsx` (the screens), `App.tsx` (`AuthRoutes`).
- The cookie is `SameSite=Lax`, so it is not sent if `apiBase` in `config.json` points at another site.

## First run

A server with no accounts has nobody to sign in. `GET /api/v1/auth/setup` answers `{needs_setup}`; while it is
true the login page sends the visitor to `/setup`. The setup page takes the one-time setup code from the
server's startup log (or the code the operator configured), a username, a display name and a password, and
`POST /api/v1/auth/setup` creates the first administrator and signs them in. 403 `invalid_setup_code` is a wrong
code; 409 `already_set_up` means someone finished first, so the page goes to `/login`. The page checks the
username and password rules before sending anything. `/setup` and `/login` each send the visitor to the other
when it does not apply.

## Notes

- The server enforces auth: every `/api/v1/*` route answers 401 `unauthenticated` without a session, and admin
  routes answer 403 `forbidden` to a non-admin.
- Change password: the account menu opens `PasswordDrawer` (`components/PasswordDrawer.tsx`) for any signed-in
  person. It posts `current_password` and `new_password` to `POST /api/v1/auth/password` after checking the new
  one (12 characters or more, matches the confirmation, differs from the current one). 401 `invalid_credentials`
  is a wrong current password and shows beside that field; wrong guesses count toward the same limit as sign-in
  (429, with the wait). The server ends the caller's other sessions and keeps this one, so nobody is signed out
  here.
- Not built yet: the Profile page; the header account menu still mocks it.
