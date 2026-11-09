package scan

import (
	"context"
	"errors"
	"fmt"
	"strconv"

	"github.com/kownip/moss/internal/catalog"
)

// owner is the catalog record a newly found file belongs to. edition applies to
// movies only; shows have no editions.
type owner struct {
	kind    string
	id      string
	edition string
}

// ownerResolver maps one path relative to the library root to its owner. ok is
// false for a file the scanner must leave alone (a video that the library's
// naming format cannot turn into an episode or a movie).
type ownerResolver func(ctx context.Context, rel string) (owner owner, ok bool, err error)

// showIndex resolves the series, seasons and episodes of a shows library during
// one scan. It caches what it finds or creates so files of the same show share
// one series row and one row per season and episode.
type showIndex struct {
	store     *catalog.Store
	libraryID string

	series   map[string]string // ParsedShow.Key() -> series id
	seasons  map[string]string // series id | season number -> season id
	episodes map[string]string // season id | episode number -> episode id

	// created, when set, is called for every series this index creates.
	created func(kind, id string)
}

func newShowIndex(store *catalog.Store, libraryID string) *showIndex {
	return &showIndex{
		store:     store,
		libraryID: libraryID,
		series:    map[string]string{},
		seasons:   map[string]string{},
		episodes:  map[string]string{},
	}
}

// ownerFor resolves the records for the file at rel. A file without an episode
// marker, or one whose series title cannot be determined from the name or its
// folders, is skipped. A multi-episode file belongs to its first episode: one
// video_files row, several episode rows.
func (x *showIndex) ownerFor(ctx context.Context, rel string) (owner, bool, error) {
	p := ParseShow(rel)
	if len(p.Episodes) == 0 || p.Title == "" {
		return owner{}, false, nil
	}
	seriesID, err := x.seriesFor(ctx, p)
	if err != nil {
		return owner{}, false, err
	}

	var first owner
	for i, ref := range p.Episodes {
		seasonID, err := x.seasonFor(ctx, seriesID, ref.Season)
		if err != nil {
			return owner{}, false, err
		}
		episodeID, err := x.episodeFor(ctx, seriesID, seasonID, ref.Number)
		if err != nil {
			return owner{}, false, err
		}
		if i == 0 {
			first = owner{kind: catalog.OwnerEpisode, id: episodeID}
		}
	}
	return first, true, nil
}

func (x *showIndex) seriesFor(ctx context.Context, p ParsedShow) (string, error) {
	key := p.Key()
	if id, ok := x.series[key]; ok {
		return id, nil
	}
	ser, err := x.store.FindSeries(ctx, x.libraryID, p.Title, p.Year)
	if errors.Is(err, catalog.ErrNotFound) {
		ser = catalog.Series{
			LibraryID: x.libraryID,
			Title:     p.Title,
			SortTitle: SortTitle(p.Title),
			Year:      p.Year,
		}
		err = x.store.CreateSeries(ctx, &ser)
		if err == nil && x.created != nil {
			x.created(catalog.OwnerSeries, ser.ID)
		}
	}
	if err != nil {
		return "", fmt.Errorf("scan: %w", err)
	}
	x.series[key] = ser.ID
	return ser.ID, nil
}

func (x *showIndex) seasonFor(ctx context.Context, seriesID string, number int) (string, error) {
	key := seriesID + "|" + strconv.Itoa(number)
	if id, ok := x.seasons[key]; ok {
		return id, nil
	}
	season, err := x.store.FindSeason(ctx, seriesID, number)
	if errors.Is(err, catalog.ErrNotFound) {
		season = catalog.Season{SeriesID: seriesID, Number: number}
		err = x.store.CreateSeason(ctx, &season)
	}
	if err != nil {
		return "", fmt.Errorf("scan: %w", err)
	}
	x.seasons[key] = season.ID
	return season.ID, nil
}

// episodeFor finds or creates one episode. A created episode has no title yet;
// the metadata refresh fills it in, so the title is not guessed from the file
// name (which carries the episode title only in some naming styles).
func (x *showIndex) episodeFor(ctx context.Context, seriesID, seasonID string, number int) (string, error) {
	key := seasonID + "|" + strconv.Itoa(number)
	if id, ok := x.episodes[key]; ok {
		return id, nil
	}
	ep, err := x.store.FindEpisode(ctx, seasonID, number)
	if errors.Is(err, catalog.ErrNotFound) {
		ep = catalog.Episode{SeasonID: seasonID, SeriesID: seriesID, Number: number}
		err = x.store.SaveEpisode(ctx, &ep)
	}
	if err != nil {
		return "", fmt.Errorf("scan: %w", err)
	}
	x.episodes[key] = ep.ID
	return ep.ID, nil
}
