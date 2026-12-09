-- When a session's user last proved who they are: the sign-in that issued
-- the session, or a later password or passkey check on it. Adding a passkey
-- needs one in the last ten minutes. Old sessions count from their sign-in.
ALTER TABLE auth_sessions ADD COLUMN signed_in_at BIGINT NOT NULL DEFAULT 0;
UPDATE auth_sessions SET signed_in_at = created_at;
