package tmdb

import (
	"context"
	"encoding/json"
	"fmt"
	"net/url"
	"strconv"
	"strings"

	"github.com/kownip/moss/internal/catalog/metadata"
)

const stillSize = "w300"

var _ metadata.SeriesProvider = (*Client)(nil)

// SearchSeries searches TV series; Year is matched against the first air year.
func (c *Client) SearchSeries(ctx context.Context, q metadata.Query) ([]metadata.Candidate, error) {
	v := url.Values{"query": {q.Title}, "language": {c.language}}
	if q.Year != 0 {
		v.Set("first_air_date_year", strconv.Itoa(q.Year))
	}
	body, err := c.get(ctx, "/search/tv", v)
	if err != nil {
		return nil, err
	}
	var r struct {
		Results []struct {
			ID           int     `json:"id"`
			Name         string  `json:"name"`
			FirstAirDate string  `json:"first_air_date"`
			Popularity   float64 `json:"popularity"`

			OriginalName     string `json:"original_name"`
			OriginalLanguage string `json:"original_language"`
			Overview         string `json:"overview"`
			PosterPath       string `json:"poster_path"`
		} `json:"results"`
	}
	if err := json.Unmarshal(body, &r); err != nil {
		return nil, fmt.Errorf("tmdb: decode series search: %w", err)
	}
	out := make([]metadata.Candidate, 0, len(r.Results))
	for _, x := range r.Results {
		out = append(out, metadata.Candidate{
			ExternalID: strconv.Itoa(x.ID),
			Title:      x.Name,
			Year:       yearOf(x.FirstAirDate),
			Popularity: x.Popularity,

			OriginalTitle: x.OriginalName, OriginalLanguage: x.OriginalLanguage, Date: x.FirstAirDate,
			Overview: x.Overview, PosterPath: x.PosterPath,
		})
	}
	return out, nil
}

type tvDetails struct {
	Credits             *creditResponse `json:"aggregate_credits"`
	ID                  int             `json:"id"`
	Name                string          `json:"name"`
	OriginalName        string          `json:"original_name"`
	OriginalLanguage    string          `json:"original_language"`
	FirstAirDate        string          `json:"first_air_date"`
	Status              string          `json:"status"`
	Overview            string          `json:"overview"`
	Tagline             string          `json:"tagline"`
	Homepage            string          `json:"homepage"`
	Adult               bool            `json:"adult"`
	VoteAverage         float64         `json:"vote_average"`
	VoteCount           int             `json:"vote_count"`
	Genres              []namedItem     `json:"genres"`
	Networks            []namedItem     `json:"networks"`
	ProductionCompanies []namedItem     `json:"production_companies"`
	ProductionCountries []namedItem     `json:"production_countries"`
	SpokenLanguages     []struct {
		EnglishName string `json:"english_name"`
	} `json:"spoken_languages"`
	// TV keywords nest their list under "results"; movies use "keywords".
	Keywords struct {
		Results []namedItem `json:"results"`
	} `json:"keywords"`
	ContentRatings struct {
		Results []struct {
			Country string `json:"iso_3166_1"`
			Rating  string `json:"rating"`
		} `json:"results"`
	} `json:"content_ratings"`
	ExternalIDs struct {
		IMDbID     string `json:"imdb_id"`
		TVDBID     *int64 `json:"tvdb_id"`
		WikidataID string `json:"wikidata_id"`
	} `json:"external_ids"`
	AlternativeTitles struct {
		Results []altTitle `json:"results"`
	} `json:"alternative_titles"`
	Translations translations `json:"translations"`
	Images       struct {
		Posters   []tmdbImage `json:"posters"`
		Backdrops []tmdbImage `json:"backdrops"`
		Logos     []tmdbImage `json:"logos"`
	} `json:"images"`
	Seasons []struct {
		AirDate      string `json:"air_date"`
		EpisodeCount int    `json:"episode_count"`
		Name         string `json:"name"`
		Overview     string `json:"overview"`
		PosterPath   string `json:"poster_path"`
		SeasonNumber int    `json:"season_number"`
	} `json:"seasons"`
}

// Series fetches series details, including candidate images.
func (c *Client) Series(ctx context.Context, externalID string) (*metadata.SeriesInfo, error) {
	if id, err := strconv.ParseUint(externalID, 10, 63); err != nil || id == 0 {
		return nil, fmt.Errorf("tmdb: invalid series id %q: %w", externalID, metadata.ErrNotFound)
	}
	lang, _, _ := strings.Cut(c.language, "-")
	body, err := c.get(ctx, "/tv/"+externalID, url.Values{
		"language":               {c.language},
		"append_to_response":     {"keywords,images,external_ids,content_ratings,alternative_titles,translations,aggregate_credits"},
		"include_image_language": {lang + ",null"},
	})
	if err != nil {
		return nil, err
	}
	var d tvDetails
	if err := json.Unmarshal(body, &d); err != nil {
		return nil, fmt.Errorf("tmdb: decode series %s: %w", externalID, err)
	}

	si := &metadata.SeriesInfo{
		Credits:             d.Credits.credits(),
		Aliases:             aliases(d.Name, d.AlternativeTitles.Results, d.Translations),
		Provider:            c.Name(),
		ExternalID:          strconv.Itoa(d.ID),
		Title:               d.Name,
		OriginalTitle:       d.OriginalName,
		OriginalLanguage:    d.OriginalLanguage,
		Year:                yearOf(d.FirstAirDate),
		FirstAirDate:        d.FirstAirDate,
		Status:              d.Status,
		Overview:            d.Overview,
		Tagline:             d.Tagline,
		Homepage:            d.Homepage,
		Adult:               d.Adult,
		ContentRating:       c.tvCertification(&d),
		Ratings:             []metadata.Rating{{Source: "tmdb", Value: d.VoteAverage, Votes: d.VoteCount}},
		Genres:              names(d.Genres),
		Keywords:            names(d.Keywords.Results),
		ProductionCompanies: names(d.ProductionCompanies),
		ProductionCountries: names(d.ProductionCountries),
		Networks:            names(d.Networks),
		Raw:                 body,
	}
	for _, l := range d.SpokenLanguages {
		if l.EnglishName != "" {
			si.SpokenLanguages = append(si.SpokenLanguages, l.EnglishName)
		}
	}
	for _, s := range d.Seasons {
		si.Seasons = append(si.Seasons, metadata.SeasonInfo{
			Number:   s.SeasonNumber,
			Title:    s.Name,
			Overview: s.Overview,
			AirDate:  s.AirDate,
		})
	}

	ids := map[string]string{}
	if d.ExternalIDs.IMDbID != "" {
		ids["imdb"] = d.ExternalIDs.IMDbID
	}
	if d.ExternalIDs.TVDBID != nil {
		ids["tvdb"] = strconv.FormatInt(*d.ExternalIDs.TVDBID, 10)
	}
	if d.ExternalIDs.WikidataID != "" {
		ids["wikidata"] = d.ExternalIDs.WikidataID
	}
	if len(ids) > 0 {
		si.OtherIDs = ids
	}

	if len(d.Images.Posters)+len(d.Images.Backdrops)+len(d.Images.Logos) > 0 {
		ic, err := c.images(ctx)
		if err != nil {
			return nil, err
		}
		si.Posters = imageRefs(d.Images.Posters, ic.baseURL, pickSize(ic.posterSizes, posterSize), lang, false)
		si.Backdrops = imageRefs(d.Images.Backdrops, ic.baseURL, pickSize(ic.backdropSizes, backdropSize), lang, true)
		si.Logos = logoRefs(d.Images.Logos, ic.baseURL, lang)
	}
	return si, nil
}

// tvCertification picks the content rating for the configured region; "" if
// the region has none.
func (c *Client) tvCertification(d *tvDetails) string {
	for _, r := range d.ContentRatings.Results {
		if strings.EqualFold(r.Country, c.region) {
			return strings.TrimSpace(r.Rating)
		}
	}
	return ""
}

type tvSeasonDetails struct {
	Credits      *creditResponse `json:"aggregate_credits"`
	ID           int             `json:"id"`
	Name         string          `json:"name"`
	Overview     string          `json:"overview"`
	AirDate      string          `json:"air_date"`
	SeasonNumber int             `json:"season_number"`
	PosterPath   string          `json:"poster_path"`
	Episodes     []struct {
		ID            int    `json:"id"`
		Name          string `json:"name"`
		Overview      string `json:"overview"`
		AirDate       string `json:"air_date"`
		EpisodeNumber int    `json:"episode_number"`
		SeasonNumber  int    `json:"season_number"`
		Runtime       int    `json:"runtime"`
		StillPath     string `json:"still_path"`
	} `json:"episodes"`
}

// Season fetches one season of a series, including its episodes and images.
func (c *Client) Season(ctx context.Context, externalID string, seasonNumber int) (*metadata.SeasonInfo, error) {
	id, parseErr := strconv.ParseUint(externalID, 10, 63)
	if parseErr != nil || id == 0 || seasonNumber < 0 {
		return nil, fmt.Errorf("tmdb: invalid season %s/%d: %w", externalID, seasonNumber, metadata.ErrNotFound)
	}
	path := "/tv/" + externalID + "/season/" + strconv.Itoa(seasonNumber)
	body, err := c.get(ctx, path, url.Values{"language": {c.language}, "append_to_response": {"aggregate_credits"}})
	if err != nil {
		return nil, err
	}
	var d tvSeasonDetails
	if err := json.Unmarshal(body, &d); err != nil {
		return nil, fmt.Errorf("tmdb: decode season %s: %w", path, err)
	}

	number := d.SeasonNumber
	if number == 0 && seasonNumber != 0 {
		number = seasonNumber
	}
	si := &metadata.SeasonInfo{
		Credits:  d.Credits.credits(),
		Provider: c.Name(),
		SeriesID: externalID,
		Number:   number,
		Title:    d.Name,
		Overview: d.Overview,
		AirDate:  d.AirDate,
	}
	for _, e := range d.Episodes {
		ep := metadata.EpisodeInfo{
			ExternalID:   strconv.Itoa(e.ID),
			SeasonNumber: e.SeasonNumber,
			Number:       e.EpisodeNumber,
			Title:        e.Name,
			Overview:     e.Overview,
			AirDate:      e.AirDate,
			RuntimeS:     e.Runtime * 60,
		}
		if e.StillPath != "" {
			ep.Stills = []metadata.ImageRef{{URL: e.StillPath}}
		}
		si.Episodes = append(si.Episodes, ep)
	}

	needImages := d.PosterPath != "" || anyStills(si.Episodes)
	if needImages {
		ic, err := c.images(ctx)
		if err != nil {
			return nil, err
		}
		base := strings.TrimRight(ic.baseURL, "/")
		if d.PosterPath != "" {
			si.Posters = []metadata.ImageRef{{
				URL: base + "/" + pickSize(ic.posterSizes, posterSize) + "/" + strings.TrimLeft(d.PosterPath, "/"),
			}}
		}
		size := pickSize(ic.stillSizes, stillSize)
		for i := range si.Episodes {
			for j := range si.Episodes[i].Stills {
				p := si.Episodes[i].Stills[j].URL
				si.Episodes[i].Stills[j].URL = base + "/" + size + "/" + strings.TrimLeft(p, "/")
			}
		}
	}
	return si, nil
}

func anyStills(eps []metadata.EpisodeInfo) bool {
	for _, e := range eps {
		if len(e.Stills) > 0 {
			return true
		}
	}
	return false
}
