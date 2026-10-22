package browse

import (
	"context"
	"errors"
	"net/http"
	"net/url"
	"time"
	"unicode/utf8"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
)

// --- series list -------------------------------------------------------

type seriesListItem struct {
	ID            string    `json:"id"`
	Title         string    `json:"title"`
	Year          int       `json:"year,omitempty"`
	ContentRating string    `json:"content_rating,omitempty"`
	Genres        []string  `json:"genres"`
	PosterURL     string    `json:"poster_url,omitempty"`
	Playable      bool      `json:"playable"`
	AddedAt       time.Time `json:"added_at"`
}

type seriesListResponse struct {
	Items      []seriesListItem `json:"items"`
	NextCursor *string          `json:"next_cursor"`
}

func (h *Handler) listSeries(w http.ResponseWriter, r *http.Request) error {
	libraryID := r.PathValue("id")
	query, err := url.ParseQuery(r.URL.RawQuery)
	if err != nil {
		return api.BadRequest("invalid_query_string", "the query string is malformed")
	}
	limit, err := parseLimit(query.Get("limit"))
	if err != nil {
		return err
	}
	var after *catalog.SeriesCursor
	if raw := query.Get("cursor"); raw != "" {
		sortTitle, id, err := decodeCursor(raw)
		if err != nil {
			return api.BadRequest("invalid_cursor", "cursor is malformed")
		}
		after = &catalog.SeriesCursor{SortTitle: sortTitle, ID: id}
	}
	search := query.Get("q")
	if utf8.RuneCountInString(search) > maxQueryLen {
		return api.BadRequest("invalid_query", "q must be at most %d characters", maxQueryLen)
	}

	if _, err := h.store.GetLibrary(r.Context(), libraryID); err != nil {
		if errors.Is(err, catalog.ErrNotFound) {
			return api.NotFound("library not found")
		}
		return err
	}

	// One extra row tells us whether another page exists.
	rows, err := h.store.ListSeriesPage(r.Context(), catalog.SeriesQuery{
		LibraryID: libraryID,
		Search:    search,
		After:     after,
		Limit:     limit + 1,
	})
	if err != nil {
		return err
	}
	var next *string
	if len(rows) > limit {
		rows = rows[:limit]
		last := rows[len(rows)-1]
		encoded := encodeCursor(last.SortTitle, last.ID)
		next = &encoded
	}
	items := make([]seriesListItem, 0, len(rows))
	for _, s := range rows {
		items = append(items, toSeriesListItem(s))
	}
	api.WriteJSON(w, http.StatusOK, seriesListResponse{Items: items, NextCursor: next})
	return nil
}

func toSeriesListItem(s catalog.SeriesListing) seriesListItem {
	item := seriesListItem{
		ID:            s.ID,
		Title:         s.Title,
		Year:          s.Year,
		ContentRating: s.ContentRating,
		Genres:        nonNil(s.Genres),
		Playable:      s.Playable,
		AddedAt:       s.AddedAt,
	}
	if s.HasPoster {
		item.PosterURL = seriesPosterURL(s.ID)
	}
	return item
}

// --- series detail -----------------------------------------------------

type seasonJSON struct {
	ID        string    `json:"id"`
	SeriesID  string    `json:"series_id"`
	Number    int       `json:"number"`
	Title     string    `json:"title"`
	Overview  string    `json:"overview"`
	AirDate   string    `json:"air_date"`
	PosterURL string    `json:"poster_url,omitempty"`
	AddedAt   time.Time `json:"added_at"`
	UpdatedAt time.Time `json:"updated_at"`
}

type seriesJSON struct {
	ID                  string            `json:"id"`
	LibraryID           string            `json:"library_id"`
	Title               string            `json:"title"`
	OriginalTitle       string            `json:"original_title"`
	OriginalLanguage    string            `json:"original_language"`
	Year                int               `json:"year"`
	FirstAirDate        string            `json:"first_air_date"`
	Status              string            `json:"status"`
	Overview            string            `json:"overview"`
	Tagline             string            `json:"tagline"`
	Homepage            string            `json:"homepage"`
	ContentRating       string            `json:"content_rating"`
	Adult               bool              `json:"adult"`
	Ratings             []ratingJSON      `json:"ratings"`
	Genres              []string          `json:"genres"`
	Keywords            []string          `json:"keywords"`
	ProductionCompanies []string          `json:"production_companies"`
	ProductionCountries []string          `json:"production_countries"`
	SpokenLanguages     []string          `json:"spoken_languages"`
	Networks            []string          `json:"networks"`
	MatchStatus         string            `json:"match_status"`
	ExternalIDs         map[string]string `json:"external_ids"`
	PosterURL           string            `json:"poster_url,omitempty"`
	BackdropURL         string            `json:"backdrop_url,omitempty"`
	AddedAt             time.Time         `json:"added_at"`
	MetadataUpdatedAt   time.Time         `json:"metadata_updated_at,omitzero"`
	Seasons             []seasonJSON      `json:"seasons"`
}

func (h *Handler) getSeries(w http.ResponseWriter, r *http.Request) error {
	ctx := r.Context()
	id := r.PathValue("id")
	ser, err := h.store.GetSeries(ctx, id)
	if errors.Is(err, catalog.ErrNotFound) {
		return api.NotFound("series not found")
	}
	if err != nil {
		return err
	}
	ratings, err := decodeRatings(ser.Ratings)
	if err != nil {
		return err
	}
	externalIDs, err := h.store.ExternalIDs(ctx, catalog.OwnerSeries, id)
	if err != nil {
		return err
	}
	poster, err := h.imageURL(ctx, catalog.OwnerSeries, id, catalog.ImagePoster, seriesPosterURL(id))
	if err != nil {
		return err
	}
	backdrop, err := h.imageURL(ctx, catalog.OwnerSeries, id, catalog.ImageBackdrop, seriesBackdropURL(id))
	if err != nil {
		return err
	}
	seasons, err := h.store.ListSeasons(ctx, id)
	if err != nil {
		return err
	}
	seasonItems := make([]seasonJSON, 0, len(seasons))
	for _, s := range seasons {
		seasonPoster, err := h.imageURL(ctx, catalog.OwnerSeason, s.ID, catalog.ImagePoster, seasonPosterURL(s.ID))
		if err != nil {
			return err
		}
		seasonItems = append(seasonItems, seasonJSON{
			ID:        s.ID,
			SeriesID:  s.SeriesID,
			Number:    s.Number,
			Title:     s.Title,
			Overview:  s.Overview,
			AirDate:   s.AirDate,
			PosterURL: seasonPoster,
			AddedAt:   s.AddedAt,
			UpdatedAt: s.UpdatedAt,
		})
	}
	api.WriteJSON(w, http.StatusOK, seriesJSON{
		ID:                  ser.ID,
		LibraryID:           ser.LibraryID,
		Title:               ser.Title,
		OriginalTitle:       ser.OriginalTitle,
		OriginalLanguage:    ser.OriginalLanguage,
		Year:                ser.Year,
		FirstAirDate:        ser.FirstAirDate,
		Status:              ser.Status,
		Overview:            ser.Overview,
		Tagline:             ser.Tagline,
		Homepage:            ser.Homepage,
		ContentRating:       ser.ContentRating,
		Adult:               ser.Adult,
		Ratings:             ratings,
		Genres:              nonNil(ser.Genres),
		Keywords:            nonNil(ser.Keywords),
		ProductionCompanies: nonNil(ser.ProductionCompanies),
		ProductionCountries: nonNil(ser.ProductionCountries),
		SpokenLanguages:     nonNil(ser.SpokenLanguages),
		Networks:            nonNil(ser.Networks),
		MatchStatus:         ser.MatchStatus,
		ExternalIDs:         externalIDs,
		PosterURL:           poster,
		BackdropURL:         backdrop,
		AddedAt:             ser.AddedAt,
		MetadataUpdatedAt:   ser.MetadataUpdatedAt,
		Seasons:             seasonItems,
	})
	return nil
}

// --- episodes ----------------------------------------------------------

type episodeListItem struct {
	ID             string    `json:"id"`
	SeasonID       string    `json:"season_id"`
	SeriesID       string    `json:"series_id"`
	Number         int       `json:"number"`
	AbsoluteNumber int       `json:"absolute_number,omitempty"`
	Title          string    `json:"title"`
	Overview       string    `json:"overview,omitempty"`
	AirDate        string    `json:"air_date,omitempty"`
	RuntimeS       int       `json:"runtime_s,omitempty"`
	MatchStatus    string    `json:"match_status"`
	ThumbURL       string    `json:"thumb_url,omitempty"`
	Playable       bool      `json:"playable"`
	AddedAt        time.Time `json:"added_at"`
}

type episodeListResponse struct {
	Items []episodeListItem `json:"items"`
}

func (h *Handler) listEpisodes(w http.ResponseWriter, r *http.Request) error {
	ctx := r.Context()
	seasonID := r.PathValue("id")
	if _, err := h.store.GetSeason(ctx, seasonID); err != nil {
		if errors.Is(err, catalog.ErrNotFound) {
			return api.NotFound("season not found")
		}
		return err
	}
	episodes, err := h.store.ListEpisodes(ctx, seasonID)
	if err != nil {
		return err
	}
	items := make([]episodeListItem, 0, len(episodes))
	for _, ep := range episodes {
		thumb, err := h.imageURL(ctx, catalog.OwnerEpisode, ep.ID, catalog.ImageThumb, episodeThumbURL(ep.ID))
		if err != nil {
			return err
		}
		playable, err := h.episodePlayable(ctx, ep.ID)
		if err != nil {
			return err
		}
		items = append(items, episodeListItem{
			ID:             ep.ID,
			SeasonID:       ep.SeasonID,
			SeriesID:       ep.SeriesID,
			Number:         ep.Number,
			AbsoluteNumber: ep.AbsoluteNumber,
			Title:          ep.Title,
			Overview:       ep.Overview,
			AirDate:        ep.AirDate,
			RuntimeS:       ep.RuntimeS,
			MatchStatus:    ep.MatchStatus,
			ThumbURL:       thumb,
			Playable:       playable,
			AddedAt:        ep.AddedAt,
		})
	}
	api.WriteJSON(w, http.StatusOK, episodeListResponse{Items: items})
	return nil
}

type episodeJSON struct {
	ID                string            `json:"id"`
	LibraryID         string            `json:"library_id"`
	SeasonID          string            `json:"season_id"`
	SeriesID          string            `json:"series_id"`
	Number            int               `json:"number"`
	AbsoluteNumber    int               `json:"absolute_number"`
	Title             string            `json:"title"`
	Overview          string            `json:"overview"`
	AirDate           string            `json:"air_date"`
	RuntimeS          int               `json:"runtime_s"`
	MatchStatus       string            `json:"match_status"`
	ExternalIDs       map[string]string `json:"external_ids"`
	ThumbURL          string            `json:"thumb_url,omitempty"`
	AddedAt           time.Time         `json:"added_at"`
	MetadataUpdatedAt time.Time         `json:"metadata_updated_at,omitzero"`
	Files             []fileJSON        `json:"files"`
}

func (h *Handler) getEpisode(w http.ResponseWriter, r *http.Request) error {
	ctx := r.Context()
	id := r.PathValue("id")
	ep, err := h.store.GetEpisode(ctx, id)
	if errors.Is(err, catalog.ErrNotFound) {
		return api.NotFound("episode not found")
	}
	if err != nil {
		return err
	}
	series, err := h.store.GetSeries(ctx, ep.SeriesID)
	if err != nil {
		return err
	}
	externalIDs, err := h.store.ExternalIDs(ctx, catalog.OwnerEpisode, id)
	if err != nil {
		return err
	}
	thumb, err := h.imageURL(ctx, catalog.OwnerEpisode, id, catalog.ImageThumb, episodeThumbURL(id))
	if err != nil {
		return err
	}
	files, err := h.store.ListEpisodeFiles(ctx, id)
	if err != nil {
		return err
	}
	fileItems, err := h.filesFrom(ctx, files)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, episodeJSON{
		ID:                ep.ID,
		LibraryID:         series.LibraryID,
		SeasonID:          ep.SeasonID,
		SeriesID:          ep.SeriesID,
		Number:            ep.Number,
		AbsoluteNumber:    ep.AbsoluteNumber,
		Title:             ep.Title,
		Overview:          ep.Overview,
		AirDate:           ep.AirDate,
		RuntimeS:          ep.RuntimeS,
		MatchStatus:       ep.MatchStatus,
		ExternalIDs:       externalIDs,
		ThumbURL:          thumb,
		AddedAt:           ep.AddedAt,
		MetadataUpdatedAt: ep.MetadataUpdatedAt,
		Files:             fileItems,
	})
	return nil
}

// --- shared image and file helpers -------------------------------------

// imageURL returns url when the owner has an image of the given kind.
func (h *Handler) imageURL(ctx context.Context, ownerKind, ownerID, kind, url string) (string, error) {
	images, err := h.store.ListImages(ctx, ownerKind, ownerID)
	if err != nil {
		return "", err
	}
	for _, img := range images {
		if img.Kind == kind {
			return url, nil
		}
	}
	return "", nil
}

func (h *Handler) episodePlayable(ctx context.Context, episodeID string) (bool, error) {
	files, err := h.store.ListEpisodeFiles(ctx, episodeID)
	if err != nil {
		return false, err
	}
	for _, f := range files {
		if !f.ProbedAt.IsZero() {
			return true, nil
		}
	}
	return false, nil
}

func seriesPosterURL(id string) string   { return "/images/series/" + id + "/poster" }
func seriesBackdropURL(id string) string { return "/images/series/" + id + "/backdrop" }
func seasonPosterURL(id string) string   { return "/images/seasons/" + id + "/poster" }
func episodeThumbURL(id string) string   { return "/images/episodes/" + id + "/thumb" }
