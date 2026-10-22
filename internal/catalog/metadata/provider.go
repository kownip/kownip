// Package metadata finds descriptive information for movies (title, overview,
// ratings, posters) from external sources and applies it to the catalog.
//
// Sources implement Provider and return the provider-neutral MovieInfo, so no
// other package depends on the shape of any one source's API. TMDB is the first.
package metadata

import (
	"context"
	"errors"
)

var (
	// ErrNotFound means the provider has no such movie.
	ErrNotFound = errors.New("metadata: not found")
	// ErrNotConfigured means the provider cannot work, for example because no
	// API key is set. Callers skip the provider instead of failing.
	ErrNotConfigured = errors.New("metadata: provider not configured")
)

// Provider is one external metadata source.
type Provider interface {
	// Name is the stable id used in external_ids and movie_provider_data,
	// for example "tmdb".
	Name() string
	// SearchMovie returns candidates best-first. An empty result is not an
	// error. It returns ErrNotConfigured when it cannot work.
	SearchMovie(ctx context.Context, q Query) ([]Candidate, error)
	// Movie fetches full details for the provider's id, or ErrNotFound.
	Movie(ctx context.Context, externalID string) (*MovieInfo, error)
}

// Query describes the movie to look for, as parsed from a filename.
type Query struct {
	Title string
	Year  int // 0 = unknown
}

// Candidate is one search hit.
type Candidate struct {
	ExternalID string
	Title      string
	Year       int // 0 = unknown
	Popularity float64
}

// MovieInfo is the provider-neutral description of a movie. A zero value
// means the provider has nothing for that field.
type MovieInfo struct {
	Provider   string // Provider.Name()
	ExternalID string // the movie's id at that provider

	// Ids of the same movie at other providers, keyed by provider name, for
	// example {"imdb": "tt1160419"}.
	OtherIDs map[string]string

	Title            string
	OriginalTitle    string
	OriginalLanguage string // ISO 639-1
	Year             int
	ReleaseDate      string // ISO 8601 date
	RuntimeS         int
	Status           string
	Overview         string
	Tagline          string
	Homepage         string
	ContentRating    string // certification for the provider's configured region, e.g. "PG-13"
	Adult            bool
	Ratings          []Rating

	Genres              []string
	Keywords            []string
	ProductionCompanies []string
	ProductionCountries []string
	SpokenLanguages     []string
	CollectionName      string

	// Candidate images, best first.
	Posters   []ImageRef
	Backdrops []ImageRef

	// Raw is the provider's response as received, stored so new fields can be
	// extracted later without refetching.
	Raw []byte
}

type Rating struct {
	Source string // "tmdb", "imdb", ...
	Value  float64
	Votes  int
}

type ImageRef struct {
	URL      string // absolute, downloadable without credentials
	Width    int
	Height   int
	Language string // ISO 639-1, "" if the image has no text
}
