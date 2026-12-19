-- Delay profiles, and the releases that wait for one (TODO I4).
--
-- A delay profile says which protocols a title may use, which one ranks first
-- among equal releases, and how long a found release waits for a better one,
-- in minutes. Only the profile `default` exists today: it has no tags, applies
-- to every title no other profile's tags match, and is always last. More
-- profiles, ordered by `position` and picked by `tags`, need no other table.
--
-- `preferred_protocol`: 'usenet', 'torrent', or NULL for no preference.
-- `tags`: a JSON array of tags.
-- `bypass_if_highest_quality`, `bypass_if_above_score` (with `minimum_score`):
-- a release that does not wait.
CREATE TABLE delay_profiles (
    id                        TEXT PRIMARY KEY,
    position                  BIGINT NOT NULL,
    enable_usenet             BOOLEAN NOT NULL,
    enable_torrent            BOOLEAN NOT NULL,
    preferred_protocol        TEXT,
    usenet_delay              BIGINT NOT NULL,
    torrent_delay             BIGINT NOT NULL,
    bypass_if_highest_quality BOOLEAN NOT NULL,
    bypass_if_above_score     BOOLEAN NOT NULL,
    minimum_score             BIGINT NOT NULL,
    tags                      TEXT NOT NULL DEFAULT '[]'
);

-- A server keeps what it did before: both protocols, no preference, no delay.
INSERT INTO delay_profiles (id, position, enable_usenet, enable_torrent,
    preferred_protocol, usenet_delay, torrent_delay, bypass_if_highest_quality,
    bypass_if_above_score, minimum_score, tags)
VALUES ('default', 0, TRUE, TRUE, NULL, 0, 0, FALSE, FALSE, 0, '[]');

-- The releases found for one wanted thing (a film, episodes, a season pack)
-- that wait before one of them is downloaded.
--
-- `wanted_key`: names the wanted thing, so a later search adds to its row.
-- `season`: the season of a season pack; NULL for a film and for episodes.
-- `item_ids`: a JSON array of the film's or the episodes' ids.
-- `request_id`, `scope`: the request it is for and what that request asks for
-- (JSON), when a request's search found it.
-- `by_hand`: a person started the search, so only the minimum age holds.
-- `monitored`: the title was monitored when it was found, and the hold ends
-- when it no longer is.
-- `target`: what the download is for (JSON, as `grabs.target`).
-- `releases`: the releases, best first (JSON). They hold indexer links, which
-- may carry an API key, as `indexer_cache.body` does: never show them.
-- `reason`: 'delay', 'minimum_age', or 'retry' (a download did not start).
-- `attempts`: the downloads that did not start.
CREATE TABLE held_releases (
    id         TEXT PRIMARY KEY,
    wanted_key TEXT NOT NULL UNIQUE,
    title_kind TEXT NOT NULL,
    title_id   TEXT NOT NULL,
    season     BIGINT,
    item_ids   TEXT NOT NULL,
    request_id TEXT,
    scope      TEXT,
    by_hand    BOOLEAN NOT NULL,
    monitored  BOOLEAN NOT NULL,
    target     TEXT NOT NULL,
    releases   TEXT NOT NULL,
    due_at     BIGINT NOT NULL,
    reason     TEXT NOT NULL,
    attempts   BIGINT NOT NULL DEFAULT 0,
    message    TEXT,
    created_at BIGINT NOT NULL,
    updated_at BIGINT NOT NULL
);
CREATE INDEX held_releases_request ON held_releases (request_id);
