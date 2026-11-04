-- Stream details (KOW request 21): the HDR format of a video track and the
-- profile of an audio track, as the probe reports them. NULL means the probe
-- did not say, which includes every file probed before this migration: those
-- keep the field absent until they are probed again.
ALTER TABLE tracks ADD COLUMN hdr_format TEXT;
ALTER TABLE tracks ADD COLUMN profile TEXT;
