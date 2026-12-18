-- The release's page on its indexer (the feed item's `comments` link, as
-- Sonarr's infoUrl), kept with a grab and with a blocklist entry so the
-- admin History and Blocklist can link each release name to it. Only an
-- http or https URL is stored. NULL when the indexer gave none, and for
-- every row from before this column: the page is not guessed from `guid`.
ALTER TABLE grabs ADD COLUMN info_url TEXT;
ALTER TABLE blocklist ADD COLUMN info_url TEXT;
