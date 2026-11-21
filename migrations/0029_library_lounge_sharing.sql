-- lounge_sharing: whether members of a Lounge Room may watch this library's
-- titles through a room pass. It defaults to on.
ALTER TABLE libraries ADD COLUMN lounge_sharing INTEGER NOT NULL DEFAULT 1;
