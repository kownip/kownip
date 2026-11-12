// Package metadata finds descriptive information for movies (title, overview,
// ratings, posters) from external sources and applies it to the catalog.
//
// Sources implement Provider and return the provider-neutral MovieInfo, so no
// other package depends on the shape of any one source's API. TMDB is the first.
package metadata

import (
	"context"
	"errors"
	"time"

	"github.com/kownip/moss/internal/catalog"
)

var (
	// ErrNotFound means the provider has no such movie.
	ErrNotFound = errors.New("metadata: not found")
	// ErrNotConfigured means the provider cannot work, for example because no
	// API key is set. Callers skip the provider instead of failing.
	ErrNotConfigured = errors.New("metadata: provider not configured")
	// ErrUnavailable means the provider could not be reached or is failing
	// (network error, 5xx, rate limit not lifting). The task scheduler pauses
	// the provider's lane and retries without using an attempt.
	ErrUnavailable = errors.New("metadata: provider unavailable")
)

// ChangesProvider is implemented by providers with a changes feed: what moved
// at the provider since a date. The timed refresh asks it instead of
// re-fetching every title (Q23).
type ChangesProvider interface {
	Name() string
	// ChangesWindow is how far back the feed reaches (TMDB: 14 days).
	ChangesWindow() time.Duration
	// MovieChanges and SeriesChanges return the provider ids that changed in
	// [since, until]; since is never older than ChangesWindow before until.
	// They return ErrNotConfigured when the provider cannot work.
	MovieChanges(ctx context.Context, since, until time.Time) ([]string, error)
	SeriesChanges(ctx context.Context, since, until time.Time) ([]string, error)
}

// Provider is one external metadata source.
type Provider interface {
	// Name is the stable id used in external_ids and the provider data
	// tables, for example "tmdb".
	Name() string
	// SearchMovie returns candidates best-first. An empty result is not an
	// error. It returns ErrNotConfigured when it cannot work.
	SearchMovie(ctx context.Context, q Query) ([]Candidate, error)
	// Movie fetches full details for the provider's id, or ErrNotFound.
	Movie(ctx context.Context, externalID string) (*MovieInfo, error)
}

// SeriesProvider is implemented by providers that also describe TV series.
// A provider that only knows movies keeps implementing Provider alone and is
// skipped by series refreshes.
type SeriesProvider interface {
	// SearchSeries returns candidates best-first, with Year being the first
	// air year. An empty result is not an error.
	SearchSeries(ctx context.Context, q Query) ([]Candidate, error)
	// Series fetches full details for the provider's id, or ErrNotFound.
	Series(ctx context.Context, externalID string) (*SeriesInfo, error)
	// Season fetches one season, including its episodes and images, or
	// ErrNotFound. Season 0 is the specials season.
	Season(ctx context.Context, externalID string, seasonNumber int) (*SeasonInfo, error)
}

// EpisodeCreditsProvider fetches complete credits for a single episode.
type EpisodeCreditsProvider interface {
	EpisodeCredits(ctx context.Context, seriesID string, season, episode int) ([]catalog.Credit, error)
}

// Query describes the movie or series to look for, as parsed from a filename
// or directory name. Year is the release year for a movie and the first air
// year for a series.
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

	// What the search result says besides, for online search results that
	// are stored as discovery rows. PosterPath is provider-relative; see
	// PosterResolver.
	OriginalTitle    string
	OriginalLanguage string
	Date             string // release or first air date, ISO
	Overview         string
	PosterPath       string
}

// PosterResolver turns a Candidate's PosterPath into an absolute image URL.
// Providers whose search results carry posters implement it.
type PosterResolver interface {
	PosterURL(ctx context.Context, path string) (string, error)
}

// MovieInfo is the provider-neutral description of a movie. A zero value
// means the provider has nothing for that field.
type MovieInfo struct {
	Credits    *[]catalog.Credit // nil means the provider did not supply credits
	Provider   string            // Provider.Name()
	ExternalID string            // the movie's id at that provider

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
	// Collection is the collection the movie belongs to, nil when the provider
	// names none. CollectionName carries the same name.
	Collection *CollectionRef

	// Alternative titles and translations, from the same details call.
	Aliases []Alias

	// Candidate images, best first.
	Posters   []ImageRef
	Backdrops []ImageRef
	Logos     []ImageRef

	// Raw is the provider's response as received, stored so new fields can be
	// extracted later without refetching.
	Raw []byte
}

// Alias is an alternative title (Country set) or a translated title
// (Language set) of a movie or series.
type Alias struct {
	Language string // ISO 639-1
	Country  string // ISO 3166-1
	Type     string
	Title    string
}

type Rating struct {
	Source string // "tmdb", "imdb", ...
	Value  float64
	Votes  int
}

// CollectionRef is a provider's collection, identified by the provider's own id.
type CollectionRef struct {
	Provider   string // the provider's name, for example "tmdb"
	ProviderID string
	Name       string
	Overview   string // "" when the provider has none or the lookup failed
}

type ImageRef struct {
	URL      string // absolute, downloadable without credentials
	Width    int
	Height   int
	Language string // ISO 639-1, "" if the image has no text
}

// SeriesInfo is the provider-neutral description of a TV series. It mirrors
// MovieInfo; a zero value means the provider has nothing for that field.
type SeriesInfo struct {
	Credits    *[]catalog.Credit
	Provider   string // Provider.Name()
	ExternalID string // the series' id at that provider

	// Ids of the same series at other providers, keyed by provider name.
	OtherIDs map[string]string

	Title            string
	OriginalTitle    string
	OriginalLanguage string // ISO 639-1
	Year             int    // first air year
	FirstAirDate     string // ISO 8601 date
	Status           string
	Overview         string
	Tagline          string
	Homepage         string
	ContentRating    string // for the provider's configured region, e.g. "TV-MA"
	Adult            bool
	Ratings          []Rating

	Genres              []string
	Keywords            []string
	ProductionCompanies []string
	ProductionCountries []string
	SpokenLanguages     []string
	Networks            []string

	// Alternative titles and translations, from the same details call.
	Aliases []Alias

	// Candidate images, best first.
	Posters   []ImageRef
	Backdrops []ImageRef
	Logos     []ImageRef

	// Seasons is the series' season list as reported by the series endpoint,
	// without episodes or season images; Season fills those in.
	Seasons []SeasonInfo

	// Raw is the provider's response as received, stored so new fields can be
	// extracted later without refetching.
	Raw []byte
}

// SeasonInfo is one season of a series, including its episodes.
type SeasonInfo struct {
	Credits  *[]catalog.Credit
	Provider string // Provider.Name()
	SeriesID string // the series' id at that provider
	Number   int
	Title    string
	Overview string
	AirDate  string // ISO 8601 date

	// Candidate poster images, best first.
	Posters []ImageRef

	Episodes []EpisodeInfo
}

// EpisodeInfo is one episode of a season.
type EpisodeInfo struct {
	ExternalID     string // the episode's id at that provider
	SeasonNumber   int
	Number         int
	AbsoluteNumber int // show-wide number; 0 = unknown
	Title          string
	Overview       string
	AirDate        string // ISO 8601 date
	RuntimeS       int

	// Candidate still images, best first.
	Stills []ImageRef
}
