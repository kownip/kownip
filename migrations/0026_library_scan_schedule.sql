-- A library's scan schedule as text: an interval such as `6h0m0s`, a cron
-- schedule such as `0 3 * * *`, or empty for the interval in scan_interval_s.
-- scan_interval_s keeps the interval in seconds, and is 0 for cron or manual.
ALTER TABLE libraries ADD COLUMN scan_schedule TEXT NOT NULL DEFAULT '';
UPDATE libraries SET scan_schedule = scan_interval_s || 's' WHERE scan_interval_s > 0;
