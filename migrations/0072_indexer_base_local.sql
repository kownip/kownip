-- Whether an indexer's base URL is on the local network, decided when the
-- indexer is saved or tested (and once at start for older rows): an IP
-- literal that is local, or a name that resolved only to local addresses.
-- Only a local base may reach the local network (indexer outbound rule).
-- NULL: not decided yet (the name did not resolve); treated as public.
ALTER TABLE indexers ADD COLUMN base_local BOOLEAN;
