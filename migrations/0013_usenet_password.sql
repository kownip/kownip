-- The passwords of a password-protected post (TODO U9), kept from the import with
-- the post's PAR2 set, so the post can be planned again without its NZB.
--
-- Sealed like every stored secret (crates/platform/src/sealed.rs): the text holds
-- a JSON array of the passwords that opened an archive of the post. NULL when no
-- archive was encrypted.
ALTER TABLE usenet_downloads ADD COLUMN passwords TEXT;
