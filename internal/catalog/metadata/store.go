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
//   - SetExternalID inserts or replaces the id for (owner, provider).
//   - SaveProviderData inserts or replaces the payload for (movie, provider).
//   - ReplaceImages replaces all images of one kind for one owner, in one
//     transaction.
type Store interface {
	// GetLibrary returns catalog.ErrNotFound for an unknown library.
	GetLibrary(ctx context.Context, id string) (catalog.Library, error)
	GetMovie(ctx context.Context, id string) (catalog.Movie, error)
	// ListMovies returns every movie in the library, ordered by sort title.
	ListMovies(ctx context.Context, libraryID string) ([]catalog.Movie, error)
	ApplyMovieMetadata(ctx context.Context, movieID string, u catalog.MovieUpdate) error
	SetExternalID(ctx context.Context, ownerKind, ownerID, provider, externalID string) error
	ExternalIDs(ctx context.Context, ownerKind, ownerID string) (map[string]string, error)
	SaveProviderData(ctx context.Context, movieID, provider string, fetchedAt time.Time, payload []byte) error
	ReplaceImages(ctx context.Context, ownerKind, ownerID, imageKind string, images []catalog.Image) error
	ListImages(ctx context.Context, ownerKind, ownerID string) ([]catalog.Image, error)
}
