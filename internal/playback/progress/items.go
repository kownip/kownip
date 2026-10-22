package progress

import (
	"context"
	"errors"
	"fmt"

	"github.com/kownip/moss/internal/catalog"
)

// Summary is the item data continue-watching needs to render a card.
type Summary struct {
	ID    string
	Title string
	Year  int
}

// Items is the catalog view the progress handler needs. It is deliberately
// consumer-defined so HTTP tests do not need a database.
type Items interface {
	MovieExists(ctx context.Context, id string) (bool, error)
	MovieFileExists(ctx context.Context, movieID, fileID string) (bool, error)
	MovieSummary(ctx context.Context, id string) (Summary, error)
}

// CatalogItems adapts the catalog store to Items.
func CatalogItems(store *catalog.Store) Items {
	return catalogItems{store: store}
}

type catalogItems struct {
	store *catalog.Store
}

func (c catalogItems) MovieExists(ctx context.Context, id string) (bool, error) {
	_, err := c.store.GetMovie(ctx, id)
	if errors.Is(err, catalog.ErrNotFound) {
		return false, nil
	}
	if err != nil {
		return false, fmt.Errorf("progress: movie exists: %w", err)
	}
	return true, nil
}

func (c catalogItems) MovieFileExists(ctx context.Context, movieID, fileID string) (bool, error) {
	files, err := c.store.ListMovieFiles(ctx, movieID)
	if err != nil {
		return false, fmt.Errorf("progress: movie file exists: %w", err)
	}
	for _, f := range files {
		if f.ID == fileID {
			return true, nil
		}
	}
	return false, nil
}

func (c catalogItems) MovieSummary(ctx context.Context, id string) (Summary, error) {
	m, err := c.store.GetMovie(ctx, id)
	if err != nil {
		return Summary{}, fmt.Errorf("progress: movie summary: %w", err)
	}
	return Summary{ID: m.ID, Title: m.Title, Year: m.Year}, nil
}
