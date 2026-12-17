-- Settings of the whole built-in downloader: its speed limit, the pause, and the
-- settings the built-in Usenet clients each held until now (article check, PAR2
-- repair, what a failed health check does, fast start and download ahead). One
-- row, `id` 1. `paused` and `resume_at` (epoch milliseconds, set only while
-- paused for a duration) keep the pause across a restart. A null `speed_limit`
-- is no limit.
CREATE TABLE downloader_settings (
	id                      INTEGER PRIMARY KEY CHECK (id = 1),
	speed_limit             BIGINT,
	verify                  TEXT    NOT NULL DEFAULT 'header',
	repair                  TEXT    NOT NULL DEFAULT 'on',
	on_unhealthy            TEXT    NOT NULL DEFAULT 'research',
	fast_start              BOOLEAN NOT NULL DEFAULT TRUE,
	fast_start_bytes        BIGINT  NOT NULL DEFAULT 20000000000,
	fast_start_head_bytes   BIGINT  NOT NULL DEFAULT 33554432,
	fast_start_tail_bytes   BIGINT  NOT NULL DEFAULT 2097152,
	fast_start_max_age_days INTEGER NOT NULL DEFAULT 0,
	prefetch_continue       BOOLEAN NOT NULL DEFAULT TRUE,
	prefetch_next_episode   BOOLEAN NOT NULL DEFAULT TRUE,
	prefetch_hover          BOOLEAN NOT NULL DEFAULT TRUE,
	prefetch_title_open     BOOLEAN NOT NULL DEFAULT TRUE,
	prefetch_connections    INTEGER NOT NULL DEFAULT 2,
	prefetch_hover_dwell_ms INTEGER NOT NULL DEFAULT 500,
	prefetch_per_minute     INTEGER NOT NULL DEFAULT 30,
	paused                  BOOLEAN NOT NULL DEFAULT FALSE,
	resume_at               BIGINT
);

-- The row starts at the defaults; the values of the built-in Usenet client that
-- is enabled and first (priority 1 is first; equal priorities: the lowest id)
-- replace them. Without such a client the defaults stay. A key a stored client
-- lacks (it was saved before the setting existed) leaves the default.
INSERT INTO downloader_settings (id) VALUES (1);

-- @sqlite
UPDATE downloader_settings SET
    verify = COALESCE(c.verify, downloader_settings.verify),
    repair = COALESCE(c.repair, downloader_settings.repair),
    on_unhealthy = COALESCE(c.on_unhealthy, downloader_settings.on_unhealthy),
    fast_start = COALESCE(c.fast_start, downloader_settings.fast_start),
    fast_start_bytes = COALESCE(c.fast_start_bytes, downloader_settings.fast_start_bytes),
    fast_start_head_bytes = COALESCE(c.fast_start_head_bytes, downloader_settings.fast_start_head_bytes),
    fast_start_tail_bytes = COALESCE(c.fast_start_tail_bytes, downloader_settings.fast_start_tail_bytes),
    fast_start_max_age_days = COALESCE(c.fast_start_max_age_days, downloader_settings.fast_start_max_age_days),
    prefetch_continue = COALESCE(c.prefetch_continue, downloader_settings.prefetch_continue),
    prefetch_next_episode = COALESCE(c.prefetch_next_episode, downloader_settings.prefetch_next_episode),
    prefetch_hover = COALESCE(c.prefetch_hover, downloader_settings.prefetch_hover),
    prefetch_title_open = COALESCE(c.prefetch_title_open, downloader_settings.prefetch_title_open),
    prefetch_connections = COALESCE(c.prefetch_connections, downloader_settings.prefetch_connections),
    prefetch_hover_dwell_ms = COALESCE(c.prefetch_hover_dwell_ms, downloader_settings.prefetch_hover_dwell_ms),
    prefetch_per_minute = COALESCE(c.prefetch_per_minute, downloader_settings.prefetch_per_minute)
FROM (
    SELECT
        json_extract(body, '$.verify') AS verify,
        json_extract(body, '$.repair') AS repair,
        json_extract(body, '$.on_unhealthy') AS on_unhealthy,
        json_extract(body, '$.fast_start') AS fast_start,
        json_extract(body, '$.fast_start_bytes') AS fast_start_bytes,
        json_extract(body, '$.fast_start_head_bytes') AS fast_start_head_bytes,
        json_extract(body, '$.fast_start_tail_bytes') AS fast_start_tail_bytes,
        json_extract(body, '$.fast_start_max_age_days') AS fast_start_max_age_days,
        json_extract(body, '$.prefetch_continue') AS prefetch_continue,
        json_extract(body, '$.prefetch_next_episode') AS prefetch_next_episode,
        json_extract(body, '$.prefetch_hover') AS prefetch_hover,
        json_extract(body, '$.prefetch_title_open') AS prefetch_title_open,
        json_extract(body, '$.prefetch_connections') AS prefetch_connections,
        json_extract(body, '$.prefetch_hover_dwell_ms') AS prefetch_hover_dwell_ms,
        json_extract(body, '$.prefetch_per_minute') AS prefetch_per_minute
    FROM download_clients
    WHERE json_extract(body, '$.kind') = 'usenet' AND json_extract(body, '$.enabled') = 1
    ORDER BY json_extract(body, '$.priority'), id
    LIMIT 1
) AS c;
-- @end

-- @postgres
UPDATE downloader_settings SET
    verify = COALESCE(c.verify, downloader_settings.verify),
    repair = COALESCE(c.repair, downloader_settings.repair),
    on_unhealthy = COALESCE(c.on_unhealthy, downloader_settings.on_unhealthy),
    fast_start = COALESCE(c.fast_start, downloader_settings.fast_start),
    fast_start_bytes = COALESCE(c.fast_start_bytes, downloader_settings.fast_start_bytes),
    fast_start_head_bytes = COALESCE(c.fast_start_head_bytes, downloader_settings.fast_start_head_bytes),
    fast_start_tail_bytes = COALESCE(c.fast_start_tail_bytes, downloader_settings.fast_start_tail_bytes),
    fast_start_max_age_days = COALESCE(c.fast_start_max_age_days, downloader_settings.fast_start_max_age_days),
    prefetch_continue = COALESCE(c.prefetch_continue, downloader_settings.prefetch_continue),
    prefetch_next_episode = COALESCE(c.prefetch_next_episode, downloader_settings.prefetch_next_episode),
    prefetch_hover = COALESCE(c.prefetch_hover, downloader_settings.prefetch_hover),
    prefetch_title_open = COALESCE(c.prefetch_title_open, downloader_settings.prefetch_title_open),
    prefetch_connections = COALESCE(c.prefetch_connections, downloader_settings.prefetch_connections),
    prefetch_hover_dwell_ms = COALESCE(c.prefetch_hover_dwell_ms, downloader_settings.prefetch_hover_dwell_ms),
    prefetch_per_minute = COALESCE(c.prefetch_per_minute, downloader_settings.prefetch_per_minute)
FROM (
    SELECT
        (body::jsonb ->> 'verify') AS verify,
        (body::jsonb ->> 'repair') AS repair,
        (body::jsonb ->> 'on_unhealthy') AS on_unhealthy,
        (body::jsonb ->> 'fast_start')::boolean AS fast_start,
        (body::jsonb ->> 'fast_start_bytes')::bigint AS fast_start_bytes,
        (body::jsonb ->> 'fast_start_head_bytes')::bigint AS fast_start_head_bytes,
        (body::jsonb ->> 'fast_start_tail_bytes')::bigint AS fast_start_tail_bytes,
        (body::jsonb ->> 'fast_start_max_age_days')::integer AS fast_start_max_age_days,
        (body::jsonb ->> 'prefetch_continue')::boolean AS prefetch_continue,
        (body::jsonb ->> 'prefetch_next_episode')::boolean AS prefetch_next_episode,
        (body::jsonb ->> 'prefetch_hover')::boolean AS prefetch_hover,
        (body::jsonb ->> 'prefetch_title_open')::boolean AS prefetch_title_open,
        (body::jsonb ->> 'prefetch_connections')::integer AS prefetch_connections,
        (body::jsonb ->> 'prefetch_hover_dwell_ms')::integer AS prefetch_hover_dwell_ms,
        (body::jsonb ->> 'prefetch_per_minute')::integer AS prefetch_per_minute
    FROM download_clients
    WHERE body::jsonb ->> 'kind' = 'usenet' AND (body::jsonb ->> 'enabled')::boolean
    ORDER BY (body::jsonb ->> 'priority')::integer, id
    LIMIT 1
) AS c;
-- @end

-- The clients no longer hold them. `idle_connections` stays on the client.
-- @sqlite
UPDATE download_clients SET body = json_remove(body, '$.verify', '$.repair', '$.on_unhealthy', '$.fast_start', '$.fast_start_bytes', '$.fast_start_head_bytes', '$.fast_start_tail_bytes', '$.fast_start_max_age_days', '$.prefetch_continue', '$.prefetch_next_episode', '$.prefetch_hover', '$.prefetch_title_open', '$.prefetch_connections', '$.prefetch_hover_dwell_ms', '$.prefetch_per_minute');
-- @end

-- @postgres
UPDATE download_clients SET body = (body::jsonb - 'verify' - 'repair' - 'on_unhealthy' - 'fast_start' - 'fast_start_bytes' - 'fast_start_head_bytes' - 'fast_start_tail_bytes' - 'fast_start_max_age_days' - 'prefetch_continue' - 'prefetch_next_episode' - 'prefetch_hover' - 'prefetch_title_open' - 'prefetch_connections' - 'prefetch_hover_dwell_ms' - 'prefetch_per_minute')::text;
-- @end
