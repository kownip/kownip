-- Metadata on the task scheduler (docs/task-scheduler.md, Q17, Q18, Q23).
-- auto_metadata is the per-library automatic-lookup switch: when 0, a scan does
-- not hand its new titles to metadata. It defaults to on.
-- provider_sync remembers when a provider's changes feed was last read, so the
-- timed refresh asks only what changed since then. One row per (provider, scope).
ALTER TABLE libraries ADD COLUMN auto_metadata INTEGER NOT NULL DEFAULT 1;

CREATE TABLE provider_sync (
	provider    TEXT NOT NULL,
	scope       TEXT NOT NULL,
	last_run_at BIGINT NOT NULL,
	PRIMARY KEY (provider, scope)
);
