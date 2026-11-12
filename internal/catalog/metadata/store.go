package metadata

import (
	"context"
	"time"

	"github.com/kownip/moss/internal/catalog"
)

// Store is what the metadata service needs from the catalog. *catalog.Store
// implements it.
//
// Semantics every implementation must follow:
//
//   - ApplyMovieMetadata overwrites the provider-derived columns of the movie
//     with the values in u, except columns named in the movie's LockedFields,
//     which are left untouched. Column names are the snake_case names in the
//     movies table ("title", "overview", "content_rating", ...). It sets
//     metadata_updated_at and updated_at to now, and match_status to
//     u.MatchStatus. It returns catalog.ErrNotFound for an unknown movie.
//   - ApplySeriesMetadata and ApplyEpisodeMetadata follow the same semantics
//     for series and episodes, using their own LockedFields.
//   - SetExternalID inserts or replaces the id for (owner, provider).
//   - SaveProviderData and SaveSeriesProviderData insert or replace the raw
//     payload for (owner, provider).
//   - ReplaceImages replaces all images of one kind for one owner, in one
//     transaction.
type Store interface {
	// GetLibrary returns catalog.ErrNotFound for an unknown library.
	GetLibrary(ctx context.Context, id string) (catalog.Library, error)
	// FindByExternalID returns the owner id holding externalID at provider, or
	// catalog.ErrNotFound.
	FindByExternalID(ctx context.Context, ownerKind, provider, externalID string) (string, error)
	// ProviderSyncAt and SetProviderSyncAt remember when a provider's changes
	// feed was last read (ok is false when never).
	ProviderSyncAt(ctx context.Context, provider, scope string) (at time.Time, ok bool, err error)
	SetProviderSyncAt(ctx context.Context, provider, scope string, at time.Time) error
	GetMovie(ctx context.Context, id string) (catalog.Movie, error)
	// ListMovies returns every movie in the library, ordered by sort title.
	ListMovies(ctx context.Context, libraryID string) ([]catalog.Movie, error)
	ApplyMovieMetadata(ctx context.Context, movieID string, u catalog.MovieUpdate) error
	SetExternalID(ctx context.Context, ownerKind, ownerID, provider, externalID string) error
	ExternalIDs(ctx context.Context, ownerKind, ownerID string) (map[string]string, error)
	SaveProviderData(ctx context.Context, movieID, provider string, fetchedAt time.Time, payload []byte) error
	ReplaceImages(ctx context.Context, ownerKind, ownerID, imageKind string, images []catalog.Image) error
	ListImages(ctx context.Context, ownerKind, ownerID string) ([]catalog.Image, error)
	ReplaceCredits(ctx context.Context, ownerKind, ownerID, provider string, credits []catalog.Credit) error

	GetSeries(ctx context.Context, id string) (catalog.Series, error)
	// ListSeries returns every series in the library, ordered by sort title.
	ListSeries(ctx context.Context, libraryID string) ([]catalog.Series, error)
	ApplySeriesMetadata(ctx context.Context, seriesID string, u catalog.SeriesUpdate) error
	SaveSeriesProviderData(ctx context.Context, seriesID, provider string, fetchedAt time.Time, payload []byte) error
	// ListSeasons returns the series' seasons ordered by number.
	ListSeasons(ctx context.Context, seriesID string) ([]catalog.Season, error)
	// ListEpisodes returns the season's episodes ordered by number.
	ListEpisodes(ctx context.Context, seasonID string) ([]catalog.Episode, error)
	ApplyEpisodeMetadata(ctx context.Context, episodeID string, u catalog.EpisodeUpdate) error
}
