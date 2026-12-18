-- Path mappings become a setting of each outside download client
-- (`path_mappings` in the client's body) instead of one list keyed by host.
--
-- Each outside client (not a built-in one, not a blackhole) with a host gets
-- the mappings whose host is its host (case and spaces at the ends do not
-- count), as a list of `{remote_path, local_path}` ordered as the old list was
-- (`match_key`, then `id`). A client with no such mapping keeps its body as it
-- was, so the body stays as the server writes it (an empty list is left out).
-- A built-in client and a blackhole report folders as kownip sees them, so
-- they get none. Two mappings of one host never share a remote folder (the old
-- `match_key` was unique), so no client gets a folder twice.
--
-- Then `remote_path_mappings` goes. No other table references it.

-- @sqlite
UPDATE download_clients SET body = json_set(body, '$.path_mappings', json((
    SELECT json_group_array(json_object('remote_path', r.remote_path, 'local_path', r.local_path)
                            ORDER BY r.match_key, r.id)
    FROM remote_path_mappings AS r
    WHERE lower(trim(r.host)) = lower(trim(json_extract(download_clients.body, '$.host')))
)))
WHERE json_extract(body, '$.kind') NOT IN ('usenet', 'torrent', 'usenet_blackhole', 'torrent_blackhole')
  AND trim(COALESCE(json_extract(body, '$.host'), '')) <> ''
  AND EXISTS (
    SELECT 1 FROM remote_path_mappings AS r
    WHERE lower(trim(r.host)) = lower(trim(json_extract(download_clients.body, '$.host')))
  );
-- @end

-- @postgres
UPDATE download_clients SET body = jsonb_set(download_clients.body::jsonb, '{path_mappings}', m.list)::text
FROM (
    SELECT c.id,
           jsonb_agg(jsonb_build_object('remote_path', r.remote_path, 'local_path', r.local_path)
                     ORDER BY r.match_key, r.id) AS list
    FROM download_clients AS c
    JOIN remote_path_mappings AS r
      ON lower(trim(r.host)) = lower(trim(c.body::jsonb ->> 'host'))
    WHERE c.body::jsonb ->> 'kind' NOT IN ('usenet', 'torrent', 'usenet_blackhole', 'torrent_blackhole')
      AND trim(COALESCE(c.body::jsonb ->> 'host', '')) <> ''
    GROUP BY c.id
) AS m
WHERE download_clients.id = m.id;
-- @end

DROP TABLE remote_path_mappings;
