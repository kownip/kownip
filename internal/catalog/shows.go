package catalog

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"slices"
	"strings"
	"time"
)

// --- series ------------------------------------------------------------

// seriesCols lists the series columns written on insert.
const seriesCols = "id, library_id, title, sort_title, year, match_status, added_at, updated_at, " +
	"original_title, original_language, first_air_date, status, overview, tagline, homepage, " +
	"content_rating, adult, ratings, genres, keywords, production_companies, production_countries, " +
	"spoken_languages, networks, locked_fields, metadata_updated_at"

const seriesSelectCols = seriesCols + ", metadata_id"

func scanSeries(row scanner) (Series, error) {
	var (
		ser                               Series
		year, meta                        sql.NullInt64
		added, updated                    int64
		origTitle, origLang, firstAir     sql.NullString
		stat, overview, tagline, homepage sql.NullString
		rating, ratings, genres, keywords sql.NullString
		companies, countries, languages   sql.NullString
		networks, locked, metadataID      sql.NullString
	)
	err := row.Scan(&ser.ID, &ser.LibraryID, &ser.Title, &ser.SortTitle, &year, &ser.MatchStatus, &added, &updated,
		&origTitle, &origLang, &firstAir, &stat, &overview, &tagline, &homepage,
		&rating, &ser.Adult, &ratings, &genres, &keywords, &companies, &countries,
		&languages, &networks, &locked, &meta, &metadataID)
	if err != nil {
		return ser, err
	}
	ser.Year = int(year.Int64)
	ser.MetadataID = metadataID.String
	ser.AddedAt = time.UnixMilli(added)
	ser.UpdatedAt = time.UnixMilli(updated)
	ser.OriginalTitle, ser.OriginalLanguage, ser.FirstAirDate = origTitle.String, origLang.String, firstAir.String
	ser.Status, ser.Overview, ser.Tagline, ser.Homepage = stat.String, overview.String, tagline.String, homepage.String
	ser.ContentRating = rating.String
	if ratings.Valid && ratings.String != "" {
		ser.Ratings = json.RawMessage(ratings.String)
	}
	ser.MetadataUpdatedAt = fromMs(meta)
	for _, f := range []struct {
		src sql.NullString
		dst *[]string
	}{
		{genres, &ser.Genres}, {keywords, &ser.Keywords}, {companies, &ser.ProductionCompanies},
		{countries, &ser.ProductionCountries}, {languages, &ser.SpokenLanguages},
		{networks, &ser.Networks}, {locked, &ser.LockedFields},
	} {
		if *f.dst, err = parseList(f.src); err != nil {
			return ser, fmt.Errorf("decode list: %w", err)
		}
	}
	return ser, nil
}

// CreateSeries inserts ser, filling ID, MatchStatus and the timestamps.
func (s *Store) CreateSeries(ctx context.Context, ser *Series) error {
	if ser.ID == "" {
		ser.ID = newID()
	}
	if ser.MatchStatus == "" {
		ser.MatchStatus = MatchUnmatched
	}
	ser.AddedAt = s.now()
	ser.UpdatedAt = ser.AddedAt
	err := s.inTx(ctx, func(tx *sql.Tx) error {
		_, err := tx.ExecContext(ctx, s.q(`INSERT INTO series
		(`+seriesCols+`, rating) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`),
			ser.ID, ser.LibraryID, ser.Title, ser.SortTitle, intOrNil(ser.Year), ser.MatchStatus,
			ser.AddedAt.UnixMilli(), ser.UpdatedAt.UnixMilli(),
			strOrNil(ser.OriginalTitle), strOrNil(ser.OriginalLanguage), strOrNil(ser.FirstAirDate),
			strOrNil(ser.Status), strOrNil(ser.Overview), strOrNil(ser.Tagline), strOrNil(ser.Homepage),
			strOrNil(ser.ContentRating), ser.Adult, ratingsOrNil(ser.Ratings), listJSON(ser.Genres),
			listJSON(ser.Keywords), listJSON(ser.ProductionCompanies), listJSON(ser.ProductionCountries),
			listJSON(ser.SpokenLanguages), listJSON(ser.Networks), listJSON(ser.LockedFields),
			msOrNil(ser.MetadataUpdatedAt), ratingScore(ser.Ratings))
		if err != nil {
			return err
		}
		return s.touchLibrary(ctx, tx, ser.LibraryID)
	}, IndexRef{Kind: OwnerSeries, ID: ser.ID})
	if err != nil {
		return fmt.Errorf("catalog: create series: %w", err)
	}
	return nil
}

func (s *Store) GetSeries(ctx context.Context, id string) (Series, error) {
	ser, err := scanSeries(s.conn.QueryRowContext(ctx,
		s.q("SELECT "+seriesSelectCols+" FROM series WHERE id = ?"), id))
	if errors.Is(err, sql.ErrNoRows) {
		return Series{}, ErrNotFound
	}
	if err != nil {
		return Series{}, fmt.Errorf("catalog: get series: %w", err)
	}
	return ser, nil
}

// FindSeries returns the oldest series in the library with the same title
// (case-insensitive) and year; year 0 matches series without a year.
func (s *Store) FindSeries(ctx context.Context, libraryID, title string, year int) (Series, error) {
	query := "SELECT " + seriesSelectCols + " FROM series WHERE library_id = ? AND LOWER(title) = LOWER(?)"
	args := []any{libraryID, title}
	if year == 0 {
		query += " AND year IS NULL"
	} else {
		query += " AND year = ?"
		args = append(args, year)
	}
	query += " ORDER BY added_at, id LIMIT 1"
	ser, err := scanSeries(s.conn.QueryRowContext(ctx, s.q(query), args...))
	if errors.Is(err, sql.ErrNoRows) {
		return Series{}, ErrNotFound
	}
	if err != nil {
		return Series{}, fmt.Errorf("catalog: find series: %w", err)
	}
	return ser, nil
}

// ListSeries returns every series of the library ordered by sort title, then id.
func (s *Store) ListSeries(ctx context.Context, libraryID string) ([]Series, error) {
	rows, err := s.conn.QueryContext(ctx, s.q("SELECT "+seriesSelectCols+
		" FROM series WHERE library_id = ? ORDER BY "+s.sortCol()+", id"), libraryID)
	if err != nil {
		return nil, fmt.Errorf("catalog: list series: %w", err)
	}
	defer rows.Close()
	var out []Series
	for rows.Next() {
		ser, err := scanSeries(rows)
		if err != nil {
			return nil, fmt.Errorf("catalog: list series: %w", err)
		}
		out = append(out, ser)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("catalog: list series: %w", err)
	}
	return out, nil
}

// SeriesCursor marks a position in the (sort_title, id) order.
type SeriesCursor struct{ SortTitle, ID string }

// SeriesQuery selects one page of a library's series. The zero Search and a
// nil After mean no filter and the first page.
type SeriesQuery struct {
	LibraryID string
	Search    string        // "" = no filter; see titleSearch
	After     *SeriesCursor // nil = from the start; results are strictly after it
	Limit     int           // max rows returned
}

// SeriesListing is a series plus flags computed in the same query.
type SeriesListing struct {
	Series
	Playable  bool // at least one live episode file has been probed
	HasPoster bool // a poster image record exists
}

// ListSeriesPage returns one keyset page of series that still have a live
// episode file, ordered by sort_title then id. Limit <= 0 returns no rows.
func (s *Store) ListSeriesPage(ctx context.Context, q SeriesQuery) ([]SeriesListing, error) {
	if q.Limit <= 0 {
		return nil, nil
	}
	query := "SELECT " + seriesSelectCols + `,
		EXISTS (SELECT 1 FROM episodes e
			JOIN video_files f ON f.owner_id = e.id
			WHERE e.series_id = series.id AND f.owner_kind = ?
			  AND f.removed_at IS NULL AND f.probed_at IS NOT NULL),
		EXISTS (SELECT 1 FROM images i
			WHERE i.owner_kind = ? AND i.owner_id = series.id AND i.kind = ?)
		FROM series
		WHERE library_id = ?
		  AND EXISTS (SELECT 1 FROM episodes e
			JOIN video_files f ON f.owner_id = e.id
			WHERE e.series_id = series.id AND f.owner_kind = ? AND f.removed_at IS NULL)`
	args := []any{OwnerEpisode, OwnerSeries, ImagePoster, q.LibraryID, OwnerEpisode}
	if q.Search != "" {
		clause, clauseArgs := s.titleSearch(OwnerSeries, q.LibraryID, q.Search)
		query += " AND " + clause
		args = append(args, clauseArgs...)
	}
	if q.After != nil {
		col := s.sortCol()
		query += " AND (" + col + " > ? OR (" + col + " = ? AND id > ?))"
		args = append(args, q.After.SortTitle, q.After.SortTitle, q.After.ID)
	}
	query += " ORDER BY " + s.sortCol() + ", id LIMIT ?"
	args = append(args, q.Limit)

	rows, err := s.conn.QueryContext(ctx, s.q(query), args...)
	if err != nil {
		return nil, fmt.Errorf("catalog: list series page: %w", err)
	}
	defer rows.Close()
	var out []SeriesListing
	for rows.Next() {
		var l SeriesListing
		ser, err := scanSeries(listingScanner{row: rows, playable: &l.Playable, poster: &l.HasPoster})
		if err != nil {
			return nil, fmt.Errorf("catalog: list series page: %w", err)
		}
		l.Series = ser
		out = append(out, l)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("catalog: list series page: %w", err)
	}
	return out, nil
}

// --- seasons -----------------------------------------------------------

const seasonCols = "id, series_id, number, title, overview, air_date, added_at, updated_at"

func scanSeason(row scanner) (Season, error) {
	var (
		season               Season
		title, overview, air sql.NullString
		added, updated       int64
	)
	err := row.Scan(&season.ID, &season.SeriesID, &season.Number, &title, &overview, &air, &added, &updated)
	if err != nil {
		return season, err
	}
	season.Title, season.Overview, season.AirDate = title.String, overview.String, air.String
	season.AddedAt = time.UnixMilli(added)
	season.UpdatedAt = time.UnixMilli(updated)
	return season, nil
}

// CreateSeason inserts season, filling ID and the timestamps.
func (s *Store) CreateSeason(ctx context.Context, season *Season) error {
	if season.ID == "" {
		season.ID = newID()
	}
	season.AddedAt = s.now()
	season.UpdatedAt = season.AddedAt
	_, err := s.conn.ExecContext(ctx, s.q(`INSERT INTO seasons (`+seasonCols+`)
		VALUES (?, ?, ?, ?, ?, ?, ?, ?)`),
		season.ID, season.SeriesID, season.Number, strOrNil(season.Title), strOrNil(season.Overview),
		strOrNil(season.AirDate), season.AddedAt.UnixMilli(), season.UpdatedAt.UnixMilli())
	if err != nil {
		return fmt.Errorf("catalog: create season: %w", err)
	}
	return nil
}

func (s *Store) GetSeason(ctx context.Context, id string) (Season, error) {
	season, err := scanSeason(s.conn.QueryRowContext(ctx,
		s.q("SELECT "+seasonCols+" FROM seasons WHERE id = ?"), id))
	if errors.Is(err, sql.ErrNoRows) {
		return Season{}, ErrNotFound
	}
	if err != nil {
		return Season{}, fmt.Errorf("catalog: get season: %w", err)
	}
	return season, nil
}

// FindSeason returns the season with the given number; ErrNotFound when the
// series has no such season.
func (s *Store) FindSeason(ctx context.Context, seriesID string, number int) (Season, error) {
	season, err := scanSeason(s.conn.QueryRowContext(ctx,
		s.q("SELECT "+seasonCols+" FROM seasons WHERE series_id = ? AND number = ?"), seriesID, number))
	if errors.Is(err, sql.ErrNoRows) {
		return Season{}, ErrNotFound
	}
	if err != nil {
		return Season{}, fmt.Errorf("catalog: find season: %w", err)
	}
	return season, nil
}

// ListSeasons returns the series' seasons ordered by number.
func (s *Store) ListSeasons(ctx context.Context, seriesID string) ([]Season, error) {
	rows, err := s.conn.QueryContext(ctx, s.q("SELECT "+seasonCols+
		" FROM seasons WHERE series_id = ? ORDER BY number"), seriesID)
	if err != nil {
		return nil, fmt.Errorf("catalog: list seasons: %w", err)
	}
	defer rows.Close()
	var out []Season
	for rows.Next() {
		season, err := scanSeason(rows)
		if err != nil {
			return nil, fmt.Errorf("catalog: list seasons: %w", err)
		}
		out = append(out, season)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("catalog: list seasons: %w", err)
	}
	return out, nil
}

// --- episodes ----------------------------------------------------------

const episodeCols = "id, season_id, series_id, number, absolute_number, title, overview, " +
	"air_date, runtime_s, match_status, locked_fields, metadata_updated_at, added_at, updated_at"

func scanEpisode(row scanner) (Episode, error) {
	var (
		ep                      Episode
		absolute, runtime, meta sql.NullInt64
		overview, air, locked   sql.NullString
		added, updated          int64
	)
	err := row.Scan(&ep.ID, &ep.SeasonID, &ep.SeriesID, &ep.Number, &absolute, &ep.Title, &overview,
		&air, &runtime, &ep.MatchStatus, &locked, &meta, &added, &updated)
	if err != nil {
		return ep, err
	}
	ep.AbsoluteNumber = int(absolute.Int64)
	ep.Overview, ep.AirDate = overview.String, air.String
	ep.RuntimeS = int(runtime.Int64)
	ep.MetadataUpdatedAt = fromMs(meta)
	ep.AddedAt = time.UnixMilli(added)
	ep.UpdatedAt = time.UnixMilli(updated)
	if ep.LockedFields, err = parseList(locked); err != nil {
		return ep, fmt.Errorf("decode list: %w", err)
	}
	return ep, nil
}

// SaveEpisode inserts ep when ep.ID is empty and updates it otherwise, filling
// ID, MatchStatus and the timestamps. An empty MatchStatus means unmatched.
func (s *Store) SaveEpisode(ctx context.Context, ep *Episode) error {
	if ep.ID == "" {
		ep.ID = newID()
		if ep.MatchStatus == "" {
			ep.MatchStatus = MatchUnmatched
		}
		ep.AddedAt = s.now()
		ep.UpdatedAt = ep.AddedAt
		err := s.inTx(ctx, func(tx *sql.Tx) error {
			_, err := tx.ExecContext(ctx, s.q(`INSERT INTO episodes (`+episodeCols+`)
			VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`),
				ep.ID, ep.SeasonID, ep.SeriesID, ep.Number, intOrNil(ep.AbsoluteNumber), ep.Title,
				strOrNil(ep.Overview), strOrNil(ep.AirDate), intOrNil(ep.RuntimeS), ep.MatchStatus,
				listJSON(ep.LockedFields), msOrNil(ep.MetadataUpdatedAt),
				ep.AddedAt.UnixMilli(), ep.UpdatedAt.UnixMilli())
			return err
		}, IndexRef{Kind: OwnerEpisode, ID: ep.ID})
		if err != nil {
			return fmt.Errorf("catalog: save episode: %w", err)
		}
		return nil
	}
	if ep.MatchStatus == "" {
		ep.MatchStatus = MatchUnmatched
	}
	ep.UpdatedAt = s.now()
	err := s.inTx(ctx, func(tx *sql.Tx) error {
		res, err := tx.ExecContext(ctx, s.q(`UPDATE episodes SET
		season_id = ?, series_id = ?, number = ?, absolute_number = ?, title = ?, overview = ?,
		air_date = ?, runtime_s = ?, match_status = ?, locked_fields = ?, metadata_updated_at = ?,
		updated_at = ?
		WHERE id = ?`),
			ep.SeasonID, ep.SeriesID, ep.Number, intOrNil(ep.AbsoluteNumber), ep.Title,
			strOrNil(ep.Overview), strOrNil(ep.AirDate), intOrNil(ep.RuntimeS), ep.MatchStatus,
			listJSON(ep.LockedFields), msOrNil(ep.MetadataUpdatedAt), ep.UpdatedAt.UnixMilli(), ep.ID)
		if err != nil {
			return err
		}
		if n, _ := res.RowsAffected(); n == 0 {
			return ErrNotFound
		}
		return nil
	}, IndexRef{Kind: OwnerEpisode, ID: ep.ID})
	if errors.Is(err, ErrNotFound) {
		return err
	}
	if err != nil {
		return fmt.Errorf("catalog: save episode: %w", err)
	}
	return nil
}

func (s *Store) GetEpisode(ctx context.Context, id string) (Episode, error) {
	ep, err := scanEpisode(s.conn.QueryRowContext(ctx,
		s.q("SELECT "+episodeCols+" FROM episodes WHERE id = ?"), id))
	if errors.Is(err, sql.ErrNoRows) {
		return Episode{}, ErrNotFound
	}
	if err != nil {
		return Episode{}, fmt.Errorf("catalog: get episode: %w", err)
	}
	return ep, nil
}

// FindEpisode returns the episode with the given number in the season.
func (s *Store) FindEpisode(ctx context.Context, seasonID string, number int) (Episode, error) {
	ep, err := scanEpisode(s.conn.QueryRowContext(ctx,
		s.q("SELECT "+episodeCols+" FROM episodes WHERE season_id = ? AND number = ?"), seasonID, number))
	if errors.Is(err, sql.ErrNoRows) {
		return Episode{}, ErrNotFound
	}
	if err != nil {
		return Episode{}, fmt.Errorf("catalog: find episode: %w", err)
	}
	return ep, nil
}

// ListEpisodes returns the season's episodes ordered by number.
func (s *Store) ListEpisodes(ctx context.Context, seasonID string) ([]Episode, error) {
	rows, err := s.conn.QueryContext(ctx, s.q("SELECT "+episodeCols+
		" FROM episodes WHERE season_id = ? ORDER BY number"), seasonID)
	if err != nil {
		return nil, fmt.Errorf("catalog: list episodes: %w", err)
	}
	defer rows.Close()
	var out []Episode
	for rows.Next() {
		ep, err := scanEpisode(rows)
		if err != nil {
			return nil, fmt.Errorf("catalog: list episodes: %w", err)
		}
		out = append(out, ep)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("catalog: list episodes: %w", err)
	}
	return out, nil
}

// ListEpisodeFiles returns the episode's live files ordered by rel_path.
func (s *Store) ListEpisodeFiles(ctx context.Context, episodeID string) ([]VideoFile, error) {
	rows, err := s.conn.QueryContext(ctx, s.q("SELECT "+fileCols+` FROM video_files
		WHERE owner_kind = ? AND owner_id = ? AND removed_at IS NULL ORDER BY rel_path`),
		OwnerEpisode, episodeID)
	if err != nil {
		return nil, fmt.Errorf("catalog: list episode files: %w", err)
	}
	defer rows.Close()
	var out []VideoFile
	for rows.Next() {
		f, err := scanFile(rows)
		if err != nil {
			return nil, fmt.Errorf("catalog: list episode files: %w", err)
		}
		out = append(out, f)
	}
	if err := rows.Err(); err != nil {
		return nil, fmt.Errorf("catalog: list episode files: %w", err)
	}
	return out, nil
}

// ListSeasonEpisodeFiles returns the live files of all episodes in a season.
func (s *Store) ListSeasonEpisodeFiles(ctx context.Context, seasonID string) ([]VideoFile, error) {
	rows, err := s.conn.QueryContext(ctx, s.q("SELECT "+fileCols+` FROM video_files
 WHERE owner_kind = ? AND removed_at IS NULL AND owner_id IN
 (SELECT id FROM episodes WHERE season_id = ?) ORDER BY rel_path`), OwnerEpisode, seasonID)
	if err != nil {
		return nil, fmt.Errorf("catalog: list season files: %w", err)
	}
	defer rows.Close()
	var out []VideoFile
	for rows.Next() {
		f, err := scanFile(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, f)
	}
	return out, rows.Err()
}

// --- series provider data ----------------------------------------------

// SaveSeriesProviderData inserts or replaces the raw payload for (series, provider).
func (s *Store) SaveSeriesProviderData(ctx context.Context, seriesID, provider string, fetchedAt time.Time, payload []byte) error {
	_, err := s.conn.ExecContext(ctx, s.q(`INSERT INTO series_provider_data (series_id, provider, fetched_at, payload)
		VALUES (?, ?, ?, ?)
		ON CONFLICT (series_id, provider) DO UPDATE SET fetched_at = excluded.fetched_at, payload = excluded.payload`),
		seriesID, provider, fetchedAt.UnixMilli(), string(payload))
	if err != nil {
		return fmt.Errorf("catalog: save series provider data: %w", err)
	}
	return nil
}

// SeriesProviderData returns the stored payload; ErrNotFound when absent.
func (s *Store) SeriesProviderData(ctx context.Context, seriesID, provider string) ([]byte, time.Time, error) {
	var (
		payload string
		at      int64
	)
	err := s.conn.QueryRowContext(ctx, s.q(
		"SELECT payload, fetched_at FROM series_provider_data WHERE series_id = ? AND provider = ?"),
		seriesID, provider).Scan(&payload, &at)
	if errors.Is(err, sql.ErrNoRows) {
		return nil, time.Time{}, ErrNotFound
	}
	if err != nil {
		return nil, time.Time{}, fmt.Errorf("catalog: series provider data: %w", err)
	}
	return []byte(payload), time.UnixMilli(at), nil
}

// --- series and episode metadata ---------------------------------------

// seriesUpdateColumn pairs a series column with the value taken from a
// SeriesUpdate.
type seriesUpdateColumn struct {
	name  string
	value func(u SeriesUpdate) any
}

// seriesUpdateColumns is the fixed list of provider-derived columns written by
// ApplySeriesMetadata. Column names never come from callers.
var seriesUpdateColumns = []seriesUpdateColumn{
	{"title", func(u SeriesUpdate) any { return u.Title }},
	{"sort_title", func(u SeriesUpdate) any { return u.SortTitle }},
	{"original_title", func(u SeriesUpdate) any { return strOrNil(u.OriginalTitle) }},
	{"original_language", func(u SeriesUpdate) any { return strOrNil(u.OriginalLanguage) }},
	{"year", func(u SeriesUpdate) any { return intOrNil(u.Year) }},
	{"first_air_date", func(u SeriesUpdate) any { return strOrNil(u.FirstAirDate) }},
	{"status", func(u SeriesUpdate) any { return strOrNil(u.Status) }},
	{"overview", func(u SeriesUpdate) any { return strOrNil(u.Overview) }},
	{"tagline", func(u SeriesUpdate) any { return strOrNil(u.Tagline) }},
	{"homepage", func(u SeriesUpdate) any { return strOrNil(u.Homepage) }},
	{"content_rating", func(u SeriesUpdate) any { return strOrNil(u.ContentRating) }},
	{"adult", func(u SeriesUpdate) any { return u.Adult }},
	{"ratings", func(u SeriesUpdate) any { return ratingsOrNil(u.Ratings) }},
	{"genres", func(u SeriesUpdate) any { return listJSON(u.Genres) }},
	{"keywords", func(u SeriesUpdate) any { return listJSON(u.Keywords) }},
	{"production_companies", func(u SeriesUpdate) any { return listJSON(u.ProductionCompanies) }},
	{"production_countries", func(u SeriesUpdate) any { return listJSON(u.ProductionCountries) }},
	{"spoken_languages", func(u SeriesUpdate) any { return listJSON(u.SpokenLanguages) }},
	{"networks", func(u SeriesUpdate) any { return listJSON(u.Networks) }},
}

// ApplySeriesMetadata writes u over the series' provider-derived columns except
// those named in its locked_fields, and stamps metadata_updated_at, updated_at
// and match_status.
func (s *Store) ApplySeriesMetadata(ctx context.Context, seriesID string, u SeriesUpdate) error {
	status := u.MatchStatus
	if status == "" {
		status = MatchMatched
	}
	if !validMatchStatus(status) {
		return fmt.Errorf("catalog: apply series metadata: invalid match status %q", status)
	}
	tx, err := s.conn.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("catalog: apply series metadata: %w", err)
	}
	defer tx.Rollback()

	var lockedRaw sql.NullString
	err = tx.QueryRowContext(ctx, s.q("SELECT locked_fields FROM series WHERE id = ?"), seriesID).Scan(&lockedRaw)
	if errors.Is(err, sql.ErrNoRows) {
		return ErrNotFound
	}
	if err != nil {
		return fmt.Errorf("catalog: apply series metadata: %w", err)
	}
	locked, err := parseList(lockedRaw)
	if err != nil {
		return fmt.Errorf("catalog: apply series metadata: locked fields: %w", err)
	}

	now := s.now().UnixMilli()
	sets := []string{"match_status = ?", "metadata_updated_at = ?", "updated_at = ?"}
	args := []any{status, now, now}
	for _, c := range seriesUpdateColumns {
		if slices.Contains(locked, c.name) {
			continue
		}
		sets = append(sets, c.name+" = ?")
		args = append(args, c.value(u))
	}
	if !slices.Contains(locked, "ratings") {
		sets = append(sets, "rating = ?")
		args = append(args, ratingScore(u.Ratings))
	}
	args = append(args, seriesID)
	if _, err := tx.ExecContext(ctx, s.q("UPDATE series SET "+strings.Join(sets, ", ")+" WHERE id = ?"), args...); err != nil {
		return fmt.Errorf("catalog: apply series metadata: %w", err)
	}
	if err := s.reindex(ctx, tx, IndexRef{Kind: OwnerSeries, ID: seriesID, Tree: true}); err != nil {
		return err
	}
	if err := s.touchRowLibrary(ctx, tx, "series", seriesID); err != nil {
		return err
	}
	if err := tx.Commit(); err != nil {
		return fmt.Errorf("catalog: apply series metadata: %w", err)
	}
	return nil
}

// SetSeriesLockedFields replaces the series' locked field names.
func (s *Store) SetSeriesLockedFields(ctx context.Context, seriesID string, fields []string) error {
	res, err := s.conn.ExecContext(ctx, s.q("UPDATE series SET locked_fields = ?, updated_at = ? WHERE id = ?"),
		listJSON(fields), s.now().UnixMilli(), seriesID)
	return expectOne(res, err, "set series locked fields")
}

// SetSeriesMatchStatus sets the series' match status.
func (s *Store) SetSeriesMatchStatus(ctx context.Context, seriesID, status string) error {
	if !validMatchStatus(status) {
		return fmt.Errorf("catalog: set series match status: invalid status %q", status)
	}
	return s.setMatchStatus(ctx, "series", OwnerSeries, seriesID, status, "set series match status")
}

// episodeUpdateColumn pairs an episodes column with the value taken from an
// EpisodeUpdate.
type episodeUpdateColumn struct {
	name  string
	value func(u EpisodeUpdate) any
}

// episodeUpdateColumns is the fixed list of provider-derived columns written by
// ApplyEpisodeMetadata. Column names never come from callers.
var episodeUpdateColumns = []episodeUpdateColumn{
	{"absolute_number", func(u EpisodeUpdate) any { return intOrNil(u.AbsoluteNumber) }},
	{"title", func(u EpisodeUpdate) any { return u.Title }},
	{"overview", func(u EpisodeUpdate) any { return strOrNil(u.Overview) }},
	{"air_date", func(u EpisodeUpdate) any { return strOrNil(u.AirDate) }},
	{"runtime_s", func(u EpisodeUpdate) any { return intOrNil(u.RuntimeS) }},
}

// ApplyEpisodeMetadata writes u over the episode's provider-derived columns
// except those named in its locked_fields, and stamps metadata_updated_at,
// updated_at and match_status.
func (s *Store) ApplyEpisodeMetadata(ctx context.Context, episodeID string, u EpisodeUpdate) error {
	status := u.MatchStatus
	if status == "" {
		status = MatchMatched
	}
	if !validMatchStatus(status) {
		return fmt.Errorf("catalog: apply episode metadata: invalid match status %q", status)
	}
	tx, err := s.conn.BeginTx(ctx, nil)
	if err != nil {
		return fmt.Errorf("catalog: apply episode metadata: %w", err)
	}
	defer tx.Rollback()

	var lockedRaw sql.NullString
	err = tx.QueryRowContext(ctx, s.q("SELECT locked_fields FROM episodes WHERE id = ?"), episodeID).Scan(&lockedRaw)
	if errors.Is(err, sql.ErrNoRows) {
		return ErrNotFound
	}
	if err != nil {
		return fmt.Errorf("catalog: apply episode metadata: %w", err)
	}
	locked, err := parseList(lockedRaw)
	if err != nil {
		return fmt.Errorf("catalog: apply episode metadata: locked fields: %w", err)
	}

	now := s.now().UnixMilli()
	sets := []string{"match_status = ?", "metadata_updated_at = ?", "updated_at = ?"}
	args := []any{status, now, now}
	for _, c := range episodeUpdateColumns {
		if slices.Contains(locked, c.name) {
			continue
		}
		sets = append(sets, c.name+" = ?")
		args = append(args, c.value(u))
	}
	args = append(args, episodeID)
	if _, err := tx.ExecContext(ctx, s.q("UPDATE episodes SET "+strings.Join(sets, ", ")+" WHERE id = ?"), args...); err != nil {
		return fmt.Errorf("catalog: apply episode metadata: %w", err)
	}
	if err := s.reindex(ctx, tx, IndexRef{Kind: OwnerEpisode, ID: episodeID}); err != nil {
		return err
	}
	if err := tx.Commit(); err != nil {
		return fmt.Errorf("catalog: apply episode metadata: %w", err)
	}
	return nil
}

// SetEpisodeLockedFields replaces the episode's locked field names.
func (s *Store) SetEpisodeLockedFields(ctx context.Context, episodeID string, fields []string) error {
	res, err := s.conn.ExecContext(ctx, s.q("UPDATE episodes SET locked_fields = ?, updated_at = ? WHERE id = ?"),
		listJSON(fields), s.now().UnixMilli(), episodeID)
	return expectOne(res, err, "set episode locked fields")
}

// SetEpisodeMatchStatus sets the episode's match status.
func (s *Store) SetEpisodeMatchStatus(ctx context.Context, episodeID, status string) error {
	if !validMatchStatus(status) {
		return fmt.Errorf("catalog: set episode match status: invalid status %q", status)
	}
	return s.setMatchStatus(ctx, "episodes", OwnerEpisode, episodeID, status, "set episode match status")
}
