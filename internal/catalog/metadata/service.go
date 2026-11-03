package metadata

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"sort"
	"time"

	"github.com/kownip/moss/internal/catalog"
	"github.com/kownip/moss/internal/platform/jobs"
)

// Config configures a Service.
type Config struct {
	DataDir    string       // images go under <DataDir>/images/<movieID>/
	HTTPClient *http.Client // image downloads; default 30s timeout
	Logger     *slog.Logger
	Now        func() time.Time
}

// Service matches movies to provider results and applies them to the catalog.
type Service struct {
	store     Store
	providers []Provider
	dataDir   string
	client    *http.Client
	log       *slog.Logger
	now       func() time.Time
}

// NewService returns a Service. providers are in priority order: earlier ones
// win field conflicts.
func NewService(store Store, providers []Provider, cfg Config) *Service {
	s := &Service{
		store:     store,
		providers: providers,
		dataDir:   cfg.DataDir,
		client:    cfg.HTTPClient,
		log:       cfg.Logger,
		now:       cfg.Now,
	}
	if s.client == nil {
		s.client = &http.Client{Timeout: 30 * time.Second}
	}
	if s.log == nil {
		s.log = slog.New(slog.DiscardHandler)
	}
	if s.now == nil {
		s.now = time.Now
	}
	return s
}

// Outcome is the result of refreshing one movie.
type Outcome string

const (
	OutcomeMatched   Outcome = "matched"
	OutcomeUnmatched Outcome = "unmatched"
	OutcomeSkipped   Outcome = "skipped"
)

// Progress reports how many movies of a library refresh are done.
// MarshalJSON writes an empty error list as [] rather than null, so clients
// can always iterate it.
func (r Result) MarshalJSON() ([]byte, error) {
	type plain Result
	if r.Errors == nil {
		r.Errors = []string{}
	}
	return json.Marshal(plain(r))
}

type Progress struct {
	Done  int `json:"done"`
	Total int `json:"total"`
}

// maxErrors caps Result.Errors so one refresh over a broken library cannot
// produce an unbounded response. Result.ErrorsTotal keeps the real count.
const maxErrors = 100

// Result summarises RefreshLibrary.
type Result struct {
	Matched   int      `json:"matched"`
	Unmatched int      `json:"unmatched"`
	Skipped   int      `json:"skipped"`
	Failed    int      `json:"failed"`
	Errors    []string `json:"errors"` // at most maxErrors messages
	// ErrorsTotal counts every error, including those beyond the cap.
	ErrorsTotal int `json:"errors_total"`
}

// addError records one failure, counting it in ErrorsTotal and keeping its
// message only while Errors has room.
func (r *Result) addError(msg string) {
	r.ErrorsTotal++
	if len(r.Errors) < maxErrors {
		r.Errors = append(r.Errors, msg)
	}
}

// RefreshMovie looks the movie up at every configured provider and, if any
// match, applies the merged metadata and downloads artwork. An unmatched or
// manual movie is left untouched. A provider error other than ErrNotConfigured
// aborts the refresh before anything is written, so a flaky network never
// turns into a false "unmatched".
func (s *Service) RefreshMovie(ctx context.Context, movieID string) (Outcome, error) {
	// Rejected up front: the id becomes a directory name under DataDir.
	if !safeID(movieID) {
		return "", fmt.Errorf("metadata: invalid movie id %q", movieID)
	}
	movie, err := s.store.GetMovie(ctx, movieID)
	if err != nil {
		return "", fmt.Errorf("metadata: get movie: %w", err)
	}
	if movie.MatchStatus == catalog.MatchManual {
		return OutcomeSkipped, nil
	}
	stored, err := s.store.ExternalIDs(ctx, catalog.OwnerMovie, movieID)
	if err != nil {
		return "", fmt.Errorf("metadata: external ids: %w", err)
	}

	var infos []*MovieInfo
	used := 0
	for _, p := range s.providers {
		info, configured, err := s.lookup(ctx, p, movie, stored[p.Name()])
		if err != nil {
			return "", fmt.Errorf("metadata: %s: %w", p.Name(), err)
		}
		if !configured {
			continue
		}
		used++
		if info != nil {
			infos = append(infos, info)
		}
	}
	if used == 0 {
		return OutcomeSkipped, nil
	}
	if len(infos) == 0 {
		return OutcomeUnmatched, nil
	}

	merged := mergeInfos(infos)
	u, err := buildUpdate(movie, merged)
	if err != nil {
		return "", fmt.Errorf("metadata: build update: %w", err)
	}
	if err := s.store.ApplyMovieMetadata(ctx, movieID, u); err != nil {
		return "", fmt.Errorf("metadata: apply: %w", err)
	}

	others := make([]string, 0, len(merged.OtherIDs))
	for k := range merged.OtherIDs {
		others = append(others, k)
	}
	sort.Strings(others)
	for _, k := range others {
		if err := s.store.SetExternalID(ctx, catalog.OwnerMovie, movieID, k, merged.OtherIDs[k]); err != nil {
			return OutcomeMatched, fmt.Errorf("metadata: set external id %s: %w", k, err)
		}
	}
	// Provider ids last so they win over an OtherIDs entry of the same name.
	for _, in := range infos {
		if err := s.store.SetExternalID(ctx, catalog.OwnerMovie, movieID, in.Provider, in.ExternalID); err != nil {
			return OutcomeMatched, fmt.Errorf("metadata: set external id %s: %w", in.Provider, err)
		}
		if len(in.Raw) > 0 {
			if err := s.store.SaveProviderData(ctx, movieID, in.Provider, s.now(), in.Raw); err != nil {
				return OutcomeMatched, fmt.Errorf("metadata: save provider data %s: %w", in.Provider, err)
			}
		}
	}

	if _, err := s.linkTitle(ctx, catalog.OwnerMovie, movieID, movieTitle(infos[0])); err != nil {
		return OutcomeMatched, err
	}
	if err := s.refreshImages(ctx, movieID, merged); err != nil {
		return OutcomeMatched, err
	}
	// Downloads fail quietly on cancel; surface it so callers stop.
	return OutcomeMatched, ctx.Err()
}

// lookup finds the movie at one provider. configured is false when the
// provider answered ErrNotConfigured; info is nil when nothing matched.
func (s *Service) lookup(ctx context.Context, p Provider, movie catalog.Movie, storedID string) (info *MovieInfo, configured bool, err error) {
	if storedID != "" {
		in, err := p.Movie(ctx, storedID)
		switch {
		case err == nil:
			return s.complete(in, p, storedID), true, nil
		case errors.Is(err, ErrNotConfigured):
			return nil, false, nil
		case !errors.Is(err, ErrNotFound):
			return nil, true, err
		}
		s.log.Info("stored external id not found, searching", "provider", p.Name(), "movie", movie.ID)
	}
	cands, err := p.SearchMovie(ctx, Query{Title: movie.Title, Year: movie.Year})
	if errors.Is(err, ErrNotConfigured) {
		return nil, false, nil
	}
	if err != nil {
		return nil, true, err
	}
	c, ok := chooseCandidate(Query{Title: movie.Title, Year: movie.Year}, cands)
	if !ok {
		return nil, true, nil
	}
	in, err := p.Movie(ctx, c.ExternalID)
	switch {
	case errors.Is(err, ErrNotConfigured):
		return nil, false, nil
	case errors.Is(err, ErrNotFound):
		return nil, true, nil
	case err != nil:
		return nil, true, err
	}
	return s.complete(in, p, c.ExternalID), true, nil
}

// complete makes sure the info names its provider and id, as they are stored.
func (s *Service) complete(in *MovieInfo, p Provider, id string) *MovieInfo {
	if in == nil {
		return nil
	}
	c := *in
	c.Provider = p.Name()
	if c.ExternalID == "" {
		c.ExternalID = id
	}
	return &c
}

// RefreshLibrary refreshes every movie of a library one after another. It
// reports {0,total} first and then one update per movie, keeps going after a
// per-movie failure (recorded in Result), and returns ctx.Err() when cancelled.
func (s *Service) RefreshLibrary(ctx context.Context, libraryID string, report func(Progress)) (Result, error) {
	var res Result
	if report == nil {
		report = func(Progress) {}
	}
	// Per-item lines go to the job's log ring; outside a job they are dropped.
	log := jobs.Logger(ctx)
	if log == nil {
		log = slog.New(slog.DiscardHandler)
	}
	movies, err := s.store.ListMovies(ctx, libraryID)
	if err != nil {
		return res, fmt.Errorf("metadata: list movies: %w", err)
	}
	total := len(movies)
	report(Progress{0, total})
	for i, m := range movies {
		if err := ctx.Err(); err != nil {
			return res, err
		}
		out, err := s.RefreshMovie(ctx, m.ID)
		switch {
		case err != nil && ctx.Err() != nil:
			if out == OutcomeMatched {
				res.Matched++
			}
			return res, ctx.Err()
		case err != nil:
			res.Failed++
			res.addError(fmt.Sprintf("%s (%s): %v", m.Title, m.ID, err))
			if jobs.Sample(i) {
				log.Warn("metadata: refresh failed", "title", m.Title, "id", m.ID, "error", err)
			}
		case out == OutcomeMatched:
			res.Matched++
			if jobs.Sample(i) {
				log.Info("metadata: matched", "title", m.Title, "id", m.ID)
			}
		case out == OutcomeUnmatched:
			res.Unmatched++
			if jobs.Sample(i) {
				log.Info("metadata: no match", "title", m.Title, "id", m.ID)
			}
		default:
			res.Skipped++
		}
		report(Progress{i + 1, total})
	}
	log.Info("metadata: finished",
		"matched", res.Matched, "unmatched", res.Unmatched,
		"skipped", res.Skipped, "failed", res.Failed)
	return res, nil
}
