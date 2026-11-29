-- What a job runs on, in words ("Dune (2021)", "Severance · Season 2"),
-- for the jobs whose key names a row and not something a client can name
-- itself: request-search, title-search and title-move.
ALTER TABLE jobs ADD COLUMN subject TEXT;
