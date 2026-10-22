package metadata

import (
	"context"
	"slices"
	"sort"
	"sync"
	"time"

	"github.com/kownip/moss/internal/catalog"
)

// fakeProvider returns scripted answers and records calls.
type fakeProvider struct {
	name      string
	search    []Candidate
	searchErr error
	infos     map[string]*MovieInfo // by external id
	movieErr  error                 // returned for every Movie call when set
	notFound  map[string]bool       // ids that answer ErrNotFound

	searches []Query
	fetches  []string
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
	ids       map[string]map[string]string // movie id -> provider -> id
	data      map[string]map[string]providerData
	images    map[string][]catalog.Image
	applied   []catalog.MovieUpdate
	writes    int
	failGet   map[string]error
	replaced  int
}

func newFakeStore(movies ...catalog.Movie) *fakeStore {
	s := &fakeStore{
		libraries: map[string]catalog.Library{},
		movies:    map[string]catalog.Movie{},
		ids:       map[string]map[string]string{},
		data:      map[string]map[string]providerData{},
		images:    map[string][]catalog.Image{},
		failGet:   map[string]error{},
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
