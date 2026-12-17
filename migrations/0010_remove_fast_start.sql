-- Usenet fast start is gone: the store, download ahead and the warm request.
-- The jobs of the `fast-start` kind go, with their log lines and the tasks of
-- the kinds `fast_start.prefetch` and `fast_start.warm`. The built-in Usenet
-- clients lose the `fast_start` and `prefetch` settings that 0008 put in their
-- bodies; every other key stays.

DELETE FROM job_logs WHERE job_id IN (SELECT id FROM jobs WHERE kind = 'fast-start');
DELETE FROM tasks WHERE kind IN ('fast_start.prefetch', 'fast_start.warm');
DELETE FROM jobs WHERE kind = 'fast-start';

-- @sqlite
UPDATE download_clients SET body = json_remove(body, '$.fast_start', '$.prefetch')
WHERE json_type(body, '$.fast_start') IS NOT NULL
   OR json_type(body, '$.prefetch') IS NOT NULL;
-- @end

-- @postgres
UPDATE download_clients SET body = (body::jsonb - 'fast_start' - 'prefetch')::text
WHERE body::jsonb -> 'fast_start' IS NOT NULL
   OR body::jsonb -> 'prefetch' IS NOT NULL;
-- @end
