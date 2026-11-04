package catalog

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"strings"
	"time"
)

// Title metadata kinds. A season or episode row has a parent: its series, or
// its season's series for an episode.
const (
	TitleMovie   = "movie"
	TitleSeries  = "series"
	TitleSeason  = "season"
	TitleEpisode = "episode"
)

// IndexTitle is the IndexRef kind of a titles_metadata row.
const IndexTitle = "title"

// TitleMetadata is one titles_metadata row: a title as a remote provider
// describes it, held by no library. Library items link to it (metadata_id);
// rows no item links to are discovery rows.
type TitleMetadata struct {
	ID         string
	Kind       string // TitleMovie, TitleSeries, TitleSeason or TitleEpisode
	Provider   string
	ProviderID string
	ParentID   string // the series (or season) row; "" for movies and series

	Title               string
	OriginalTitle       string
	OriginalLanguage    string
	Year                int
	Date                string // release, first air or air date, ISO
	RuntimeS            int
	Status              string
	Overview            string
	Tagline             string
	Homepage            string
	ContentRating       string
	Adult               bool
	Genres              []string
	Keywords            []string
	ProductionCompanies []string
	ProductionCountries []string
	SpokenLanguages     []string
	Networks            []string
	CollectionName      string
	SeasonNumber        int
	EpisodeNumber       int
	PosterURL           string // the provider's image URL
	Popularity          float64
	// Detailed is true when the row was filled from a details call. A search
	// result (Detailed false) never overwrites a detailed row.
	Detailed  bool
	FetchedAt time.Time

	Aliases []TitleAlias
}

// TitleAlias is an alternative title or a translation of a title.
type TitleAlias struct {
	Language string // ISO 639-1; set for translations
	Country  string // ISO 3166-1; set for alternative titles
	Type     string
	Text     string
}

const titleCols = "id, kind, provider, provider_id, parent_id, title, original_title, original_language, " +
	"year, date, runtime_s, status, overview, tagline, homepage, content_rating, adult, genres, keywords, " +
	"production_companies, production_countries, spoken_languages, networks, collection_name, " +
	"season_number, episode_number, poster_url, popularity, detailed, fetched_at"

func scanTitle(row scanner) (TitleMetadata, error) {
	var (
		t                                                   TitleMetadata
		parent, orig, lang, date, status, overview, tagline sql.NullString
		homepage, rating, collection, poster                sql.NullString
		genres, keywords, companies, countries, langs, nets sql.NullString
		year, runtime, season, episode                      sql.NullInt64
		popularity                                          sql.NullFloat64
		fetched                                             int64
	)
	err := row.Scan(&t.ID, &t.Kind, &t.Provider, &t.ProviderID, &parent, &t.Title, &orig, &lang,
		&year, &date, &runtime, &status, &overview, &tagline, &homepage, &rating, &t.Adult, &genres, &keywords,
		&companies, &countries, &langs, &nets, &collection, &season, &episode, &poster, &popularity, &t.Detailed, &fetched)
	if err != nil {
		return t, err
	}
	t.ParentID, t.OriginalTitle, t.OriginalLanguage, t.Date = parent.String, orig.String, lang.String, date.String
	t.Status, t.Overview, t.Tagline, t.Homepage = status.String, overview.String, tagline.String, homepage.String
	t.ContentRating, t.CollectionName, t.PosterURL = rating.String, collection.String, poster.String
	t.Year, t.RuntimeS = int(year.Int64), int(runtime.Int64)
	t.SeasonNumber, t.EpisodeNumber = int(season.Int64), int(episode.Int64)
	t.Popularity = popularity.Float64
	t.FetchedAt = time.UnixMilli(fetched)
	for _, f := range []struct {
		src sql.NullString
		dst *[]string
	}{
		{genres, &t.Genres}, {keywords, &t.Keywords}, {companies, &t.ProductionCompanies},
		{countries, &t.ProductionCountries}, {langs, &t.SpokenLanguages}, {nets, &t.Networks},
	} {
		if *f.dst, err = parseList(f.src); err != nil {
			return t, fmt.Errorf("decode list: %w", err)
		}
	}
	return t, nil
}

func validTitleKind(k string) bool {
	return k == TitleMovie || k == TitleSeries || k == TitleSeason || k == TitleEpisode
}

// UpsertTitleMetadata inserts t, or updates the row with the same provider
// and provider id, and fills t.ID. A row from a search result (t.Detailed
// false) does not overwrite a detailed row: only its popularity and poster
// are refreshed. Aliases replace the stored ones when t is detailed.
func (s *Store) UpsertTitleMetadata(ctx context.Context, t *TitleMetadata) error {
	if !validTitleKind(t.Kind) || t.Provider == "" || t.ProviderID == "" || t.Title == "" {
		return fmt.Errorf("catalog: upsert title metadata: kind, provider, provider id and title are required")
	}
	if t.FetchedAt.IsZero() {
		t.FetchedAt = s.now()
	}
	return s.inTx(ctx, func(tx *sql.Tx) error {
		var existing string
		var detailed bool
		err := tx.QueryRowContext(ctx, s.q("SELECT id, detailed FROM titles_metadata WHERE provider = ? AND provider_id = ?"),
			t.Provider, t.ProviderID).Scan(&existing, &detailed)
		switch {
		case errors.Is(err, sql.ErrNoRows):
			if t.ID == "" {
				t.ID = newID()
			}
			_, err = tx.ExecContext(ctx, s.q(`INSERT INTO titles_metadata (`+titleCols+`)
				VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`),
				t.ID, t.Kind, t.Provider, t.ProviderID, strOrNil(t.ParentID), t.Title, strOrNil(t.OriginalTitle),
				strOrNil(t.OriginalLanguage), intOrNil(t.Year), strOrNil(t.Date), intOrNil(t.RuntimeS), strOrNil(t.Status),
				strOrNil(t.Overview), strOrNil(t.Tagline), strOrNil(t.Homepage), strOrNil(t.ContentRating), t.Adult,
				listJSON(t.Genres), listJSON(t.Keywords), listJSON(t.ProductionCompanies), listJSON(t.ProductionCountries),
				listJSON(t.SpokenLanguages), listJSON(t.Networks), strOrNil(t.CollectionName), intOrNil(t.SeasonNumber),
				intOrNil(t.EpisodeNumber), strOrNil(t.PosterURL), t.Popularity, t.Detailed, t.FetchedAt.UnixMilli())
			if err != nil {
				return err
			}
		case err != nil:
			return err
		case detailed && !t.Detailed:
			t.ID = existing
			_, err = tx.ExecContext(ctx, s.q(`UPDATE titles_metadata SET popularity = ?,
				poster_url = COALESCE(poster_url, ?) WHERE id = ?`), t.Popularity, strOrNil(t.PosterURL), t.ID)
			return err
		default:
			t.ID = existing
			_, err = tx.ExecContext(ctx, s.q(`UPDATE titles_metadata SET kind = ?, parent_id = ?, title = ?,
				original_title = ?, original_language = ?, year = ?, date = ?, runtime_s = ?, status = ?, overview = ?,
				tagline = ?, homepage = ?, content_rating = ?, adult = ?, genres = ?, keywords = ?,
				production_companies = ?, production_countries = ?, spoken_languages = ?, networks = ?,
				collection_name = ?, season_number = ?, episode_number = ?, poster_url = ?, popularity = ?,
				detailed = ?, fetched_at = ? WHERE id = ?`),
				t.Kind, strOrNil(t.ParentID), t.Title, strOrNil(t.OriginalTitle), strOrNil(t.OriginalLanguage),
				intOrNil(t.Year), strOrNil(t.Date), intOrNil(t.RuntimeS), strOrNil(t.Status), strOrNil(t.Overview),
				strOrNil(t.Tagline), strOrNil(t.Homepage), strOrNil(t.ContentRating), t.Adult, listJSON(t.Genres),
				listJSON(t.Keywords), listJSON(t.ProductionCompanies), listJSON(t.ProductionCountries),
				listJSON(t.SpokenLanguages), listJSON(t.Networks), strOrNil(t.CollectionName), intOrNil(t.SeasonNumber),
				intOrNil(t.EpisodeNumber), strOrNil(t.PosterURL), t.Popularity, t.Detailed, t.FetchedAt.UnixMilli(), t.ID)
			if err != nil {
				return err
			}
		}
		if !t.Detailed {
			return s.reindex(ctx, tx, s.titleRefs(ctx, tx, t.ID)...)
		}
		if _, err := tx.ExecContext(ctx, s.q("DELETE FROM title_aliases WHERE title_id = ?"), t.ID); err != nil {
			return err
		}
		for _, a := range t.Aliases {
			if strings.TrimSpace(a.Text) == "" {
				continue
			}
			if _, err := tx.ExecContext(ctx, s.q(`INSERT INTO title_aliases (title_id, language, country, type, text)
				VALUES (?, ?, ?, ?, ?)`), t.ID, a.Language, a.Country, a.Type, a.Text); err != nil {
				return err
			}
		}
		return s.reindex(ctx, tx, s.titleRefs(ctx, tx, t.ID)...)
	})
}

// titleRefs is the reindex set after a titles_metadata row changes: the row
// itself (its discovery entry) and every library item linked to it, whose
// entries carry its aliases.
func (s *Store) titleRefs(ctx context.Context, tx *sql.Tx, id string) []IndexRef {
	refs := []IndexRef{{Kind: IndexTitle, ID: id}}
	if s.index == nil {
		return refs
	}
	for _, src := range []struct{ kind, table string }{
		{OwnerMovie, "movies"}, {OwnerSeries, "series"}, {OwnerEpisode, "episodes"},
	} {
		rows, err := tx.QueryContext(ctx, s.q("SELECT id FROM "+src.table+" WHERE metadata_id = ?"), id)
		if err != nil {
			continue
		}
		for rows.Next() {
			var item string
			if rows.Scan(&item) == nil {
				refs = append(refs, IndexRef{Kind: src.kind, ID: item})
			}
		}
		rows.Close()
	}
	return refs
}

// GetTitleMetadata returns one titles_metadata row with its aliases.
func (s *Store) GetTitleMetadata(ctx context.Context, id string) (TitleMetadata, error) {
	t, err := scanTitle(s.conn.QueryRowContext(ctx, s.q("SELECT "+titleCols+" FROM titles_metadata WHERE id = ?"), id))
	if errors.Is(err, sql.ErrNoRows) {
		return TitleMetadata{}, ErrNotFound
	}
	if err != nil {
		return TitleMetadata{}, fmt.Errorf("catalog: get title metadata: %w", err)
	}
	rows, err := s.conn.QueryContext(ctx, s.q(`SELECT language, country, type, text FROM title_aliases
		WHERE title_id = ? ORDER BY language, country, text`), id)
	if err != nil {
		return TitleMetadata{}, fmt.Errorf("catalog: get title aliases: %w", err)
	}
	defer rows.Close()
	for rows.Next() {
		var a TitleAlias
		if err := rows.Scan(&a.Language, &a.Country, &a.Type, &a.Text); err != nil {
			return TitleMetadata{}, fmt.Errorf("catalog: get title aliases: %w", err)
		}
		t.Aliases = append(t.Aliases, a)
	}
	return t, rows.Err()
}

// TitleMetadataByProvider returns the row of (provider, providerID).
func (s *Store) TitleMetadataByProvider(ctx context.Context, provider, providerID string) (TitleMetadata, error) {
	var id string
	err := s.conn.QueryRowContext(ctx, s.q("SELECT id FROM titles_metadata WHERE provider = ? AND provider_id = ?"),
		provider, providerID).Scan(&id)
	if errors.Is(err, sql.ErrNoRows) {
		return TitleMetadata{}, ErrNotFound
	}
	if err != nil {
		return TitleMetadata{}, fmt.Errorf("catalog: title metadata by provider: %w", err)
	}
	return s.GetTitleMetadata(ctx, id)
}

// TitleLink is a library item linked to a titles_metadata row.
type TitleLink struct {
	OwnerKind string
	OwnerID   string
	LibraryID string
}

// TitleLinks lists the library items linked to the metadata row id.
func (s *Store) TitleLinks(ctx context.Context, id string) ([]TitleLink, error) {
	rows, err := s.conn.QueryContext(ctx, s.q(`
		SELECT 'movie', id, library_id FROM movies WHERE metadata_id = ?
		UNION ALL SELECT 'series', id, library_id FROM series WHERE metadata_id = ?
		UNION ALL SELECT 'episode', e.id, s.library_id FROM episodes e JOIN series s ON s.id = e.series_id
			WHERE e.metadata_id = ?`), id, id, id)
	if err != nil {
		return nil, fmt.Errorf("catalog: title links: %w", err)
	}
	defer rows.Close()
	var out []TitleLink
	for rows.Next() {
		var l TitleLink
		if err := rows.Scan(&l.OwnerKind, &l.OwnerID, &l.LibraryID); err != nil {
			return nil, fmt.Errorf("catalog: title links: %w", err)
		}
		out = append(out, l)
	}
	return out, rows.Err()
}

// LinkMetadata points a movie, series, season or episode at a titles_metadata
// row ("" unlinks it).
func (s *Store) LinkMetadata(ctx context.Context, ownerKind, ownerID, metadataID string) error {
	table := map[string]string{OwnerMovie: "movies", OwnerSeries: "series", OwnerSeason: "seasons", OwnerEpisode: "episodes"}[ownerKind]
	if table == "" {
		return fmt.Errorf("catalog: link metadata: unknown owner kind %q", ownerKind)
	}
	refs := []IndexRef{{Kind: ownerKind, ID: ownerID}}
	if ownerKind == OwnerSeason {
		refs = nil
	}
	err := s.inTx(ctx, func(tx *sql.Tx) error {
		var previous sql.NullString
		err := tx.QueryRowContext(ctx, s.q("SELECT metadata_id FROM "+table+" WHERE id = ?"), ownerID).Scan(&previous)
		if errors.Is(err, sql.ErrNoRows) {
			return ErrNotFound
		}
		if err != nil {
			return err
		}
		if _, err := tx.ExecContext(ctx, s.q("UPDATE "+table+" SET metadata_id = ? WHERE id = ?"),
			strOrNil(metadataID), ownerID); err != nil {
			return err
		}
		// Discovery entries depend on links: refresh the old and new rows.
		for _, id := range []string{previous.String, metadataID} {
			if id != "" {
				refs = append(refs, IndexRef{Kind: IndexTitle, ID: id})
			}
		}
		return s.reindex(ctx, tx, refs...)
	})
	if errors.Is(err, ErrNotFound) {
		return err
	}
	if err != nil {
		return fmt.Errorf("catalog: link metadata: %w", err)
	}
	return nil
}

// BackfillTitleMetadata creates titles_metadata rows for matched movies and
// series that have a provider id but no link yet (catalogs from before
// migration 0008), from the item's own columns, and links them. It returns how
// many items it linked. Running it again links nothing new.
func (s *Store) BackfillTitleMetadata(ctx context.Context, provider string) (int, error) {
	linked := 0
	for _, kind := range []string{OwnerMovie, OwnerSeries} {
		table := map[string]string{OwnerMovie: "movies", OwnerSeries: "series"}[kind]
		rows, err := s.conn.QueryContext(ctx, s.q(`SELECT i.id, x.external_id FROM `+table+` i
			JOIN external_ids x ON x.owner_kind = ? AND x.owner_id = i.id AND x.provider = ?
			WHERE i.metadata_id IS NULL AND i.match_status <> ?`), kind, provider, MatchUnmatched)
		if err != nil {
			return linked, fmt.Errorf("catalog: backfill title metadata: %w", err)
		}
		type pending struct{ id, external string }
		var todo []pending
		for rows.Next() {
			var p pending
			if err := rows.Scan(&p.id, &p.external); err != nil {
				rows.Close()
				return linked, fmt.Errorf("catalog: backfill title metadata: %w", err)
			}
			todo = append(todo, p)
		}
		rows.Close()
		for _, p := range todo {
			t := TitleMetadata{Kind: kind, Provider: provider, ProviderID: p.external, Detailed: true}
			if kind == OwnerMovie {
				m, err := s.GetMovie(ctx, p.id)
				if err != nil {
					return linked, err
				}
				t.Title, t.OriginalTitle, t.OriginalLanguage, t.Year, t.Date = m.Title, m.OriginalTitle, m.OriginalLanguage, m.Year, m.ReleaseDate
				t.RuntimeS, t.Status, t.Overview, t.Tagline, t.Homepage = m.RuntimeS, m.Status, m.Overview, m.Tagline, m.Homepage
				t.ContentRating, t.Adult, t.Genres, t.Keywords = m.ContentRating, m.Adult, m.Genres, m.Keywords
				t.ProductionCompanies, t.ProductionCountries, t.SpokenLanguages = m.ProductionCompanies, m.ProductionCountries, m.SpokenLanguages
				t.CollectionName = m.CollectionName
			} else {
				ser, err := s.GetSeries(ctx, p.id)
				if err != nil {
					return linked, err
				}
				t.Title, t.OriginalTitle, t.OriginalLanguage, t.Year, t.Date = ser.Title, ser.OriginalTitle, ser.OriginalLanguage, ser.Year, ser.FirstAirDate
				t.Status, t.Overview, t.Tagline, t.Homepage = ser.Status, ser.Overview, ser.Tagline, ser.Homepage
				t.ContentRating, t.Adult, t.Genres, t.Keywords = ser.ContentRating, ser.Adult, ser.Genres, ser.Keywords
				t.ProductionCompanies, t.ProductionCountries, t.SpokenLanguages = ser.ProductionCompanies, ser.ProductionCountries, ser.SpokenLanguages
				t.Networks = ser.Networks
			}
			// An existing row (the same title in another library) is kept as
			// it is; only a missing one is created from this item.
			existing, err := s.TitleMetadataByProvider(ctx, provider, p.external)
			switch {
			case err == nil:
				t.ID = existing.ID
			case errors.Is(err, ErrNotFound):
				if err := s.UpsertTitleMetadata(ctx, &t); err != nil {
					return linked, err
				}
			default:
				return linked, err
			}
			if err := s.LinkMetadata(ctx, kind, p.id, t.ID); err != nil {
				return linked, err
			}
			linked++
		}
	}
	return linked, nil
}

// StaleTitles splits the movie and series titles_metadata rows fetched before
// the cutoff into the library items to refresh (linked rows) and the ids of
// unlinked rows, which are discovery rows no library holds.
func (s *Store) StaleTitles(ctx context.Context, before time.Time) (linked []TitleLink, unlinked []string, err error) {
	rows, err := s.conn.QueryContext(ctx, s.q(`SELECT t.id,
		(SELECT m.id FROM movies m WHERE m.metadata_id = t.id ORDER BY m.id LIMIT 1),
		(SELECT r.id FROM series r WHERE r.metadata_id = t.id ORDER BY r.id LIMIT 1)
		FROM titles_metadata t WHERE t.kind IN (?, ?) AND t.fetched_at < ? ORDER BY t.id`),
		TitleMovie, TitleSeries, before.UnixMilli())
	if err != nil {
		return nil, nil, fmt.Errorf("catalog: stale titles: %w", err)
	}
	defer rows.Close()
	for rows.Next() {
		var id string
		var movie, series sql.NullString
		if err := rows.Scan(&id, &movie, &series); err != nil {
			return nil, nil, fmt.Errorf("catalog: stale titles: %w", err)
		}
		switch {
		case movie.Valid:
			linked = append(linked, TitleLink{OwnerKind: OwnerMovie, OwnerID: movie.String})
		case series.Valid:
			linked = append(linked, TitleLink{OwnerKind: OwnerSeries, OwnerID: series.String})
		default:
			unlinked = append(unlinked, id)
		}
	}
	return linked, unlinked, rows.Err()
}

// DeleteTitleMetadata deletes titles_metadata rows (their season and episode
// rows go with them) that no library item links to, and their index entries.
// It returns how many it deleted; a row that became linked is kept.
func (s *Store) DeleteTitleMetadata(ctx context.Context, ids []string) (int, error) {
	deleted := 0
	for _, id := range ids {
		err := s.inTx(ctx, func(tx *sql.Tx) error {
			res, err := tx.ExecContext(ctx, s.q(`DELETE FROM titles_metadata WHERE id = ?
				AND NOT EXISTS (SELECT 1 FROM movies WHERE metadata_id = ?)
				AND NOT EXISTS (SELECT 1 FROM series WHERE metadata_id = ?)`), id, id, id)
			if err != nil {
				return err
			}
			if n, _ := res.RowsAffected(); n > 0 {
				deleted++
			}
			return nil
		}, IndexRef{Kind: IndexTitle, ID: id})
		if err != nil {
			return deleted, fmt.Errorf("catalog: delete title metadata: %w", err)
		}
	}
	return deleted, nil
}
