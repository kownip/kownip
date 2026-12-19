-- The series each user follows in their calendar. A row stays when the user
-- loses the library, so the series shows again when access comes back.
CREATE TABLE calendar_series (
	user_id   TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
	series_id TEXT NOT NULL REFERENCES series (id) ON DELETE CASCADE,
	added_at  BIGINT NOT NULL,
	PRIMARY KEY (user_id, series_id)
);
CREATE INDEX calendar_series_series ON calendar_series (series_id);

-- The episodes of a series in a range of air dates, and its next episode,
-- without reading every episode of the series.
CREATE INDEX episodes_series_air_date ON episodes (series_id, air_date);
