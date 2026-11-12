package metadata

import (
	"context"
	"fmt"
	"slices"
	"sort"
	"sync"
	"time"

	"github.com/kownip/moss/internal/catalog"
)

// fakeProvider returns scripted answers and records calls. It implements
// SeriesProvider too; series fields stay empty for movie-only tests.
type fakeProvider struct {
	name      string
	search    []Candidate
	searchErr error
	infos     map[string]*MovieInfo // by external id
	movieErr  error                 // returned for every Movie call when set
	notFound  map[string]bool       // ids that answer ErrNotFound

	seriesSearch    []Candidate
	seriesSearchErr error
	series          map[string]*SeriesInfo         // by external id
	seriesErr       error                          // returned for every Series call when set
	seriesNotFound  map[string]bool                // ids that answer ErrNotFound
	seasons         map[string]map[int]*SeasonInfo // external series id -> number
	seasonErr       error                          // returned for every Season call when set

	searches      []Query
	fetches       []string
	seriesFetches []string
	seasonFetches []string
}

func (p *fakeProvider) Name() string { return p.name }

func (p *fakeProvider) SearchMovie(_ context.Context, q Query) ([]Candidate, error) {
	p.searches = append(p.searches, q)
	return p.search, p.searchErr
}

func (p *fakeProvider) Movie(_ context.Context, id string) (*MovieInfo, error) {
	p.fetches = append(p.fetches, id)
	if p.movieErr != nil {
		return nil, p.movieErr
	}
	if p.notFound[id] {
		return nil, ErrNotFound
	}
	if in, ok := p.infos[id]; ok {
		c := *in
		return &c, nil
	}
	return nil, ErrNotFound
}

func (p *fakeProvider) SearchSeries(_ context.Context, q Query) ([]Candidate, error) {
	p.searches = append(p.searches, q)
	return p.seriesSearch, p.seriesSearchErr
}

func (p *fakeProvider) Series(_ context.Context, id string) (*SeriesInfo, error) {
	p.seriesFetches = append(p.seriesFetches, id)
	if p.seriesErr != nil {
		return nil, p.seriesErr
	}
	if p.seriesNotFound[id] {
		return nil, ErrNotFound
	}
	if in, ok := p.series[id]; ok {
		c := *in
		return &c, nil
	}
	return nil, ErrNotFound
}

func (p *fakeProvider) Season(_ context.Context, id string, number int) (*SeasonInfo, error) {
	p.seasonFetches = append(p.seasonFetches, fmt.Sprintf("%s/%d", id, number))
	if p.seasonErr != nil {
		return nil, p.seasonErr
	}
	if in, ok := p.seasons[id][number]; ok {
		c := *in
		return &c, nil
	}
	return nil, ErrNotFound
}

type providerData struct {
	FetchedAt time.Time
	Payload   []byte
}

// fakeStore is an in-memory Store following the documented semantics.
type fakeStore struct {
	mu        sync.Mutex
	libraries map[string]catalog.Library
	movies    map[string]catalog.Movie
	order     []string
	ids       map[string]map[string]string // owner id -> provider -> id
	data      map[string]map[string]providerData
	images    map[string][]catalog.Image
	applied   []catalog.MovieUpdate
	writes    int
	failGet   map[string]error
	replaced  int

	series         map[string]catalog.Series
	seriesOrder    []string
	seasons        map[string][]catalog.Season  // series id -> seasons
	episodes       map[string][]catalog.Episode // season id -> episodes
	seriesData     map[string]map[string]providerData
	seriesApplied  []catalog.SeriesUpdate
	episodeApplied []catalog.EpisodeUpdate
	sync           map[string]time.Time
}

func (s *fakeStore) ReplaceCredits(ctx context.Context, kind, id, provider string, credits []catalog.Credit) error {
	return nil
}

func newFakeStore(movies ...catalog.Movie) *fakeStore {
	s := &fakeStore{
		libraries:  map[string]catalog.Library{},
		movies:     map[string]catalog.Movie{},
		ids:        map[string]map[string]string{},
		data:       map[string]map[string]providerData{},
		images:     map[string][]catalog.Image{},
		failGet:    map[string]error{},
		series:     map[string]catalog.Series{},
		seasons:    map[string][]catalog.Season{},
		episodes:   map[string][]catalog.Episode{},
		seriesData: map[string]map[string]providerData{},
	}
	for _, m := range movies {
		s.movies[m.ID] = m
		s.order = append(s.order, m.ID)
	}
	return s
}

func (s *fakeStore) GetLibrary(_ context.Context, id string) (catalog.Library, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if l, ok := s.libraries[id]; ok {
		return l, nil
	}
	return catalog.Library{}, catalog.ErrNotFound
}

func (s *fakeStore) GetMovie(_ context.Context, id string) (catalog.Movie, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if err := s.failGet[id]; err != nil {
		return catalog.Movie{}, err
	}
	m, ok := s.movies[id]
	if !ok {
		return catalog.Movie{}, catalog.ErrNotFound
	}
	return m, nil
}

func (s *fakeStore) ListMovies(_ context.Context, libraryID string) ([]catalog.Movie, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	var out []catalog.Movie
	for _, id := range s.order {
		if m := s.movies[id]; m.LibraryID == libraryID {
			out = append(out, m)
		}
	}
	return out, nil
}

func (s *fakeStore) ApplyMovieMetadata(_ context.Context, id string, u catalog.MovieUpdate) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	m, ok := s.movies[id]
	if !ok {
		return catalog.ErrNotFound
	}
	s.writes++
	s.applied = append(s.applied, u)
	locked := func(c string) bool { return slices.Contains(m.LockedFields, c) }
	if !locked("title") {
		m.Title = u.Title
	}
	if !locked("overview") {
		m.Overview = u.Overview
	}
	if !locked("year") {
		m.Year = u.Year
	}
	m.SortTitle = u.SortTitle
	m.MatchStatus = u.MatchStatus
	s.movies[id] = m
	return nil
}

func (s *fakeStore) SetExternalID(_ context.Context, _, ownerID, provider, externalID string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.writes++
	if s.ids[ownerID] == nil {
		s.ids[ownerID] = map[string]string{}
	}
	s.ids[ownerID][provider] = externalID
	return nil
}

func (s *fakeStore) ExternalIDs(_ context.Context, _, ownerID string) (map[string]string, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	out := map[string]string{}
	for k, v := range s.ids[ownerID] {
		out[k] = v
	}
	return out, nil
}

func (s *fakeStore) SaveProviderData(_ context.Context, id, provider string, at time.Time, payload []byte) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.writes++
	if s.data[id] == nil {
		s.data[id] = map[string]providerData{}
	}
	s.data[id][provider] = providerData{at, slices.Clone(payload)}
	return nil
}

func (s *fakeStore) ReplaceImages(_ context.Context, _, ownerID, kind string, imgs []catalog.Image) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.writes++
	s.replaced++
	var keep []catalog.Image
	for _, i := range s.images[ownerID] {
		if i.Kind != kind {
			keep = append(keep, i)
		}
	}
	s.images[ownerID] = append(keep, imgs...)
	return nil
}

func (s *fakeStore) ListImages(_ context.Context, _, ownerID string) ([]catalog.Image, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	out := slices.Clone(s.images[ownerID])
	sort.Slice(out, func(i, j int) bool { return out[i].Kind < out[j].Kind })
	return out, nil
}

func (s *fakeStore) GetSeries(_ context.Context, id string) (catalog.Series, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if err := s.failGet[id]; err != nil {
		return catalog.Series{}, err
	}
	ser, ok := s.series[id]
	if !ok {
		return catalog.Series{}, catalog.ErrNotFound
	}
	return ser, nil
}

func (s *fakeStore) ListSeries(_ context.Context, libraryID string) ([]catalog.Series, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	var out []catalog.Series
	for _, id := range s.seriesOrder {
		if ser := s.series[id]; ser.LibraryID == libraryID {
			out = append(out, ser)
		}
	}
	return out, nil
}

func (s *fakeStore) ApplySeriesMetadata(_ context.Context, id string, u catalog.SeriesUpdate) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	ser, ok := s.series[id]
	if !ok {
		return catalog.ErrNotFound
	}
	s.writes++
	s.seriesApplied = append(s.seriesApplied, u)
	locked := func(c string) bool { return slices.Contains(ser.LockedFields, c) }
	if !locked("title") {
		ser.Title = u.Title
	}
	if !locked("overview") {
		ser.Overview = u.Overview
	}
	if !locked("year") {
		ser.Year = u.Year
	}
	if !locked("tagline") {
		ser.Tagline = u.Tagline
	}
	ser.SortTitle = u.SortTitle
	ser.MatchStatus = u.MatchStatus
	s.series[id] = ser
	return nil
}

func (s *fakeStore) SaveSeriesProviderData(_ context.Context, id, provider string, at time.Time, payload []byte) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.writes++
	if s.seriesData[id] == nil {
		s.seriesData[id] = map[string]providerData{}
	}
	s.seriesData[id][provider] = providerData{at, slices.Clone(payload)}
	return nil
}

func (s *fakeStore) ListSeasons(_ context.Context, seriesID string) ([]catalog.Season, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return slices.Clone(s.seasons[seriesID]), nil
}

func (s *fakeStore) ListEpisodes(_ context.Context, seasonID string) ([]catalog.Episode, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return slices.Clone(s.episodes[seasonID]), nil
}

func (s *fakeStore) ApplyEpisodeMetadata(_ context.Context, id string, u catalog.EpisodeUpdate) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	for seasonID, eps := range s.episodes {
		for i := range eps {
			if eps[i].ID != id {
				continue
			}
			s.writes++
			s.episodeApplied = append(s.episodeApplied, u)
			locked := func(c string) bool { return slices.Contains(eps[i].LockedFields, c) }
			if !locked("title") {
				eps[i].Title = u.Title
			}
			if !locked("overview") {
				eps[i].Overview = u.Overview
			}
			if !locked("air_date") {
				eps[i].AirDate = u.AirDate
			}
			if !locked("runtime_s") {
				eps[i].RuntimeS = u.RuntimeS
			}
			if !locked("absolute_number") {
				eps[i].AbsoluteNumber = u.AbsoluteNumber
			}
			eps[i].MatchStatus = u.MatchStatus
			s.episodes[seasonID] = eps
			return nil
		}
	}
	return catalog.ErrNotFound
}

func (s *fakeStore) FindByExternalID(_ context.Context, kind, provider, externalID string) (string, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	var found []string
	for owner, m := range s.ids {
		if m[provider] != externalID {
			continue
		}
		_, isMovie := s.movies[owner]
		if (kind == catalog.OwnerMovie) == isMovie {
			found = append(found, owner)
		}
	}
	if len(found) == 0 {
		return "", catalog.ErrNotFound
	}
	sort.Strings(found)
	return found[0], nil
}

func (s *fakeStore) ProviderSyncAt(_ context.Context, provider, scope string) (time.Time, bool, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	at, ok := s.sync[provider+"/"+scope]
	return at, ok, nil
}

func (s *fakeStore) SetProviderSyncAt(_ context.Context, provider, scope string, at time.Time) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.sync == nil {
		s.sync = map[string]time.Time{}
	}
	s.sync[provider+"/"+scope] = at
	return nil
}
