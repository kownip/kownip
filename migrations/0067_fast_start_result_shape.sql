-- A fast-start job's result is now an object tagged by `outcome`
-- (`{"outcome":"full"}`, `{"outcome":"filled","bytes":N}`). Results stored
-- before were a bare string or `{"filled":{"bytes":N}}`; clear them.
UPDATE jobs SET result = NULL WHERE kind = 'fast-start';
