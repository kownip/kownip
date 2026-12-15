-- Where an image came from: 'provider' (downloaded artwork; every image so far)
-- or 'frame' (taken from the title's own video, because no artwork was found).
-- Provider art comes before frame art of the same kind, and replaces it.
ALTER TABLE images ADD COLUMN origin TEXT NOT NULL DEFAULT 'provider' CHECK (origin IN ('provider', 'frame'));
