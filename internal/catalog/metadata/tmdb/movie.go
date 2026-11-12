package tmdb

import (
	"context"
	"encoding/json"
	"fmt"
	"net/url"
	"sort"
	"strconv"
	"strings"

	"github.com/kownip/moss/internal/catalog/metadata"
)

func (c *Client) SearchMovie(ctx context.Context, q metadata.Query) ([]metadata.Candidate, error) {
	v := url.Values{"query": {q.Title}, "language": {c.language}}
	if q.Year != 0 {
		v.Set("year", strconv.Itoa(q.Year))
	}
	body, err := c.get(ctx, "/search/movie", v)
	if err != nil {
		return nil, err
	}
	var r struct {
		Results []struct {
			ID          int     `json:"id"`
			Title       string  `json:"title"`
			ReleaseDate string  `json:"release_date"`
			Popularity  float64 `json:"popularity"`

			OriginalTitle    string `json:"original_title"`
			OriginalLanguage string `json:"original_language"`
			Overview         string `json:"overview"`
			PosterPath       string `json:"poster_path"`
		} `json:"results"`
	}
	if err := json.Unmarshal(body, &r); err != nil {
		return nil, fmt.Errorf("tmdb: decode search: %w", err)
	}
	out := make([]metadata.Candidate, 0, len(r.Results))
	for _, x := range r.Results {
		out = append(out, metadata.Candidate{
			ExternalID: strconv.Itoa(x.ID),
			Title:      x.Title,
			Year:       yearOf(x.ReleaseDate),
			Popularity: x.Popularity,

			OriginalTitle: x.OriginalTitle, OriginalLanguage: x.OriginalLanguage, Date: x.ReleaseDate,
			Overview: x.Overview, PosterPath: x.PosterPath,
		})
	}
	return out, nil
}

type namedItem struct {
	Name string `json:"name"`
}

// collectionItem is belongs_to_collection: the collection a movie is in.
type collectionItem struct {
	ID   int    `json:"id"`
	Name string `json:"name"`
}

type tmdbImage struct {
	FilePath    string  `json:"file_path"`
	Width       int     `json:"width"`
	Height      int     `json:"height"`
	Lang        *string `json:"iso_639_1"`
	VoteAverage float64 `json:"vote_average"`
}

type details struct {
	Credits             *creditResponse `json:"credits"`
	ID                  int             `json:"id"`
	IMDbID              string          `json:"imdb_id"`
	Title               string          `json:"title"`
	OriginalTitle       string          `json:"original_title"`
	OriginalLanguage    string          `json:"original_language"`
	ReleaseDate         string          `json:"release_date"`
	Runtime             int             `json:"runtime"`
	Status              string          `json:"status"`
	Overview            string          `json:"overview"`
	Tagline             string          `json:"tagline"`
	Homepage            string          `json:"homepage"`
	Adult               bool            `json:"adult"`
	VoteAverage         float64         `json:"vote_average"`
	VoteCount           int             `json:"vote_count"`
	Genres              []namedItem     `json:"genres"`
	ProductionCompanies []namedItem     `json:"production_companies"`
	ProductionCountries []namedItem     `json:"production_countries"`
	SpokenLanguages     []struct {
		EnglishName string `json:"english_name"`
	} `json:"spoken_languages"`
	Collection *collectionItem `json:"belongs_to_collection"`
	Keywords   struct {
		Keywords []namedItem `json:"keywords"`
	} `json:"keywords"`
	ReleaseDates struct {
		Results []struct {
			Country      string `json:"iso_3166_1"`
			ReleaseDates []struct {
				Certification string `json:"certification"`
				Type          int    `json:"type"`
				ReleaseDate   string `json:"release_date"`
			} `json:"release_dates"`
		} `json:"results"`
	} `json:"release_dates"`
	Images struct {
		Posters   []tmdbImage `json:"posters"`
		Backdrops []tmdbImage `json:"backdrops"`
		Logos     []tmdbImage `json:"logos"`
	} `json:"images"`
	ExternalIDs struct {
		IMDbID     string `json:"imdb_id"`
		TVDBID     *int64 `json:"tvdb_id"`
		WikidataID string `json:"wikidata_id"`
	} `json:"external_ids"`
	AlternativeTitles struct {
		Titles []altTitle `json:"titles"`
	} `json:"alternative_titles"`
	Translations translations `json:"translations"`
}

// altTitle is one entry of alternative_titles; movies list them under
// "titles", series under "results".
type altTitle struct {
	Country string `json:"iso_3166_1"`
	Title   string `json:"title"`
	Type    string `json:"type"`
}

type translations struct {
	Translations []struct {
		Language string `json:"iso_639_1"`
		Data     struct {
			Title string `json:"title"`
			Name  string `json:"name"`
		} `json:"data"`
	} `json:"translations"`
}

// aliases joins alternative titles and translated titles, skipping empty and
// repeated ones and the title itself.
func aliases(title string, alts []altTitle, tr translations) []metadata.Alias {
	seen := map[string]bool{title: true}
	var out []metadata.Alias
	for _, a := range alts {
		if a.Title == "" || seen[a.Country+"|"+a.Title] {
			continue
		}
		seen[a.Country+"|"+a.Title] = true
		out = append(out, metadata.Alias{Country: a.Country, Type: a.Type, Title: a.Title})
	}
	for _, t := range tr.Translations {
		name := t.Data.Title
		if name == "" {
			name = t.Data.Name
		}
		if name == "" || name == title || seen[t.Language+"#"+name] {
			continue
		}
		seen[t.Language+"#"+name] = true
		out = append(out, metadata.Alias{Language: t.Language, Title: name})
	}
	return out
}

func (c *Client) Movie(ctx context.Context, externalID string) (*metadata.MovieInfo, error) {
	if id, err := strconv.ParseUint(externalID, 10, 63); err != nil || id == 0 {
		return nil, fmt.Errorf("tmdb: invalid movie id %q: %w", externalID, metadata.ErrNotFound)
	}
	lang, _, _ := strings.Cut(c.language, "-")
	body, err := c.get(ctx, "/movie/"+externalID, url.Values{
		"language":               {c.language},
		"append_to_response":     {"release_dates,keywords,images,external_ids,alternative_titles,translations,credits"},
		"include_image_language": {lang + ",null"},
	})
	if err != nil {
		return nil, err
	}
	var d details
	if err := json.Unmarshal(body, &d); err != nil {
		return nil, fmt.Errorf("tmdb: decode movie %s: %w", externalID, err)
	}

	mi := &metadata.MovieInfo{
		Credits:             d.Credits.credits(),
		Aliases:             aliases(d.Title, d.AlternativeTitles.Titles, d.Translations),
		Provider:            c.Name(),
		ExternalID:          strconv.Itoa(d.ID),
		Title:               d.Title,
		OriginalTitle:       d.OriginalTitle,
		OriginalLanguage:    d.OriginalLanguage,
		Year:                yearOf(d.ReleaseDate),
		ReleaseDate:         d.ReleaseDate,
		RuntimeS:            d.Runtime * 60,
		Status:              d.Status,
		Overview:            d.Overview,
		Tagline:             d.Tagline,
		Homepage:            d.Homepage,
		Adult:               d.Adult,
		ContentRating:       c.certification(&d),
		Ratings:             []metadata.Rating{{Source: "tmdb", Value: d.VoteAverage, Votes: d.VoteCount}},
		Genres:              names(d.Genres),
		Keywords:            names(d.Keywords.Keywords),
		ProductionCompanies: names(d.ProductionCompanies),
		ProductionCountries: names(d.ProductionCountries),
		Raw:                 body,
	}
	for _, l := range d.SpokenLanguages {
		if l.EnglishName != "" {
			mi.SpokenLanguages = append(mi.SpokenLanguages, l.EnglishName)
		}
	}
	if d.Collection != nil {
		mi.CollectionName = d.Collection.Name
		if d.Collection.ID > 0 {
			mi.Collection = &metadata.CollectionRef{
				Provider: mi.Provider, ProviderID: strconv.Itoa(d.Collection.ID), Name: d.Collection.Name,
			}
			// The overview is optional: a failed lookup leaves it empty
			// and the movie still refreshes.
			if overview, err := c.collectionOverview(ctx, d.Collection.ID); err == nil {
				mi.Collection.Overview = overview
			}
		}
	}

	ids := map[string]string{}
	if d.IMDbID != "" {
		ids["imdb"] = d.IMDbID
	} else if d.ExternalIDs.IMDbID != "" {
		ids["imdb"] = d.ExternalIDs.IMDbID
	}
	if d.ExternalIDs.TVDBID != nil {
		ids["tvdb"] = strconv.FormatInt(*d.ExternalIDs.TVDBID, 10)
	}
	if d.ExternalIDs.WikidataID != "" {
		ids["wikidata"] = d.ExternalIDs.WikidataID
	}
	if len(ids) > 0 {
		mi.OtherIDs = ids
	}

	if len(d.Images.Posters)+len(d.Images.Backdrops)+len(d.Images.Logos) > 0 {
		ic, err := c.images(ctx)
		if err != nil {
			return nil, err
		}
		mi.Posters = imageRefs(d.Images.Posters, ic.baseURL, pickSize(ic.posterSizes, posterSize), lang, false)
		mi.Backdrops = imageRefs(d.Images.Backdrops, ic.baseURL, pickSize(ic.backdropSizes, backdropSize), lang, true)
		mi.Logos = logoRefs(d.Images.Logos, ic.baseURL, lang)
	}
	return mi, nil
}

// certRank orders release types for choosing a certification: theatrical
// (3), limited theatrical (2), premiere (1), then digital, physical, TV.
var certRank = map[int]int{3: 0, 2: 1, 1: 2, 4: 3, 5: 4, 6: 5}

// certification picks the certification for the configured region: the first
// non-empty one, ordered by release type (theatrical first, see certRank) and
// then by earliest release date. "" if the region has none.
func (c *Client) certification(d *details) string {
	best, bestRank, bestDate := "", 99, ""
	for _, r := range d.ReleaseDates.Results {
		if !strings.EqualFold(r.Country, c.region) {
			continue
		}
		for _, rd := range r.ReleaseDates {
			cert := strings.TrimSpace(rd.Certification)
			if cert == "" {
				continue
			}
			rank, ok := certRank[rd.Type]
			if !ok {
				rank = 98
			}
			if rank < bestRank || (rank == bestRank && rd.ReleaseDate < bestDate) {
				best, bestRank, bestDate = cert, rank, rd.ReleaseDate
			}
		}
	}
	return best
}

// imageRefs prefers the configured language for posters and language-less
// artwork for backdrops. Ties are ordered by vote_average descending.
func imageRefs(in []tmdbImage, base, size, lang string, textlessFirst bool) []metadata.ImageRef {
	if len(in) == 0 {
		return nil
	}
	imgs := append([]tmdbImage(nil), in...)
	rank := func(i tmdbImage) int {
		switch {
		case i.Lang == nil || *i.Lang == "":
			if textlessFirst {
				return 0
			}
			return 1
		case *i.Lang == lang:
			if textlessFirst {
				return 1
			}
			return 0
		}
		return 2
	}
	sort.SliceStable(imgs, func(a, b int) bool {
		if ra, rb := rank(imgs[a]), rank(imgs[b]); ra != rb {
			return ra < rb
		}
		return imgs[a].VoteAverage > imgs[b].VoteAverage
	})
	base = strings.TrimRight(base, "/")
	out := make([]metadata.ImageRef, len(imgs))
	for i, im := range imgs {
		out[i] = metadata.ImageRef{
			URL:   base + "/" + size + "/" + strings.TrimLeft(im.FilePath, "/"),
			Width: im.Width, Height: im.Height,
		}
		if im.Lang != nil {
			out[i].Language = *im.Lang
		}
	}
	return out
}

// TMDB can serve an SVG logo as PNG; use that raster variant so the image
// service never serves untrusted SVG as active content.
func logoRefs(in []tmdbImage, base, lang string) []metadata.ImageRef {
	refs := imageRefs(in, base, "original", lang, false)
	for i := range refs {
		if strings.HasSuffix(strings.ToLower(refs[i].URL), ".svg") {
			refs[i].URL = refs[i].URL[:len(refs[i].URL)-4] + ".png"
		}
	}
	return refs
}

func names(in []namedItem) []string {
	var out []string
	for _, x := range in {
		if x.Name != "" {
			out = append(out, x.Name)
		}
	}
	return out
}

// yearOf parses the year from "YYYY-MM-DD"; 0 if absent or malformed.
func yearOf(date string) int {
	if len(date) < 4 {
		return 0
	}
	y, err := strconv.Atoi(date[:4])
	if err != nil {
		return 0
	}
	return y
}
