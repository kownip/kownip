package browse

import (
	"context"
	"errors"
	"github.com/kownip/moss/internal/platform/languagecode"
	"net/http"
	"sort"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/api"
)

// --- series list -------------------------------------------------------

type seriesListItem struct {
	Kind          string    `json:"kind"`
	ID            string    `json:"id"`
	MetadataID    *string   `json:"metadata_id"`
	LibraryID     string    `json:"library_id"`
	Title         string    `json:"title"`
	Year          int       `json:"year,omitempty"`
	ContentRating string    `json:"content_rating,omitempty"`
	Genres        []string  `json:"genres"`
	PosterURL     string    `json:"poster_url,omitempty"`
	Playable      bool      `json:"playable"`
	AddedAt       time.Time `json:"added_at"`
}

func toSeriesListItem(s catalog.SeriesListing) seriesListItem {
	item := seriesListItem{
		Kind:          "series",
		ID:            s.ID,
		LibraryID:     s.LibraryID,
		Title:         s.Title,
		Year:          s.Year,
		ContentRating: s.ContentRating,
		Genres:        nonNil(s.Genres),
		Playable:      s.Playable,
		AddedAt:       s.AddedAt,
	}
	if s.MetadataID != "" {
		item.MetadataID = &s.MetadataID
	}
	if s.HasPoster {
		item.PosterURL = seriesPosterURL(s.ID)
	}
	return item
}

// --- series detail -----------------------------------------------------

type seasonJSON struct {
	Cast      []creditJSON `json:"cast"`
	Crew      []creditJSON `json:"crew"`
	ID        string       `json:"id"`
	SeriesID  string       `json:"series_id"`
	Number    int          `json:"number"`
	Title     string       `json:"title"`
	Overview  string       `json:"overview"`
	AirDate   string       `json:"air_date"`
	PosterURL string       `json:"poster_url,omitempty"`
	AddedAt   time.Time    `json:"added_at"`
	UpdatedAt time.Time    `json:"updated_at"`
}

type seriesJSON struct {
	Cast                []creditJSON      `json:"cast"`
	Crew                []creditJSON      `json:"crew"`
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
	LogoURL             string            `json:"logo_url,omitempty"`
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
	if err := h.guardLibrary(ctx, ser.LibraryID, "series not found"); err != nil {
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
	logo, err := h.imageURL(ctx, catalog.OwnerSeries, id, catalog.ImageLogo, seriesLogoURL(id))
	if err != nil {
		return err
	}
	seasons, err := h.store.ListSeasons(ctx, id)
	if err != nil {
		return err
	}
	seasonItems := make([]seasonJSON, 0, len(seasons))
	for _, s := range seasons {
		cast, crew, err := h.credits(ctx, catalog.OwnerSeason, s.ID)
		if err != nil {
			return err
		}
		seasonPoster, err := h.imageURL(ctx, catalog.OwnerSeason, s.ID, catalog.ImagePoster, seasonPosterURL(s.ID))
		if err != nil {
			return err
		}
		seasonItems = append(seasonItems, seasonJSON{
			Cast: cast, Crew: crew,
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
	cast, crew, err := h.credits(ctx, catalog.OwnerSeries, id)
	if err != nil {
		return err
	}
	return api.WriteConditionalJSON(w, r, seriesJSON{
		Cast: cast, Crew: crew,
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
		LogoURL:             logo,
		AddedAt:             ser.AddedAt,
		MetadataUpdatedAt:   ser.MetadataUpdatedAt,
		Seasons:             seasonItems,
	})
}

// --- episodes ----------------------------------------------------------

type episodeListItem struct {
	ID             string     `json:"id"`
	SeasonID       string     `json:"season_id"`
	SeriesID       string     `json:"series_id"`
	Number         int        `json:"number"`
	AbsoluteNumber int        `json:"absolute_number,omitempty"`
	Title          string     `json:"title"`
	Overview       string     `json:"overview,omitempty"`
	AirDate        string     `json:"air_date,omitempty"`
	RuntimeS       int        `json:"runtime_s,omitempty"`
	MatchStatus    string     `json:"match_status"`
	ThumbURL       string     `json:"thumb_url,omitempty"`
	Playable       bool       `json:"playable"`
	Files          []fileJSON `json:"files"`
	AddedAt        time.Time  `json:"added_at"`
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
	if err := h.guardOwner(ctx, catalog.OwnerSeason, seasonID, "season not found"); err != nil {
		return err
	}
	episodes, err := h.store.ListEpisodes(ctx, seasonID)
	if err != nil {
		return err
	}
	files, err := h.store.ListSeasonEpisodeFiles(ctx, seasonID)
	if err != nil {
		return err
	}
	tracks, err := h.store.ListSeasonTracks(ctx, seasonID)
	if err != nil {
		return err
	}
	tracksByFile := make(map[string][]catalog.Track)
	for _, track := range tracks {
		tracksByFile[track.VideoFileID] = append(tracksByFile[track.VideoFileID], track)
	}
	filesByEpisode := make(map[string][]fileJSON)
	for _, file := range files {
		filesByEpisode[file.OwnerID] = append(filesByEpisode[file.OwnerID], fileFrom(file, tracksByFile[file.ID]))
	}
	items := make([]episodeListItem, 0, len(episodes))
	for _, ep := range episodes {
		thumb, err := h.imageURL(ctx, catalog.OwnerEpisode, ep.ID, catalog.ImageThumb, episodeThumbURL(ep.ID))
		if err != nil {
			return err
		}
		fileItems := filesByEpisode[ep.ID]
		if fileItems == nil {
			fileItems = []fileJSON{}
		}
		playable := false
		for _, f := range fileItems {
			playable = playable || f.Playable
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
			Files:          fileItems,
			AddedAt:        ep.AddedAt,
		})
	}
	return api.WriteConditionalJSON(w, r, episodeListResponse{Items: items})
}

type episodeJSON struct {
	Cast              []creditJSON      `json:"cast"`
	Crew              []creditJSON      `json:"crew"`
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
	if err := h.guardOwner(ctx, catalog.OwnerEpisode, id, "episode not found"); err != nil {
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
	cast, crew, err := h.credits(ctx, catalog.OwnerEpisode, id)
	if err != nil {
		return err
	}
	return api.WriteConditionalJSON(w, r, episodeJSON{
		Cast: cast, Crew: crew,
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
func seriesLogoURL(id string) string     { return "/images/series/" + id + "/logo" }
func seasonPosterURL(id string) string   { return "/images/seasons/" + id + "/poster" }
func episodeThumbURL(id string) string   { return "/images/episodes/" + id + "/thumb" }

// seriesLanguages lists the languages present on this series' live, probed files.
func (h *Handler) seriesLanguages(w http.ResponseWriter, r *http.Request) error {
	ctx, id := r.Context(), r.PathValue("id")
	series, err := h.store.GetSeries(ctx, id)
	if errors.Is(err, catalog.ErrNotFound) {
		return api.NotFound("series not found")
	}
	if err != nil {
		return err
	}
	if err := h.guardLibrary(ctx, series.LibraryID, "series not found"); err != nil {
		return err
	}
	raw, err := h.store.ListSeriesTrackLanguages(ctx, id)
	if err != nil {
		return err
	}
	out := map[string][]string{"audio": {}, "subtitle": {}}
	for _, kind := range []string{"audio", "subtitle"} {
		seen := map[string]bool{}
		for _, v := range raw[kind] {
			if code := languagecode.Normalize(v); code != "" && !seen[code] {
				seen[code] = true
				out[kind] = append(out[kind], code)
			}
		}
		sort.Strings(out[kind])
	}
	api.WriteJSON(w, http.StatusOK, out)
	return nil
}
