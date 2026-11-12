// Package catalog stores libraries, movies, video files and tracks.
package catalog

import (
	"encoding/json"
	"errors"
	"time"
)

// ErrNotFound is returned when a row does not exist.
var ErrNotFound = errors.New("catalog: not found")

const (
	KindMovies = "movies"
	KindShows  = "shows"

	OwnerMovie   = "movie"
	OwnerSeries  = "series"
	OwnerSeason  = "season"
	OwnerEpisode = "episode"
)

type Library struct {
	ID            string
	Name          string
	Kind          string // KindMovies or KindShows
	StorageType   string // "local"
	RootPath      string
	ScanIntervalS int // 0 = manual scans only
	// AutoMetadata is the automatic-lookup switch: when off, a scan does not
	// hand its new titles to metadata (an admin refresh still works). New
	// libraries start with it on; turn it off with UpdateLibrary.
	AutoMetadata bool
	LastScanAt   time.Time // zero if never scanned
	CreatedAt    time.Time
}

const (
	MatchUnmatched = "unmatched" // no provider match yet
	MatchMatched   = "matched"   // matched automatically
	MatchManual    = "manual"    // set by an admin; automatic refreshes must leave it alone

	ImagePoster   = "poster"
	ImageBackdrop = "backdrop"
	ImageLogo     = "logo"
	ImageThumb    = "thumb"
)

type Movie struct {
	ID          string
	MetadataID  string
	LibraryID   string
	Title       string
	SortTitle   string
	Year        int // 0 = unknown
	MatchStatus string
	AddedAt     time.Time
	UpdatedAt   time.Time

	// Provider-derived fields. Zero values mean unknown. The list fields are
	// stored as JSON arrays; Ratings as a JSON array of {source, value, votes}.
	OriginalTitle       string
	OriginalLanguage    string
	ReleaseDate         string // ISO 8601 date
	RuntimeS            int
	Status              string
	Overview            string
	Tagline             string
	Homepage            string
	ContentRating       string
	Adult               bool
	Ratings             json.RawMessage
	Genres              []string
	Keywords            []string
	ProductionCompanies []string
	ProductionCountries []string
	SpokenLanguages     []string
	CollectionName      string
	// CollectionID is the collection the movie belongs to, "" for none.
	CollectionID string

	// LockedFields names movies-table columns ("title", "overview", ...) that
	// metadata refreshes must not overwrite.
	LockedFields      []string
	MetadataUpdatedAt time.Time // zero if never refreshed
}

// MovieUpdate is the provider-derived part of a Movie, as written by
// Store.ApplyMovieMetadata (see metadata.Store for the exact semantics).
type MovieUpdate struct {
	Title               string
	SortTitle           string
	OriginalTitle       string
	OriginalLanguage    string
	Year                int
	ReleaseDate         string
	RuntimeS            int
	Status              string
	Overview            string
	Tagline             string
	Homepage            string
	ContentRating       string
	Adult               bool
	Ratings             json.RawMessage
	Genres              []string
	Keywords            []string
	ProductionCompanies []string
	ProductionCountries []string
	SpokenLanguages     []string
	CollectionName      string
	// Collection is the provider's collection for the movie, nil when the
	// provider names none.
	Collection  *CollectionRef
	MatchStatus string
}

// CollectionRef names a collection as a provider does. ApplyMovieMetadata
// turns it into a collections row of the movie's library.
type CollectionRef struct {
	Provider   string
	ProviderID string
	Name       string
	Overview   string
}

// Collection is a provider's collection within one library.
type Collection struct {
	ID          string
	LibraryID   string
	Provider    string
	ProviderID  string
	Name        string
	Overview    string
	PosterURL   string
	BackdropURL string
	// ItemCount is the number of movies in the collection.
	ItemCount int
}

// Series is a show. Seasons and episodes hang off it, and its provider-derived
// fields mirror Movie's.
type Series struct {
	ID          string
	MetadataID  string
	LibraryID   string
	Title       string
	SortTitle   string
	Year        int // 0 = unknown
	MatchStatus string
	AddedAt     time.Time
	UpdatedAt   time.Time

	OriginalTitle       string
	OriginalLanguage    string
	FirstAirDate        string // ISO 8601 date
	Status              string
	Overview            string
	Tagline             string
	Homepage            string
	ContentRating       string
	Adult               bool
	Ratings             json.RawMessage
	Genres              []string
	Keywords            []string
	ProductionCompanies []string
	ProductionCountries []string
	SpokenLanguages     []string
	Networks            []string

	// LockedFields names series-table columns ("title", "overview", ...) that
	// metadata refreshes must not overwrite.
	LockedFields      []string
	MetadataUpdatedAt time.Time // zero if never refreshed
}

// SeriesUpdate is the provider-derived part of a Series, as written by
// Store.ApplySeriesMetadata.
type SeriesUpdate struct {
	Title               string
	SortTitle           string
	OriginalTitle       string
	OriginalLanguage    string
	Year                int
	FirstAirDate        string
	Status              string
	Overview            string
	Tagline             string
	Homepage            string
	ContentRating       string
	Adult               bool
	Ratings             json.RawMessage
	Genres              []string
	Keywords            []string
	ProductionCompanies []string
	ProductionCountries []string
	SpokenLanguages     []string
	Networks            []string
	MatchStatus         string
}

// Season groups a series' episodes by number.
type Season struct {
	ID        string
	SeriesID  string
	Number    int
	Title     string
	Overview  string
	AirDate   string // ISO 8601 date
	AddedAt   time.Time
	UpdatedAt time.Time
}

// Episode belongs to a season and a series. AbsoluteNumber is the show-wide
// number (anime and other continuous numbering); 0 = unknown.
type Episode struct {
	ID             string
	SeasonID       string
	SeriesID       string
	Number         int
	AbsoluteNumber int // 0 = unknown
	Title          string
	Overview       string
	AirDate        string // ISO 8601 date
	RuntimeS       int
	MatchStatus    string
	AddedAt        time.Time
	UpdatedAt      time.Time

	// LockedFields names episodes-table columns ("title", "overview", ...) that
	// metadata refreshes must not overwrite.
	LockedFields      []string
	MetadataUpdatedAt time.Time // zero if never refreshed
}

// EpisodeUpdate is the provider-derived part of an Episode, as written by
// Store.ApplyEpisodeMetadata.
type EpisodeUpdate struct {
	AbsoluteNumber int
	Title          string
	Overview       string
	AirDate        string
	RuntimeS       int
	MatchStatus    string
}

// Image is a downloaded picture belonging to a movie, series, season or
// episode.
type Image struct {
	ID        string
	OwnerKind string // OwnerMovie, ...
	OwnerID   string
	Kind      string // ImagePoster, ImageBackdrop, ImageLogo or ImageThumb
	FilePath  string // relative to the data directory
	SourceURL string
	CreatedAt time.Time
}

// VideoFile is one file on disk. Its ID is the id handed to vod.
type VideoFile struct {
	ID         string
	OwnerKind  string
	OwnerID    string
	LibraryID  string
	RelPath    string
	Size       int64
	MTime      time.Time
	Version    string
	Edition    string
	Container  string
	DurationMS int64
	MediaInfo  json.RawMessage // vodengine.MediaInfo as JSON
	ProbedAt   time.Time       // zero if never probed
	AddedAt    time.Time
	RemovedAt  time.Time // zero while the file is present
}

func (f VideoFile) Removed() bool { return !f.RemovedAt.IsZero() }

// Track is the queryable copy of one vodengine.Track.
type Track struct {
	ID          string
	VideoFileID string
	Type        string // video, audio or subtitle
	Number      int    // per-type, 1-based
	Codec       string
	Language    string
	Title       string
	Default     bool
	Forced      bool
	Channels    int
	Width       int
	Height      int
	// HDRFormat is the video track's HDR format: hdr10, hlg or dolby_vision.
	// Empty for SDR and for files probed before the field existed.
	HDRFormat string
	// Profile is the audio track's codec profile when the probe names one,
	// such as truehd. Empty when unknown.
	Profile string
}
