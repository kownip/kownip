package metadata

import (
	"encoding/json"
	"slices"

	"github.com/kownip/moss/internal/catalog"
)

// mergeInfos combines infos given in provider priority order: the first
// non-empty value of each field wins, so later providers only fill gaps.
func mergeInfos(infos []*MovieInfo) MovieInfo {
	var m MovieInfo
	str := func(dst *string, src string) {
		if *dst == "" {
			*dst = src
		}
	}
	num := func(dst *int, src int) {
		if *dst == 0 {
			*dst = src
		}
	}
	list := func(dst *[]string, src []string) {
		if len(*dst) == 0 {
			*dst = slices.Clone(src)
		}
	}
	for _, in := range infos {
		str(&m.Title, in.Title)
		str(&m.OriginalTitle, in.OriginalTitle)
		str(&m.OriginalLanguage, in.OriginalLanguage)
		num(&m.Year, in.Year)
		str(&m.ReleaseDate, in.ReleaseDate)
		num(&m.RuntimeS, in.RuntimeS)
		str(&m.Status, in.Status)
		str(&m.Overview, in.Overview)
		str(&m.Tagline, in.Tagline)
		str(&m.Homepage, in.Homepage)
		str(&m.ContentRating, in.ContentRating)
		str(&m.CollectionName, in.CollectionName)
		if m.Collection == nil && in.Collection != nil {
			c := *in.Collection
			m.Collection = &c
		}
		m.Adult = m.Adult || in.Adult
		if len(m.Ratings) == 0 {
			m.Ratings = slices.Clone(in.Ratings)
		}
		list(&m.Genres, in.Genres)
		list(&m.Keywords, in.Keywords)
		list(&m.ProductionCompanies, in.ProductionCompanies)
		list(&m.ProductionCountries, in.ProductionCountries)
		list(&m.SpokenLanguages, in.SpokenLanguages)
		m.Posters = append(m.Posters, in.Posters...)
		m.Backdrops = append(m.Backdrops, in.Backdrops...)
		m.Logos = append(m.Logos, in.Logos...)
		for k, v := range in.OtherIDs {
			if v == "" {
				continue
			}
			if m.OtherIDs == nil {
				m.OtherIDs = map[string]string{}
			}
			if _, set := m.OtherIDs[k]; !set {
				m.OtherIDs[k] = v
			}
		}
	}
	return m
}

// mergeSeriesInfos combines series infos given in provider priority order: the
// first non-empty value of each field wins, so later providers only fill gaps.
func mergeSeriesInfos(infos []*SeriesInfo) SeriesInfo {
	var m SeriesInfo
	str := func(dst *string, src string) {
		if *dst == "" {
			*dst = src
		}
	}
	num := func(dst *int, src int) {
		if *dst == 0 {
			*dst = src
		}
	}
	list := func(dst *[]string, src []string) {
		if len(*dst) == 0 {
			*dst = slices.Clone(src)
		}
	}
	for _, in := range infos {
		str(&m.Title, in.Title)
		str(&m.OriginalTitle, in.OriginalTitle)
		str(&m.OriginalLanguage, in.OriginalLanguage)
		num(&m.Year, in.Year)
		str(&m.FirstAirDate, in.FirstAirDate)
		str(&m.Status, in.Status)
		str(&m.Overview, in.Overview)
		str(&m.Tagline, in.Tagline)
		str(&m.Homepage, in.Homepage)
		str(&m.ContentRating, in.ContentRating)
		m.Adult = m.Adult || in.Adult
		if len(m.Ratings) == 0 {
			m.Ratings = slices.Clone(in.Ratings)
		}
		list(&m.Genres, in.Genres)
		list(&m.Keywords, in.Keywords)
		list(&m.ProductionCompanies, in.ProductionCompanies)
		list(&m.ProductionCountries, in.ProductionCountries)
		list(&m.SpokenLanguages, in.SpokenLanguages)
		list(&m.Networks, in.Networks)
		if len(m.Seasons) == 0 {
			m.Seasons = slices.Clone(in.Seasons)
		}
		m.Posters = append(m.Posters, in.Posters...)
		m.Backdrops = append(m.Backdrops, in.Backdrops...)
		m.Logos = append(m.Logos, in.Logos...)
		for k, v := range in.OtherIDs {
			if v == "" {
				continue
			}
			if m.OtherIDs == nil {
				m.OtherIDs = map[string]string{}
			}
			if _, set := m.OtherIDs[k]; !set {
				m.OtherIDs[k] = v
			}
		}
	}
	return m
}

// buildSeriesUpdate turns merged info into the catalog write. Title and year
// fall back to the series' own so a sparse provider cannot blank them.
func buildSeriesUpdate(cur catalog.Series, m SeriesInfo) (catalog.SeriesUpdate, error) {
	u := catalog.SeriesUpdate{
		Title:               m.Title,
		OriginalTitle:       m.OriginalTitle,
		OriginalLanguage:    m.OriginalLanguage,
		Year:                m.Year,
		FirstAirDate:        m.FirstAirDate,
		Status:              m.Status,
		Overview:            m.Overview,
		Tagline:             m.Tagline,
		Homepage:            m.Homepage,
		ContentRating:       m.ContentRating,
		Adult:               m.Adult,
		Genres:              m.Genres,
		Keywords:            m.Keywords,
		ProductionCompanies: m.ProductionCompanies,
		ProductionCountries: m.ProductionCountries,
		SpokenLanguages:     m.SpokenLanguages,
		Networks:            m.Networks,
		MatchStatus:         catalog.MatchMatched,
	}
	if u.Title == "" {
		u.Title = cur.Title
	}
	if u.Year == 0 {
		u.Year = cur.Year
	}
	u.SortTitle = sortTitle(u.Title)
	if len(m.Ratings) > 0 {
		type rating struct {
			Source string  `json:"source"`
			Value  float64 `json:"value"`
			Votes  int     `json:"votes"`
		}
		rs := make([]rating, len(m.Ratings))
		for i, r := range m.Ratings {
			rs[i] = rating{r.Source, r.Value, r.Votes}
		}
		b, err := json.Marshal(rs)
		if err != nil {
			return u, err
		}
		u.Ratings = b
	}
	return u, nil
}

// buildEpisodeUpdate turns provider episode info into the catalog write. The
// title and the absolute number fall back to the episode's own so a sparse
// provider cannot blank them.
func buildEpisodeUpdate(cur catalog.Episode, e EpisodeInfo) catalog.EpisodeUpdate {
	u := catalog.EpisodeUpdate{
		AbsoluteNumber: e.AbsoluteNumber,
		Title:          e.Title,
		Overview:       e.Overview,
		AirDate:        e.AirDate,
		RuntimeS:       e.RuntimeS,
		MatchStatus:    catalog.MatchMatched,
	}
	if u.Title == "" {
		u.Title = cur.Title
	}
	if u.AbsoluteNumber == 0 {
		u.AbsoluteNumber = cur.AbsoluteNumber
	}
	return u
}

// buildUpdate turns merged info into the catalog write. Title and year fall
// back to the movie's own so a sparse provider cannot blank them.
func buildUpdate(cur catalog.Movie, m MovieInfo) (catalog.MovieUpdate, error) {
	u := catalog.MovieUpdate{
		Title:               m.Title,
		OriginalTitle:       m.OriginalTitle,
		OriginalLanguage:    m.OriginalLanguage,
		Year:                m.Year,
		ReleaseDate:         m.ReleaseDate,
		RuntimeS:            m.RuntimeS,
		Status:              m.Status,
		Overview:            m.Overview,
		Tagline:             m.Tagline,
		Homepage:            m.Homepage,
		ContentRating:       m.ContentRating,
		Adult:               m.Adult,
		Genres:              m.Genres,
		Keywords:            m.Keywords,
		ProductionCompanies: m.ProductionCompanies,
		ProductionCountries: m.ProductionCountries,
		SpokenLanguages:     m.SpokenLanguages,
		CollectionName:      m.CollectionName,
		MatchStatus:         catalog.MatchMatched,
	}
	if m.Collection != nil {
		u.Collection = &catalog.CollectionRef{Provider: m.Collection.Provider, ProviderID: m.Collection.ProviderID,
			Name: m.Collection.Name, Overview: m.Collection.Overview}
	}
	if u.Title == "" {
		u.Title = cur.Title
	}
	if u.Year == 0 {
		u.Year = cur.Year
	}
	u.SortTitle = sortTitle(u.Title)
	if len(m.Ratings) > 0 {
		type rating struct {
			Source string  `json:"source"`
			Value  float64 `json:"value"`
			Votes  int     `json:"votes"`
		}
		rs := make([]rating, len(m.Ratings))
		for i, r := range m.Ratings {
			rs[i] = rating{r.Source, r.Value, r.Votes}
		}
		b, err := json.Marshal(rs)
		if err != nil {
			return u, err
		}
		u.Ratings = b
	}
	return u, nil
}
