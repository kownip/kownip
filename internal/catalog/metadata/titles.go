package metadata

import (
	"context"
	"fmt"
	"strconv"
	"time"

	"github.com/kownip/moss/internal/catalog"
)

// titleStore is the titles_metadata part of the catalog (task 13.P1). It is
// optional: a Store without it (the test fakes) refreshes items as before.
type titleStore interface {
	UpsertTitleMetadata(ctx context.Context, t *catalog.TitleMetadata) error
	LinkMetadata(ctx context.Context, ownerKind, ownerID, metadataID string) error
}

// linkTitle stores t in titles_metadata and links the item to it.
func (s *Service) linkTitle(ctx context.Context, ownerKind, ownerID string, t catalog.TitleMetadata) (string, error) {
	ts, ok := s.store.(titleStore)
	if !ok {
		return "", nil
	}
	t.Detailed = true
	t.FetchedAt = s.now()
	if err := ts.UpsertTitleMetadata(ctx, &t); err != nil {
		return "", fmt.Errorf("metadata: store title metadata: %w", err)
	}
	if err := ts.LinkMetadata(ctx, ownerKind, ownerID, t.ID); err != nil {
		return "", fmt.Errorf("metadata: link title metadata: %w", err)
	}
	return t.ID, nil
}

func aliasesOf(in []Alias) []catalog.TitleAlias {
	out := make([]catalog.TitleAlias, 0, len(in))
	for _, a := range in {
		out = append(out, catalog.TitleAlias{Language: a.Language, Country: a.Country, Type: a.Type, Text: a.Title})
	}
	return out
}

func firstURL(images []ImageRef) string {
	if len(images) == 0 {
		return ""
	}
	return images[0].URL
}

// movieTitle is the provider's own description of the movie: the primary
// provider's info, not the merged update with the item's locked fields.
func movieTitle(in *MovieInfo) catalog.TitleMetadata {
	return catalog.TitleMetadata{
		Kind: catalog.TitleMovie, Provider: in.Provider, ProviderID: in.ExternalID,
		Title: in.Title, OriginalTitle: in.OriginalTitle, OriginalLanguage: in.OriginalLanguage,
		Year: in.Year, Date: in.ReleaseDate, RuntimeS: in.RuntimeS, Status: in.Status, Overview: in.Overview,
		Tagline: in.Tagline, Homepage: in.Homepage, ContentRating: in.ContentRating, Adult: in.Adult,
		Genres: in.Genres, Keywords: in.Keywords, ProductionCompanies: in.ProductionCompanies,
		ProductionCountries: in.ProductionCountries, SpokenLanguages: in.SpokenLanguages,
		CollectionName: in.CollectionName, PosterURL: firstURL(in.Posters), Aliases: aliasesOf(in.Aliases),
	}
}

func seriesTitle(in *SeriesInfo) catalog.TitleMetadata {
	return catalog.TitleMetadata{
		Kind: catalog.TitleSeries, Provider: in.Provider, ProviderID: in.ExternalID,
		Title: in.Title, OriginalTitle: in.OriginalTitle, OriginalLanguage: in.OriginalLanguage,
		Year: in.Year, Date: in.FirstAirDate, Status: in.Status, Overview: in.Overview, Tagline: in.Tagline,
		Homepage: in.Homepage, ContentRating: in.ContentRating, Adult: in.Adult, Genres: in.Genres,
		Keywords: in.Keywords, ProductionCompanies: in.ProductionCompanies,
		ProductionCountries: in.ProductionCountries, SpokenLanguages: in.SpokenLanguages, Networks: in.Networks,
		PosterURL: firstURL(in.Posters), Aliases: aliasesOf(in.Aliases),
	}
}

// seasonProviderID and episodeProviderID key season and episode rows under
// their series, since providers number them within it.
func seasonProviderID(seriesExternalID string, season int) string {
	return seriesExternalID + "/s" + strconv.Itoa(season)
}

func episodeProviderID(seriesExternalID string, season, episode int) string {
	return seasonProviderID(seriesExternalID, season) + "e" + strconv.Itoa(episode)
}

func yearOfDate(date string) int {
	if len(date) < 4 {
		return 0
	}
	y, _ := strconv.Atoi(date[:4])
	return y
}

// staleStore is the part of the catalog the cache sweep needs.
type staleStore interface {
	StaleTitles(ctx context.Context, before time.Time) (linked []catalog.TitleLink, unlinked []string, err error)
	DeleteTitleMetadata(ctx context.Context, ids []string) (int, error)
}

// MaxTitleAge is the longest moss keeps provider data in titles_metadata:
// TMDB's terms (section 1.C) forbid caching its data for more than 6 months.
const MaxTitleAge = 180 * 24 * time.Hour

// SweepResult counts what SweepTitles did.
type SweepResult struct {
	Refreshed int // library items whose metadata was fetched again
	Deleted   int // discovery rows no library holds, deleted
	Failed    int // refreshes that failed; their rows are retried on the next sweep
}

// SweepTitles keeps titles_metadata within maxAge (at most MaxTitleAge):
// rows older than that are fetched again when a library item links to them,
// and deleted otherwise. A row whose provider is not configured cannot be
// fetched again, so its items' links stay and the row is deleted only when
// no item links to it.
func (s *Service) SweepTitles(ctx context.Context, maxAge time.Duration) (SweepResult, error) {
	var res SweepResult
	st, ok := s.store.(staleStore)
	if !ok {
		return res, nil
	}
	if maxAge <= 0 || maxAge > MaxTitleAge {
		maxAge = MaxTitleAge
	}
	linked, unlinked, err := st.StaleTitles(ctx, s.now().Add(-maxAge))
	if err != nil {
		return res, err
	}
	if res.Deleted, err = st.DeleteTitleMetadata(ctx, unlinked); err != nil {
		return res, err
	}
	for _, l := range linked {
		if err := ctx.Err(); err != nil {
			return res, err
		}
		var out Outcome
		switch l.OwnerKind {
		case catalog.OwnerMovie:
			out, err = s.RefreshMovie(ctx, l.OwnerID)
		case catalog.OwnerSeries:
			out, err = s.RefreshSeries(ctx, l.OwnerID)
		}
		switch {
		case err != nil:
			res.Failed++
			s.log.Warn("metadata: refresh of an expired title failed", "kind", l.OwnerKind, "id", l.OwnerID, "error", err)
		case out == OutcomeMatched:
			res.Refreshed++
		default:
			res.Failed++
		}
	}
	return res, nil
}
