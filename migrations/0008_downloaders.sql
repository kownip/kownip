-- Each built-in download client becomes a downloader of its own: a fixed `mode`,
-- its own Usenet accounts, pause, speed limit and settings. The settings of the
-- whole downloader (`downloader_settings`) move into the bodies of the built-in
-- clients and the table goes.
--
-- A built-in `usenet` client gets one account from its connection fields
-- (`host`, `port`, `use_tls`, `username`, `connections`; priority 0, enabled),
-- named as the client, with a new id; the client's own connection fields are
-- emptied. Its `mode` comes from `on_demand`. Both modes take `verify`; a
-- `download` client takes the speed limit and the pause, an `on_demand` client
-- the PAR2 repair, the unhealthy action, fast start, download ahead and its
-- account's `idle_connections`. A built-in `torrent` client gets its `mode`.
-- No client keeps `on_demand`, `connections` or `idle_connections`.
--
-- The client's `secret` keeps the one password it sealed. The app turns it into
-- the sealed map of account id to password at its next start
-- (`acquisition::clients::store::Store::reseal_account_passwords`): sealing is
-- done in Rust, with the server's key, which SQL does not have.
--
-- `stream_sources.client_id` names the client whose downloader serves the
-- stream file: for a Usenet file the `on_demand` built-in Usenet client (the
-- enabled one first, then by priority and id), else the first built-in Usenet
-- client by priority; for a torrent file the first built-in torrent client by
-- priority. Null when there is none.

ALTER TABLE stream_sources ADD COLUMN client_id TEXT;

-- @sqlite
UPDATE stream_sources SET client_id = (
    SELECT id FROM download_clients
    WHERE json_extract(body, '$.kind') = 'usenet'
    ORDER BY COALESCE(json_extract(body, '$.on_demand'), 0) DESC,
             COALESCE(json_extract(body, '$.enabled'), 0) DESC,
             json_extract(body, '$.priority'), id
    LIMIT 1
) WHERE kind = 'usenet';

UPDATE stream_sources SET client_id = (
    SELECT id FROM download_clients
    WHERE json_extract(body, '$.kind') = 'torrent'
    ORDER BY json_extract(body, '$.priority'), id
    LIMIT 1
) WHERE kind = 'torrent';

UPDATE download_clients SET body = json_set(
    json_remove(body, '$.on_demand', '$.connections', '$.idle_connections'),
    '$.mode', 'on_demand',
    '$.accounts', json_array(json_object(
        'id', lower(hex(randomblob(4)) || '-' || hex(randomblob(2)) || '-4' || substr(hex(randomblob(2)), 2) || '-' || substr('89ab', 1 + (abs(random()) % 4), 1) || substr(hex(randomblob(2)), 2) || '-' || hex(randomblob(6))),
        'name', json_extract(body, '$.name'),
        'host', json_extract(body, '$.host'),
        'port', CASE WHEN COALESCE(json_extract(body, '$.port'), 0) > 0 THEN json_extract(body, '$.port')
                     WHEN json_extract(body, '$.use_tls') THEN 563 ELSE 119 END,
        'use_tls', CASE WHEN json_extract(body, '$.use_tls') THEN json('true') ELSE json('false') END,
        'username', COALESCE(json_extract(body, '$.username'), ''),
        'connections', COALESCE(json_extract(body, '$.connections'), 8),
        'idle_connections', MIN(COALESCE(json_extract(body, '$.idle_connections'), 2), COALESCE(json_extract(body, '$.connections'), 8)),
        'priority', 0,
        'enabled', json('true')
    )),
    '$.host', '',
    '$.port', 0,
    '$.use_tls', json('false'),
    '$.username', '',
    '$.verify', d.verify,
    '$.repair', d.repair,
    '$.on_unhealthy', d.on_unhealthy,
    '$.fast_start', json_object(
        'fast_start', CASE WHEN d.fast_start THEN json('true') ELSE json('false') END,
        'fast_start_bytes', d.fast_start_bytes,
        'fast_start_head_bytes', d.fast_start_head_bytes,
        'fast_start_tail_bytes', d.fast_start_tail_bytes,
        'fast_start_max_age_days', d.fast_start_max_age_days
    ),
    '$.prefetch', json_object(
        'prefetch_continue', CASE WHEN d.prefetch_continue THEN json('true') ELSE json('false') END,
        'prefetch_next_episode', CASE WHEN d.prefetch_next_episode THEN json('true') ELSE json('false') END,
        'prefetch_hover', CASE WHEN d.prefetch_hover THEN json('true') ELSE json('false') END,
        'prefetch_title_open', CASE WHEN d.prefetch_title_open THEN json('true') ELSE json('false') END,
        'prefetch_connections', d.prefetch_connections,
        'prefetch_hover_dwell_ms', d.prefetch_hover_dwell_ms,
        'prefetch_per_minute', d.prefetch_per_minute
    )
)
FROM downloader_settings AS d
WHERE d.id = 1
  AND json_extract(download_clients.body, '$.kind') = 'usenet'
  AND COALESCE(json_extract(download_clients.body, '$.on_demand'), 0) = 1;

UPDATE download_clients SET body = json_set(
    json_remove(body, '$.on_demand', '$.connections', '$.idle_connections'),
    '$.mode', 'download',
    '$.accounts', json_array(json_object(
        'id', lower(hex(randomblob(4)) || '-' || hex(randomblob(2)) || '-4' || substr(hex(randomblob(2)), 2) || '-' || substr('89ab', 1 + (abs(random()) % 4), 1) || substr(hex(randomblob(2)), 2) || '-' || hex(randomblob(6))),
        'name', json_extract(body, '$.name'),
        'host', json_extract(body, '$.host'),
        'port', CASE WHEN COALESCE(json_extract(body, '$.port'), 0) > 0 THEN json_extract(body, '$.port')
                     WHEN json_extract(body, '$.use_tls') THEN 563 ELSE 119 END,
        'use_tls', CASE WHEN json_extract(body, '$.use_tls') THEN json('true') ELSE json('false') END,
        'username', COALESCE(json_extract(body, '$.username'), ''),
        'connections', COALESCE(json_extract(body, '$.connections'), 8),
        'priority', 0,
        'enabled', json('true')
    )),
    '$.host', '',
    '$.port', 0,
    '$.use_tls', json('false'),
    '$.username', '',
    '$.verify', d.verify,
    '$.speed_limit_bytes_per_second', d.speed_limit,
    '$.paused', CASE WHEN d.paused THEN json('true') ELSE json('false') END,
    '$.resume_at', d.resume_at
)
FROM downloader_settings AS d
WHERE d.id = 1
  AND json_extract(download_clients.body, '$.kind') = 'usenet'
  AND json_extract(download_clients.body, '$.mode') IS NULL
  AND COALESCE(json_extract(download_clients.body, '$.on_demand'), 0) = 0;

UPDATE download_clients SET body = json_set(
    json_remove(body, '$.on_demand', '$.connections', '$.idle_connections'),
    '$.mode', CASE WHEN json_extract(body, '$.on_demand') THEN 'on_demand' ELSE 'download' END
) WHERE json_extract(body, '$.kind') = 'torrent';

UPDATE download_clients SET body = json_remove(body, '$.on_demand', '$.connections', '$.idle_connections')
WHERE json_extract(body, '$.kind') NOT IN ('usenet', 'torrent');
-- @end

-- @postgres
UPDATE stream_sources SET client_id = (
    SELECT id FROM download_clients
    WHERE body::jsonb ->> 'kind' = 'usenet'
    ORDER BY COALESCE((body::jsonb ->> 'on_demand')::boolean, FALSE) DESC,
             COALESCE((body::jsonb ->> 'enabled')::boolean, FALSE) DESC,
             (body::jsonb ->> 'priority')::integer, id
    LIMIT 1
) WHERE kind = 'usenet';

UPDATE stream_sources SET client_id = (
    SELECT id FROM download_clients
    WHERE body::jsonb ->> 'kind' = 'torrent'
    ORDER BY (body::jsonb ->> 'priority')::integer, id
    LIMIT 1
) WHERE kind = 'torrent';

UPDATE download_clients SET body = (
    (body::jsonb - 'on_demand' - 'connections' - 'idle_connections') || jsonb_build_object(
        'mode', 'on_demand',
        'accounts', jsonb_build_array(jsonb_build_object(
            'id', gen_random_uuid()::text,
            'name', body::jsonb -> 'name',
            'host', body::jsonb -> 'host',
            'port', CASE WHEN COALESCE((body::jsonb ->> 'port')::integer, 0) > 0 THEN (body::jsonb ->> 'port')::integer
                         WHEN COALESCE((body::jsonb ->> 'use_tls')::boolean, FALSE) THEN 563 ELSE 119 END,
            'use_tls', COALESCE((body::jsonb ->> 'use_tls')::boolean, FALSE),
            'username', COALESCE(body::jsonb ->> 'username', ''),
            'connections', COALESCE((body::jsonb ->> 'connections')::integer, 8),
            'idle_connections', LEAST(COALESCE((body::jsonb ->> 'idle_connections')::integer, 2), COALESCE((body::jsonb ->> 'connections')::integer, 8)),
            'priority', 0,
            'enabled', TRUE
        )),
        'host', '',
        'port', 0,
        'use_tls', FALSE,
        'username', '',
        'verify', d.verify,
        'repair', d.repair,
        'on_unhealthy', d.on_unhealthy,
        'fast_start', jsonb_build_object(
            'fast_start', d.fast_start,
            'fast_start_bytes', d.fast_start_bytes,
            'fast_start_head_bytes', d.fast_start_head_bytes,
            'fast_start_tail_bytes', d.fast_start_tail_bytes,
            'fast_start_max_age_days', d.fast_start_max_age_days
        ),
        'prefetch', jsonb_build_object(
            'prefetch_continue', d.prefetch_continue,
            'prefetch_next_episode', d.prefetch_next_episode,
            'prefetch_hover', d.prefetch_hover,
            'prefetch_title_open', d.prefetch_title_open,
            'prefetch_connections', d.prefetch_connections,
            'prefetch_hover_dwell_ms', d.prefetch_hover_dwell_ms,
            'prefetch_per_minute', d.prefetch_per_minute
        )
    )
)::text
FROM downloader_settings AS d
WHERE d.id = 1
  AND download_clients.body::jsonb ->> 'kind' = 'usenet'
  AND COALESCE((download_clients.body::jsonb ->> 'on_demand')::boolean, FALSE);

UPDATE download_clients SET body = (
    (body::jsonb - 'on_demand' - 'connections' - 'idle_connections') || jsonb_build_object(
        'mode', 'download',
        'accounts', jsonb_build_array(jsonb_build_object(
            'id', gen_random_uuid()::text,
            'name', body::jsonb -> 'name',
            'host', body::jsonb -> 'host',
            'port', CASE WHEN COALESCE((body::jsonb ->> 'port')::integer, 0) > 0 THEN (body::jsonb ->> 'port')::integer
                         WHEN COALESCE((body::jsonb ->> 'use_tls')::boolean, FALSE) THEN 563 ELSE 119 END,
            'use_tls', COALESCE((body::jsonb ->> 'use_tls')::boolean, FALSE),
            'username', COALESCE(body::jsonb ->> 'username', ''),
            'connections', COALESCE((body::jsonb ->> 'connections')::integer, 8),
            'priority', 0,
            'enabled', TRUE
        )),
        'host', '',
        'port', 0,
        'use_tls', FALSE,
        'username', '',
        'verify', d.verify,
        'speed_limit_bytes_per_second', d.speed_limit,
        'paused', d.paused,
        'resume_at', d.resume_at
    )
)::text
FROM downloader_settings AS d
WHERE d.id = 1
  AND download_clients.body::jsonb ->> 'kind' = 'usenet'
  AND download_clients.body::jsonb ->> 'mode' IS NULL
  AND NOT COALESCE((download_clients.body::jsonb ->> 'on_demand')::boolean, FALSE);

UPDATE download_clients SET body = (
    (body::jsonb - 'on_demand' - 'connections' - 'idle_connections') || jsonb_build_object(
        'mode', CASE WHEN COALESCE((body::jsonb ->> 'on_demand')::boolean, FALSE) THEN 'on_demand' ELSE 'download' END
    )
)::text
WHERE body::jsonb ->> 'kind' = 'torrent';

UPDATE download_clients SET body = (body::jsonb - 'on_demand' - 'connections' - 'idle_connections')::text
WHERE body::jsonb ->> 'kind' NOT IN ('usenet', 'torrent');
-- @end

DROP TABLE downloader_settings;
